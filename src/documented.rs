// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Bridge/Phpactor/DocblockParser/TypeConverter.php @ 8244fb37

//! docblock に書かれた型。

use std::sync::Arc;

use crate::docblock::{TypeSyntax, is_callable};
use crate::names::NameScope;
use crate::types::{ArrayKey, Conditional, Type};

/// docblock の中だけで通じる名前（型引数と `@phpstan-type` の別名）と、その型。
pub type LocalNames = Vec<(Arc<str>, Type)>;

/// docblock に書かれた名前の解決。
#[derive(Clone, Copy)]
pub struct DocScope<'a> {
    pub names: &'a NameScope,
    /// 同じ名前のクラスより先に見る。後のものほど内側。
    pub local: &'a [(Arc<str>, Type)],
}

impl DocScope<'_> {
    /// 分かる所だけの型。読めない部分のために型を決められなければ [`Type::Missing`]。
    ///
    /// 使う場所で決まるもの（[`Type::has_placeholders`]）は残っている。
    #[must_use]
    pub fn known(&self, syntax: &TypeSyntax) -> Type {
        self.written(syntax).replaced(&|_| None)
    }

    /// 書かれたとおりの型。
    #[must_use]
    pub fn written(&self, syntax: &TypeSyntax) -> Type {
        let all = |types: &[TypeSyntax]| types.iter().map(|t| self.written(t)).collect::<Vec<_>>();
        match syntax {
            TypeSyntax::Name(name) => self.named(name),
            TypeSyntax::This => Type::Static,
            TypeSyntax::String(value) => Type::string(unquoted(value)),
            TypeSyntax::Integer(value) => {
                let value = value.replace('_', "").parse();
                value.map_or(Type::Int, Type::int)
            }
            TypeSyntax::Float(value) => {
                let value = value.replace('_', "").parse();
                value.map_or(Type::Float, Type::FloatLiteral)
            }
            TypeSyntax::Nullable(inner) => Type::union([Type::Null, self.written(inner)]).reduce(),
            TypeSyntax::Parenthesized(inner) => self.written(inner),
            TypeSyntax::List(inner) => Type::array_of(self.written(inner)),
            TypeSyntax::Generic { name, arguments } => self.generic(name, all(arguments)),
            TypeSyntax::Shape {
                name,
                items,
                sealed,
            } => {
                let container = self.named(name);
                if !container.is_array() || !sealed {
                    // ほかにもキーがあるので、書かれた分だけの配列とはみなさない。
                    return match container {
                        Type::Array { .. } => Type::array_of(Type::Missing),
                        Type::Object => container,
                        _ => Type::Missing,
                    };
                }
                let items = items.iter().enumerate().map(|(position, item)| {
                    let key = match item.key {
                        Some(key) => ArrayKey::from_type(&Type::string(unquoted(key))),
                        None => i64::try_from(position).ok().map(ArrayKey::Int),
                    };
                    Some((key?, self.written(&item.value)))
                });
                match items.collect::<Option<Vec<_>>>() {
                    Some(items) => Type::ArrayLiteral(items.into()),
                    None => container,
                }
            }
            TypeSyntax::Callable { name, .. } if !is_callable(name) => Type::Missing,
            TypeSyntax::Callable {
                name,
                parameters,
                returned,
            } if name.ends_with("Closure") => Type::Closure {
                parameters: all(parameters),
                returned: Box::new(returned.as_ref().map_or(Type::Missing, |r| self.written(r))),
            },
            TypeSyntax::Callable {
                parameters,
                returned,
                ..
            } => Type::TypedCallable {
                parameters: all(parameters),
                returned: Box::new(returned.as_ref().map_or(Type::Missing, |r| self.written(r))),
            },
            TypeSyntax::Conditional(conditional) => {
                match (&conditional.is, &conditional.branches) {
                    (Some(is), Some((then, otherwise))) => {
                        Type::Conditional(Box::new(Conditional {
                            subject: conditional.subject.into(),
                            negated: conditional.negated,
                            is: self.written(is),
                            then: self.written(then),
                            otherwise: self.written(otherwise),
                        }))
                    }
                    _ => Type::Missing,
                }
            }
            TypeSyntax::Union(types) => Type::union(all(types)).reduce(),
            TypeSyntax::Intersection(types) => Type::intersection(all(types)).reduce(),
            TypeSyntax::Constant { .. } | TypeSyntax::Unsupported => Type::Missing,
        }
    }

    fn generic(&self, name: &str, mut arguments: Vec<Type>) -> Type {
        match self.named(name) {
            Type::Class { name, .. } => Type::Class { name, arguments },
            Type::Array { key, .. } if arguments.len() == 1 => Type::Array {
                key,
                value: Box::new(arguments.remove(0)),
            },
            Type::Array { key: None, .. } if arguments.len() == 2 => Type::Array {
                value: Box::new(arguments.remove(1)),
                key: Some(Box::new(arguments.remove(0))),
            },
            Type::Array { .. } => Type::array_of(Type::Missing),
            Type::ClassString(_) => match arguments.first() {
                Some(Type::Template(name)) => Type::TemplateClassString(name.clone()),
                argument => Type::ClassString(argument.and_then(Type::class_name).cloned()),
            },
            Type::Static => Type::StaticOf(arguments),
            Type::Iterable if arguments.len() <= 2 => {
                let value = Box::new(arguments.pop().unwrap_or(Type::Missing));
                Type::TypedIterable {
                    key: arguments.pop().map(Box::new),
                    value,
                }
            }
            // `int<0, max>` など。
            other => other,
        }
    }

    fn named(&self, name: &str) -> Type {
        let local = self.local.iter().rev().find(|(local, _)| **local == *name);
        if let Some((_, r#type)) = local {
            return r#type.clone();
        }
        keyword(name).unwrap_or_else(|| {
            // クラスの名前に使えない文字があれば、知らないキーワード。
            if name.contains(['-', '*']) {
                Type::Missing
            } else {
                Type::class(&self.names.documented_class(name))
            }
        })
    }
}

/// クラスではない、決まった名前の型。
fn keyword(name: &str) -> Option<Type> {
    // PHP の予約語は、大文字と小文字を区別しない。
    const RESERVED: [(&str, Type); 16] = [
        ("string", Type::String),
        ("int", Type::Int),
        ("bool", Type::Bool),
        ("null", Type::Null),
        ("mixed", Type::Mixed),
        ("void", Type::Void),
        ("float", Type::Float),
        ("static", Type::Static),
        ("self", Type::SelfClass),
        ("callable", Type::Callable),
        ("object", Type::Object),
        ("iterable", Type::Iterable),
        ("false", Type::BoolLiteral(false)),
        ("true", Type::BoolLiteral(true)),
        ("never", Type::Never),
        // 親のクラスは、索引を見ないと分からない。
        ("parent", Type::Missing),
    ];
    let reserved = RESERVED
        .iter()
        .find(|(keyword, _)| name.eq_ignore_ascii_case(keyword));
    if let Some((_, r#type)) = reserved {
        return Some(r#type.clone());
    }
    let list = |value| Type::Array {
        key: Some(Box::new(Type::Int)),
        value: Box::new(value),
    };
    // ここからは PHP の予約語ではないので、クラスの名前と紛れないように、綴りの同じものだけ。
    Some(match name {
        "array" | "Array" | "ARRAY" | "non-empty-array" | "associative-array"
        | "callable-array" => Type::array_of(Type::Missing),
        "list" | "non-empty-list" => list(Type::Mixed),
        "class-string" | "interface-string" | "enum-string" | "trait-string" => {
            Type::ClassString(None)
        }
        "non-empty-string"
        | "numeric-string"
        | "literal-string"
        | "lowercase-string"
        | "uppercase-string"
        | "non-empty-lowercase-string"
        | "non-empty-uppercase-string"
        | "non-empty-literal-string"
        | "truthy-string"
        | "non-falsy-string"
        | "callable-string" => Type::String,
        "integer" | "positive-int" | "negative-int" | "non-negative-int" | "non-positive-int"
        | "non-zero-int" | "int-mask" | "int-mask-of" => Type::Int,
        "boolean" => Type::Bool,
        "double" => Type::Float,
        "array-key" => Type::Union(vec![Type::Int, Type::String]),
        "numeric" => Type::Union(vec![Type::Int, Type::Float, Type::String]),
        "scalar" => Type::Union(vec![Type::Int, Type::Float, Type::String, Type::Bool]),
        "callable-object" | "stringable-object" => Type::Object,
        "pure-callable" => Type::Callable,
        "non-empty-mixed" => Type::Mixed,
        // 対応する型がない。
        "resource" | "empty" => Type::Missing,
        "never-return" | "never-returns" | "no-return" | "noreturn" => Type::Never,
        _ => return None,
    })
}

fn unquoted(text: &str) -> &str {
    let quoted = text
        .strip_prefix(['\'', '"'])
        .and_then(|text| text.strip_suffix(['\'', '"']));
    quoted.unwrap_or(text)
}
