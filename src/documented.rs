// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Bridge/Phpactor/DocblockParser/TypeConverter.php @ 8244fb37

//! docblock に書かれた型。

use std::sync::Arc;

use crate::docblock::{TypeSyntax, is_callable};
use crate::names::NameScope;
use crate::types::{ArrayKey, Type};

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
    /// 分かる所だけの型。
    ///
    /// 読めない部分のために型を決められなければ [`Type::Missing`]、型引数のためなら
    /// [`Type::Template`]。後のものは、型宣言の型も答えないために見分ける。
    #[must_use]
    pub fn known(&self, syntax: &TypeSyntax) -> Type {
        known(self.written(syntax))
    }

    /// 型引数（[`Type::Template`]）を残した、書かれたとおりの型。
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
            TypeSyntax::Callable { .. } => Type::Callable,
            // 引数の型が分からなくても、どちらかではある。
            TypeSyntax::Conditional(conditional) => match &conditional.branches {
                Some((then, otherwise)) => {
                    Type::union([self.written(then), self.written(otherwise)]).reduce()
                }
                None => Type::Missing,
            },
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
            Type::ClassString(_) => {
                Type::ClassString(arguments.first().and_then(Type::class_name).cloned())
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

/// 型引数と分からない型を、含む側から除いた型。
fn known(r#type: Type) -> Type {
    let inner = |r#type: Type| match known(r#type) {
        Type::Template(_) => Type::Missing,
        other => other,
    };
    match r#type {
        Type::Class { name, arguments } => {
            let arguments: Vec<_> = arguments.into_iter().map(inner).collect();
            let all_known = arguments.iter().all(Type::is_defined);
            Type::Class {
                name,
                arguments: if all_known { arguments } else { Vec::new() },
            }
        }
        Type::Array { key, value } => Type::Array {
            key: key
                .map(|key| inner(*key))
                .filter(Type::is_defined)
                .map(Box::new),
            value: Box::new(inner(*value)),
        },
        Type::Closure {
            parameters,
            returned,
        } => Type::Closure {
            parameters: parameters.into_iter().map(inner).collect(),
            returned: Box::new(inner(*returned)),
        },
        Type::ArrayLiteral(items) => {
            let items = items.iter().cloned();
            Type::ArrayLiteral(items.map(|(key, value)| (key, inner(value))).collect())
        }
        Type::Nullable(inner) => match known(*inner) {
            // `mixed` は null も含む。
            whole @ (Type::Missing | Type::Template(_) | Type::Mixed) => whole,
            inner => Type::Nullable(Box::new(inner)),
        },
        // 1 つでも分からなければ、全体が分からない。
        Type::Union(types) => {
            let types: Vec<_> = types.into_iter().map(known).collect();
            let template = types.iter().find(|t| matches!(t, Type::Template(_)));
            match template {
                Some(template) => template.clone(),
                None if types.contains(&Type::Mixed) => Type::Mixed,
                None if types.iter().all(Type::is_defined) => Type::union(types).reduce(),
                None => Type::Missing,
            }
        }
        // 分かる型だけでも、その型ではある。
        Type::Intersection(types) => {
            let types: Vec<_> = types.into_iter().map(known).collect();
            let (templates, types): (Vec<_>, Vec<_>) = types
                .into_iter()
                .filter(Type::is_defined)
                .partition(|t| matches!(t, Type::Template(_)));
            match templates.into_iter().next() {
                Some(template) if types.is_empty() => template,
                _ => Type::intersection(types).reduce(),
            }
        }
        other => other,
    }
}

fn unquoted(text: &str) -> &str {
    let quoted = text
        .strip_prefix(['\'', '"'])
        .and_then(|text| text.strip_suffix(['\'', '"']));
    quoted.unwrap_or(text)
}
