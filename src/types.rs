// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Type @ 8244fb37

//! 推論した型。

use std::fmt;
use std::sync::{Arc, LazyLock};

use serde::{Deserialize, Serialize};

use crate::compact::{Compact, Strings, compact};
use crate::php_value::{Scalar, float_to_string};

/// 文字列のリテラルを表示するときの、最大のバイト数。
const MAX_SHOWN_STRING: usize = 255;

/// 配列の要素の型を、リテラルのまま合わせる最大の種類の数。
const MAX_ELEMENT_LITERALS: usize = 32;

static CLOSURE: LazyLock<Arc<str>> = LazyLock::new(|| "Closure".into());

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArrayKey {
    Int(i64),
    String(Arc<str>),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Type {
    /// 分からない。推測で別の型にしない。
    #[default]
    Missing,
    Mixed,
    Null,
    Void,
    Never,
    Bool,
    BoolLiteral(bool),
    Int,
    /// `written` は、10 進数でない書き方（`0xFF` など）。
    IntLiteral {
        value: i64,
        written: Option<Arc<str>>,
    },
    Float,
    FloatLiteral(f64),
    String,
    StringLiteral(Arc<str>),
    ClassString(Option<Arc<str>>),
    Object,
    Callable,
    Iterable,
    Array {
        key: Option<Box<Type>>,
        value: Box<Type>,
    },
    ArrayLiteral(Arc<[(ArrayKey, Type)]>),
    /// `arguments` は総称型の引数。書かれていなければ空。
    Class {
        name: Arc<str>,
        arguments: Vec<Type>,
    },
    /// 引数と戻り値の分かる `Closure`。
    Closure {
        parameters: Vec<Type>,
        returned: Box<Type>,
    },
    /// 列挙型 `class` の `case`。
    EnumCase {
        class: Arc<str>,
        case: Arc<str>,
    },
    /// 宣言に書かれた `self` と `static`。使う場所で [`Type::bind`] する。
    SelfClass,
    Static,
    Nullable(Box<Type>),
    Union(Vec<Type>),
    Intersection(Vec<Type>),
    /// docblock の型引数（`@template T` の `T`）。同じ名前のクラスとは別のもの。
    ///
    /// これと、`TemplateClassString`・`StaticOf`・`Conditional`・`Alias` は、使う場所で決まるもの（[`Type::replaced`]）。
    /// 索引の中だけにあり、推論した型には残さない。
    Template(Arc<str>),
    /// `class-string<T>` の `T`。
    TemplateClassString(Arc<str>),
    /// `static<K, V>`。
    StaticOf(Vec<Type>),
    /// `($x is A ? B : C)`。
    Conditional(Box<Conditional>),
    /// `class` の docblock で宣言した別名（`@phpstan-import-type`）。
    Alias {
        class: Arc<str>,
        name: Arc<str>,
    },
    /// `iterable<K, V>`。
    TypedIterable {
        key: Option<Box<Type>>,
        value: Box<Type>,
    },
    /// 引数と戻り値の分かる `callable`。
    TypedCallable {
        parameters: Vec<Type>,
        returned: Box<Type>,
    },
}

/// 引数か型引数によって決まる型。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Conditional {
    /// `$` の付いた引数の名前か、型引数の名前。
    pub subject: Arc<str>,
    /// `is not`。
    pub negated: bool,
    pub is: Type,
    pub then: Type,
    pub otherwise: Type,
}

impl Conditional {
    fn map(&self, map: impl Fn(&Type) -> Type) -> Self {
        Self {
            subject: self.subject.clone(),
            negated: self.negated,
            is: map(&self.is),
            then: map(&self.then),
            otherwise: map(&self.otherwise),
        }
    }
}

compact!(Conditional {
    subject,
    negated,
    is,
    then,
    otherwise
});

impl Compact for ArrayKey {
    fn compact(&mut self, strings: &Strings) {
        match self {
            Self::Int(_) => {}
            Self::String(key) => key.compact(strings),
        }
    }
}

impl Compact for Type {
    fn compact(&mut self, strings: &Strings) {
        // 種類を足したときに気づくように、`_` で済ませない。
        match self {
            Self::Missing
            | Self::Mixed
            | Self::Null
            | Self::Void
            | Self::Never
            | Self::Bool
            | Self::BoolLiteral(_)
            | Self::Int
            | Self::Float
            | Self::FloatLiteral(_)
            | Self::String
            | Self::Object
            | Self::Callable
            | Self::Iterable
            | Self::SelfClass
            | Self::Static => {}
            Self::IntLiteral { value: _, written } => written.compact(strings),
            Self::ClassString(name) => name.compact(strings),
            Self::StringLiteral(name) | Self::Template(name) | Self::TemplateClassString(name) => {
                name.compact(strings);
            }
            Self::Array { key, value } | Self::TypedIterable { key, value } => {
                key.compact(strings);
                value.compact(strings);
            }
            Self::ArrayLiteral(items) => items.compact(strings),
            Self::Class { name, arguments } => {
                name.compact(strings);
                arguments.compact(strings);
            }
            Self::Closure {
                parameters,
                returned,
            }
            | Self::TypedCallable {
                parameters,
                returned,
            } => {
                parameters.compact(strings);
                returned.compact(strings);
            }
            Self::EnumCase { class, case } => {
                class.compact(strings);
                case.compact(strings);
            }
            Self::Nullable(inner) => inner.compact(strings),
            Self::Union(types) | Self::Intersection(types) | Self::StaticOf(types) => {
                types.compact(strings);
            }
            Self::Conditional(conditional) => conditional.compact(strings),
            Self::Alias { class, name } => {
                class.compact(strings);
                name.compact(strings);
            }
        }
    }
}

/// 空（`empty()`）かどうか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trinary {
    True,
    False,
    Maybe,
}

impl Type {
    #[must_use]
    pub fn int(value: i64) -> Self {
        Self::IntLiteral {
            value,
            written: None,
        }
    }

    #[must_use]
    pub fn string(value: &str) -> Self {
        Self::StringLiteral(value.into())
    }

    #[must_use]
    pub fn class(name: &str) -> Self {
        Self::Class {
            name: name.into(),
            arguments: Vec::new(),
        }
    }

    /// クラスなら、その名前。
    #[must_use]
    pub fn class_name(&self) -> Option<&Arc<str>> {
        match self {
            Self::Class { name, .. } | Self::EnumCase { class: name, .. } => Some(name),
            Self::Closure { .. } => Some(&CLOSURE),
            _ => None,
        }
    }

    /// `yield` を含む関数の戻り値。`key` は、キーを書いた `yield` があるときだけ。`returned` は、中の
    /// `return` の値（なければ分からないとする）。
    #[must_use]
    pub fn generator(key: Option<Self>, value: Self, returned: Self) -> Self {
        Self::Class {
            name: "Generator".into(),
            arguments: match key {
                key if returned.is_defined() => {
                    vec![key.unwrap_or(Self::Int), value, Self::Mixed, returned]
                }
                Some(key) if key.is_defined() || value.is_defined() => vec![key, value],
                None if value.is_defined() => vec![value],
                _ => Vec::new(),
            },
        }
    }

    /// `::` の左や、呼び出せる配列の先頭で、この値が指すクラス。
    #[must_use]
    pub fn named_class(self) -> Self {
        match self {
            Self::ClassString(Some(name)) => Self::class(&name),
            Self::StringLiteral(name) => Self::class(name.trim_start_matches('\\')),
            other => other,
        }
    }

    /// `yield from` の結果になる、ジェネレーターの `return` の値。
    #[must_use]
    pub fn generator_return(&self) -> Self {
        match self {
            Self::Class { name, arguments } if is_generator(name) => {
                arguments.get(3).cloned().unwrap_or(Self::Missing)
            }
            _ => Self::Missing,
        }
    }

    /// 何を渡すかの分からない `Generator`。
    #[must_use]
    pub fn is_plain_generator(&self) -> bool {
        matches!(self, Self::Class { name, arguments } if arguments.is_empty() && is_generator(name))
    }

    #[must_use]
    pub fn is_number_or_bool(&self) -> bool {
        matches!(
            self,
            Self::Bool
                | Self::BoolLiteral(_)
                | Self::Int
                | Self::IntLiteral { .. }
                | Self::Float
                | Self::FloatLiteral(_)
        )
    }

    /// `declared` と書かれた定数やプロパティに入れた後の型。
    ///
    /// スカラーは、書かれた型に合わせて変換されることがある（`float` に入れた `1` は `1.0`）。
    #[must_use]
    pub fn stored_as(&self, declared: &Self) -> Self {
        let members = |r#type: &Self| match Self::union([r#type.generalize()]) {
            Self::Union(types) => types,
            other => vec![other],
        };
        let declared_members = members(declared);
        let is_kept = |t: &Self| {
            let scalar = t.is_number_or_bool() || *t == Self::String;
            !scalar || declared_members.contains(t)
        };
        match (self, declared) {
            (Self::Missing, _) => declared.clone(),
            (_, Self::Missing | Self::Mixed) => self.clone(),
            _ if members(self).iter().all(is_kept) => self.clone(),
            _ => declared.clone(),
        }
    }

    /// `self` と `static` を、使う場所での型に置き換える。
    #[must_use]
    pub fn bind(&self, self_class: &Self, r#static: &Self) -> Self {
        let bind = |r#type: &Self| r#type.bind(self_class, r#static);
        match self {
            Self::SelfClass => self_class.clone(),
            Self::Static => r#static.clone(),
            Self::Class { name, arguments } => Self::Class {
                name: name.clone(),
                arguments: arguments.iter().map(bind).collect(),
            },
            Self::Closure {
                parameters,
                returned,
            } => Self::Closure {
                parameters: parameters.iter().map(bind).collect(),
                returned: Box::new(bind(returned)),
            },
            Self::Array { key, value } => Self::Array {
                key: key.as_deref().map(|key| Box::new(bind(key))),
                value: Box::new(bind(value)),
            },
            Self::ArrayLiteral(items) => Self::ArrayLiteral(
                items
                    .iter()
                    .map(|(key, value)| (key.clone(), bind(value)))
                    .collect(),
            ),
            Self::Nullable(inner) => Self::Nullable(Box::new(bind(inner))),
            Self::Union(types) => Self::union(types.iter().map(bind)).reduce(),
            Self::Intersection(types) => Self::intersection(types.iter().map(bind)).reduce(),
            Self::StaticOf(arguments) => Self::StaticOf(arguments.iter().map(bind).collect()),
            Self::Conditional(conditional) => Self::Conditional(Box::new(conditional.map(bind))),
            Self::TypedIterable { key, value } => Self::TypedIterable {
                key: key.as_deref().map(|key| Box::new(bind(key))),
                value: Box::new(bind(value)),
            },
            Self::TypedCallable {
                parameters,
                returned,
            } => Self::TypedCallable {
                parameters: parameters.iter().map(bind).collect(),
                returned: Box::new(bind(returned)),
            },
            other => other.clone(),
        }
    }

    /// 使う場所で決まるものを、中に含むか。
    #[must_use]
    pub fn has_placeholders(&self) -> bool {
        let any = |types: &[Self]| types.iter().any(Self::has_placeholders);
        let is = |r#type: &Option<Box<Self>>| r#type.as_ref().is_some_and(|t| t.has_placeholders());
        match self {
            Self::Template(_)
            | Self::TemplateClassString(_)
            | Self::StaticOf(_)
            | Self::Conditional(_)
            | Self::Alias { .. } => true,
            Self::Class { arguments, .. } => any(arguments),
            Self::Closure {
                parameters,
                returned,
            }
            | Self::TypedCallable {
                parameters,
                returned,
            } => any(parameters) || returned.has_placeholders(),
            Self::Array { key, value } | Self::TypedIterable { key, value } => {
                is(key) || value.has_placeholders()
            }
            Self::ArrayLiteral(items) => items.iter().any(|(_, value)| value.has_placeholders()),
            Self::Nullable(inner) => inner.has_placeholders(),
            Self::Union(types) | Self::Intersection(types) => any(types),
            _ => false,
        }
    }

    /// この型か、中に含む型のどれかが、`wanted` に当たるか。
    pub fn contains(&self, wanted: &dyn Fn(&Self) -> bool) -> bool {
        let any = |types: &[Self]| types.iter().any(|t| t.contains(wanted));
        let is = |r#type: &Option<Box<Self>>| r#type.as_ref().is_some_and(|t| t.contains(wanted));
        if wanted(self) {
            return true;
        }
        match self {
            Self::Class {
                arguments: types, ..
            }
            | Self::StaticOf(types)
            | Self::Union(types)
            | Self::Intersection(types) => any(types),
            Self::Closure {
                parameters,
                returned,
            }
            | Self::TypedCallable {
                parameters,
                returned,
            } => any(parameters) || returned.contains(wanted),
            Self::Array { key, value } | Self::TypedIterable { key, value } => {
                is(key) || value.contains(wanted)
            }
            Self::ArrayLiteral(items) => items.iter().any(|(_, value)| value.contains(wanted)),
            Self::Nullable(inner) => inner.contains(wanted),
            Self::Conditional(conditional) => {
                let Conditional {
                    is,
                    then,
                    otherwise,
                    ..
                } = &**conditional;
                [is, then, otherwise].iter().any(|t| t.contains(wanted))
            }
            _ => false,
        }
    }

    /// 使う場所で決まるまで、どの種類の型かも分からないか（`Foo<T>` は、`Foo` とは分かる）。
    #[must_use]
    pub fn is_open(&self) -> bool {
        match self {
            Self::Template(_) | Self::StaticOf(_) | Self::Conditional(_) | Self::Alias { .. } => {
                true
            }
            Self::Nullable(inner) => inner.is_open(),
            Self::Union(types) | Self::Intersection(types) => types.iter().any(Self::is_open),
            _ => false,
        }
    }

    /// 使う場所で決まるもの（`Template`・`StaticOf`・`Conditional`・`Alias`）を `with` の答えに置き換える。`None` なら残す。
    ///
    /// 分からない部分（[`Type::Missing`]）は、含む側の形に合わせて除く。合併は、1 つでも分からなければ
    /// 全体が分からない。
    #[must_use]
    pub fn replaced(&self, with: &dyn Fn(&Self) -> Option<Self>) -> Self {
        let inner = |r#type: &Self| r#type.replaced(with);
        let all = |types: &[Self]| types.iter().map(inner).collect::<Vec<_>>();
        let known = |r#type: &Option<Box<Self>>| {
            let r#type = r#type.as_deref().map(inner);
            r#type.filter(Self::is_defined).map(Box::new)
        };
        match self {
            Self::Template(_) | Self::Alias { .. } => with(self).unwrap_or_else(|| self.clone()),
            Self::StaticOf(arguments) => {
                with(self).unwrap_or_else(|| Self::StaticOf(all(arguments)))
            }
            Self::Conditional(conditional) => {
                with(self).unwrap_or_else(|| Self::Conditional(Box::new(conditional.map(inner))))
            }
            Self::TemplateClassString(name) => match with(&Self::Template(name.clone())) {
                Some(Self::Template(name)) => Self::TemplateClassString(name),
                Some(r#type) => Self::ClassString(r#type.class_name().cloned()),
                None => self.clone(),
            },
            Self::Class { name, arguments } => {
                let arguments = all(arguments);
                let any_known = arguments.iter().any(Self::is_defined);
                Self::Class {
                    name: name.clone(),
                    arguments: if any_known { arguments } else { Vec::new() },
                }
            }
            Self::Closure {
                parameters,
                returned,
            } => Self::Closure {
                parameters: all(parameters),
                returned: Box::new(inner(returned)),
            },
            Self::TypedCallable {
                parameters,
                returned,
            } => Self::TypedCallable {
                parameters: all(parameters),
                returned: Box::new(inner(returned)),
            },
            Self::Array { key, value } => Self::Array {
                key: known(key),
                value: Box::new(inner(value)),
            },
            Self::TypedIterable { key, value } => match (known(key), inner(value)) {
                (None, Self::Missing) => Self::Iterable,
                (key, value) => Self::TypedIterable {
                    key,
                    value: Box::new(value),
                },
            },
            Self::ArrayLiteral(items) => {
                let items = items.iter();
                Self::ArrayLiteral(
                    items
                        .map(|(key, value)| (key.clone(), inner(value)))
                        .collect(),
                )
            }
            Self::Nullable(nullable) => match inner(nullable) {
                // `mixed` は null も含む。
                whole @ (Self::Missing | Self::Mixed) => whole,
                inner => Self::union([Self::Null, inner]).reduce(),
            },
            Self::Union(types) => {
                let types = all(types);
                if types.contains(&Self::Missing) {
                    Self::Missing
                } else if types.contains(&Self::Mixed) {
                    Self::Mixed
                } else {
                    Self::union(types).reduce()
                }
            }
            // 分かる型だけでも、その型ではある。
            Self::Intersection(types) => {
                let types = all(types).into_iter().filter(Self::is_defined);
                Self::intersection(types).reduce()
            }
            other => other.clone(),
        }
    }

    /// 要素の型だけが分かる配列。
    #[must_use]
    pub fn array_of(value: Self) -> Self {
        Self::Array {
            key: None,
            value: Box::new(value),
        }
    }

    #[must_use]
    pub fn from_scalar(value: Scalar) -> Self {
        match value {
            Scalar::Null => Self::Null,
            Scalar::Bool(value) => Self::BoolLiteral(value),
            Scalar::Int(value) => Self::int(value),
            Scalar::Float(value) => Self::FloatLiteral(value),
            Scalar::String(value) => Self::string(&value),
        }
    }

    /// リテラルの値。
    #[must_use]
    pub fn scalar(&self) -> Option<Scalar> {
        Some(match self {
            Self::Null => Scalar::Null,
            Self::BoolLiteral(value) => Scalar::Bool(*value),
            Self::IntLiteral { value, .. } => Scalar::Int(*value),
            Self::FloatLiteral(value) => Scalar::Float(*value),
            Self::StringLiteral(value) => Scalar::String(value.to_string()),
            Self::ClassString(Some(name)) => Scalar::String(name.to_string()),
            _ => return None,
        })
    }

    #[must_use]
    pub fn is_defined(&self) -> bool {
        !matches!(self, Self::Missing)
    }

    #[must_use]
    pub fn is_array(&self) -> bool {
        matches!(self, Self::Array { .. } | Self::ArrayLiteral(_))
    }

    /// 重複を除き、入れ子の合併と null を平らにした合併。1 つだけでも `Union` のまま返す。
    #[must_use]
    pub fn union(types: impl IntoIterator<Item = Self>) -> Self {
        let mut unique = Vec::new();
        for r#type in types {
            match r#type {
                Self::Union(types) => types.into_iter().for_each(|t| push_unique(&mut unique, t)),
                Self::Nullable(inner) => {
                    push_unique(&mut unique, Self::Null);
                    push_unique(&mut unique, *inner);
                }
                // 値のない型は、合わせても何も加わらない。
                Self::Never => {}
                other => push_unique(&mut unique, other),
            }
        }
        Self::Union(unique)
    }

    #[must_use]
    pub fn intersection(types: impl IntoIterator<Item = Self>) -> Self {
        let mut unique = Vec::new();
        for r#type in types {
            match r#type {
                Self::Intersection(types) => {
                    types.into_iter().for_each(|t| push_unique(&mut unique, t));
                }
                other => push_unique(&mut unique, other),
            }
        }
        Self::Intersection(unique)
    }

    /// 分かっている型だけを合わせて、最も簡単な形にする。
    #[must_use]
    pub fn join(types: impl IntoIterator<Item = Self>) -> Self {
        match Self::union(types) {
            Self::Union(types) => {
                Self::Union(types.into_iter().filter(Self::is_defined).collect()).reduce()
            }
            other => other,
        }
    }

    /// すべて分かるときだけ合わせる。1 つでも分からなければ、分からないとする。
    #[must_use]
    pub fn known_union(types: impl IntoIterator<Item = Self>) -> Self {
        let types: Vec<Self> = types.into_iter().collect();
        if types.iter().all(Self::is_defined) {
            Self::join(types)
        } else {
            Self::Missing
        }
    }

    #[must_use]
    pub fn reduce(self) -> Self {
        let (mut types, is_union) = match self {
            Self::Union(types) => (types, true),
            Self::Intersection(types) => (types, false),
            other => return other,
        };
        if is_union {
            // 中身の分かった配列があれば、空の配列はその初期値とみなす。
            let empty = |t: &Self| matches!(t, Self::ArrayLiteral(items) if items.is_empty());
            if types.iter().any(|t| t.is_array() && !empty(t)) {
                types.retain(|t| !empty(t));
            }
        }
        match types.len() {
            0 => Self::Missing,
            1 => types.remove(0),
            2 if is_union && types.contains(&Self::Null) => {
                types.retain(|t| *t != Self::Null);
                Self::Nullable(Box::new(types.remove(0)))
            }
            _ if is_union => Self::Union(types),
            _ => Self::Intersection(types),
        }
    }

    #[must_use]
    pub fn is_nullable(&self) -> bool {
        match self {
            Self::Nullable(_) => true,
            Self::Union(types) => types.contains(&Self::Null),
            _ => false,
        }
    }

    #[must_use]
    pub fn strip_null(self) -> Self {
        match self {
            Self::Nullable(inner) => *inner,
            Self::Union(types) => {
                Self::Union(types.into_iter().filter(|t| *t != Self::Null).collect()).reduce()
            }
            other => other,
        }
    }

    /// リテラルを、その値の属する型にする。
    #[must_use]
    pub fn generalize(&self) -> Self {
        match self {
            Self::BoolLiteral(_) => Self::Bool,
            Self::IntLiteral { .. } => Self::Int,
            Self::FloatLiteral(_) => Self::Float,
            Self::StringLiteral(_) => Self::String,
            Self::ArrayLiteral(_) => Self::Array {
                key: Some(Box::new(self.key_type().generalize())),
                value: Box::new(self.value_type().generalize()),
            },
            Self::Array { key, value } => Self::Array {
                key: key.as_deref().map(|key| Box::new(key.generalize())),
                value: Box::new(value.generalize()),
            },
            Self::EnumCase { class, .. } => Self::class(class),
            Self::Nullable(inner) => Self::Nullable(Box::new(inner.generalize())),
            Self::Union(types) => Self::union(types.iter().map(Self::generalize)).reduce(),
            other => other.clone(),
        }
    }

    /// PHP が動かすときに確かめる所までに広げた型。docblock でしか書けないことは落とす。
    ///
    /// 型宣言にどう書いたかが、これだけからは決まらなければ `None`。
    #[must_use]
    pub fn checked(&self) -> Option<Self> {
        Some(match self {
            Self::Null
            | Self::Bool
            | Self::Int
            | Self::Float
            | Self::String
            | Self::Object
            | Self::Callable
            | Self::Iterable
            | Self::SelfClass
            | Self::Static => self.clone(),
            Self::BoolLiteral(_)
            | Self::IntLiteral { .. }
            | Self::FloatLiteral(_)
            | Self::StringLiteral(_) => self.generalize(),
            Self::ClassString(_) | Self::TemplateClassString(_) => Self::String,
            Self::Array { .. } | Self::ArrayLiteral(_) => Self::array_of(Self::Missing),
            Self::Class { name, .. } => Self::class(name),
            Self::Closure { .. } => Self::class("Closure"),
            Self::StaticOf(_) => Self::Static,
            Self::TypedIterable { .. } => Self::Iterable,
            Self::TypedCallable { .. } => Self::Callable,
            Self::Nullable(inner) => Self::union([Self::Null, inner.checked()?]),
            Self::Union(types) => {
                let types: Option<Vec<_>> = types.iter().map(Self::checked).collect();
                Self::union(types?)
            }
            _ => return None,
        })
    }

    /// 反復したときの要素の型。
    #[must_use]
    pub fn value_type(&self) -> Self {
        match self {
            Self::Array { value, .. } | Self::TypedIterable { value, .. } => (**value).clone(),
            Self::ArrayLiteral(items) => {
                element_union(items.iter().map(|(_, value)| value.clone()))
            }
            Self::Class { name, arguments } if is_generator(name) => match &arguments[..] {
                [value] | [_, value, ..] => value.clone(),
                [] => Self::Missing,
            },
            Self::Union(types) => Self::join(types.iter().map(Self::value_type)),
            Self::Nullable(inner) => inner.value_type(),
            _ => Self::Missing,
        }
    }

    /// 反復したときのキーの型。
    #[must_use]
    pub fn key_type(&self) -> Self {
        match self {
            Self::Array { key: Some(key), .. } | Self::TypedIterable { key: Some(key), .. } => {
                (**key).clone()
            }
            Self::ArrayLiteral(items) => element_union(items.iter().map(|(key, _)| key.r#type())),
            Self::Class { name, arguments } if is_generator(name) => match &arguments[..] {
                [key, _, ..] => key.clone(),
                _ => Self::Missing,
            },
            Self::Union(types) => Self::join(types.iter().map(Self::key_type)),
            Self::Nullable(inner) => inner.key_type(),
            _ => Self::Missing,
        }
    }

    /// この型の値を、配列のキーにしたときの型。null は `""`、真偽値と小数は整数になる。
    #[must_use]
    pub fn as_key(self) -> Self {
        match self {
            Self::Null => Self::String,
            Self::Bool | Self::Float => Self::Int,
            Self::Nullable(inner) => Self::known_union([inner.as_key(), Self::String]),
            Self::Union(types) => Self::known_union(types.iter().cloned().map(Self::as_key)),
            other => other,
        }
    }

    /// `$array[$key]` の型。
    #[must_use]
    pub fn at(&self, key: &ArrayKey) -> Self {
        match self {
            Self::ArrayLiteral(items) => items
                .iter()
                .find(|(candidate, _)| candidate == key)
                .map_or(Self::Missing, |(_, value)| value.clone()),
            Self::Array { value, .. } => (**value).clone(),
            Self::String | Self::StringLiteral(_) => Self::String,
            Self::Nullable(inner) => inner.at(key),
            Self::Union(types) => Self::join(types.iter().map(|t| t.at(key))),
            _ => Self::Missing,
        }
    }

    /// `$array[$key] = $value` の後の配列の型。
    #[must_use]
    pub fn with_item(&self, key: &Self, value: Self) -> Self {
        let Self::ArrayLiteral(items) = self else {
            return self.with_general_item(key, &value);
        };
        match ArrayKey::from_type(key) {
            Some(key) => {
                let mut items = items.to_vec();
                match items.iter_mut().find(|(candidate, _)| *candidate == key) {
                    Some(item) => item.1 = value,
                    None => items.push((key, value)),
                }
                Self::ArrayLiteral(items.into())
            }
            None if items.is_empty() => Self::Array {
                key: Some(Box::new(key.generalize().as_key())),
                value: Box::new(value),
            },
            None => self.with_general_item(key, &value),
        }
    }

    /// `$array[] = $value` の後の配列の型。
    #[must_use]
    pub fn with_pushed(&self, value: Self) -> Self {
        match self {
            Self::ArrayLiteral(items) if value.scalar().is_some() || value.is_array() => {
                self.with_item(&Self::int(next_index(items)), value)
            }
            Self::ArrayLiteral(items) if items.is_empty() => Self::array_of(value),
            _ => self.with_general_item(&Self::Int, &value),
        }
    }

    /// 要素を足した後の、キーと要素の種類だけの分かる配列。前の種類が分からなければ、足した後も分からない。
    fn with_general_item(&self, key: &Self, value: &Self) -> Self {
        let before = self.generalize();
        let value = Self::known_union([before.value_type(), value.generalize()]);
        let key = match before {
            Self::Array { key: before, .. } => before
                .map(|before| Box::new(Self::known_union([*before, key.generalize().as_key()]))),
            _ => None,
        };
        Self::Array {
            key,
            value: Box::new(value),
        }
    }

    #[must_use]
    pub fn is_empty_value(&self) -> Trinary {
        if let Some(value) = self.scalar() {
            return if value.truthy() {
                Trinary::False
            } else {
                Trinary::True
            };
        }
        match self {
            Self::ArrayLiteral(items) if items.is_empty() => Trinary::True,
            Self::ArrayLiteral(_)
            | Self::Class { .. }
            | Self::Closure { .. }
            | Self::EnumCase { .. }
            | Self::Object => Trinary::False,
            _ => Trinary::Maybe,
        }
    }

    /// 真偽値にした型。
    #[must_use]
    pub fn to_bool(&self) -> Self {
        match self.is_empty_value() {
            Trinary::True => Self::BoolLiteral(false),
            Trinary::False => Self::BoolLiteral(true),
            Trinary::Maybe => Self::Bool,
        }
    }
}

impl ArrayKey {
    /// PHP が配列のキーとして使う値。キーにできなければ `None`。
    #[must_use]
    pub fn from_type(r#type: &Type) -> Option<Self> {
        #[allow(clippy::cast_possible_truncation)]
        Some(match r#type.scalar()? {
            Scalar::Null => Self::String("".into()),
            Scalar::Bool(value) => Self::Int(i64::from(value)),
            Scalar::Int(value) => Self::Int(value),
            Scalar::Float(value) => Self::Int(value as i64),
            Scalar::String(value) => match value.parse::<i64>() {
                // `"01"` や `"+1"` は文字列のまま。
                Ok(number) if number.to_string() == value => Self::Int(number),
                _ => Self::String(value.into()),
            },
        })
    }

    fn r#type(&self) -> Type {
        match self {
            Self::Int(value) => Type::int(*value),
            Self::String(value) => Type::StringLiteral(value.clone()),
        }
    }
}

/// キーを省いて足した要素のキー。
fn next_index(items: &[(ArrayKey, Type)]) -> i64 {
    items
        .iter()
        .filter_map(|(key, _)| match key {
            ArrayKey::Int(value) => Some(value.saturating_add(1)),
            ArrayKey::String(_) => None,
        })
        .max()
        .unwrap_or(0)
}

fn push_unique(types: &mut Vec<Type>, r#type: Type) {
    if !types.contains(&r#type) {
        types.push(r#type);
    }
}

fn is_generator(class: &str) -> bool {
    class.eq_ignore_ascii_case("Generator")
}

/// 配列の要素のどれか。種類が多ければ一般化し、それでも多ければ `mixed`。
fn element_union(types: impl Iterator<Item = Type> + Clone) -> Type {
    let distinct = |types: &mut dyn Iterator<Item = Type>| {
        let mut unique = Vec::new();
        for r#type in types {
            push_unique(&mut unique, r#type);
            if unique.len() > MAX_ELEMENT_LITERALS {
                return None;
            }
        }
        Some(unique)
    };
    distinct(&mut types.clone())
        .or_else(|| distinct(&mut types.map(|t| t.generalize())))
        .map_or(Type::Mixed, Type::known_union)
}

impl fmt::Display for ArrayKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(value) => value.fmt(f),
            Self::String(value) => f.write_str(value),
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("<missing>"),
            Self::Mixed => f.write_str("mixed"),
            Self::Null => f.write_str("null"),
            Self::Void => f.write_str("void"),
            Self::Never => f.write_str("never"),
            Self::Bool => f.write_str("bool"),
            Self::BoolLiteral(value) => value.fmt(f),
            Self::Int => f.write_str("int"),
            Self::IntLiteral {
                written: Some(written),
                ..
            } => f.write_str(written),
            Self::IntLiteral { value, .. } => value.fmt(f),
            Self::Float => f.write_str("float"),
            Self::FloatLiteral(value) => f.write_str(&float_to_string(*value)),
            Self::String => f.write_str("string"),
            Self::StringLiteral(value) if value.len() > MAX_SHOWN_STRING => {
                write!(
                    f,
                    "\"{}...\"",
                    &value[..value.floor_char_boundary(MAX_SHOWN_STRING - 3)]
                )
            }
            Self::StringLiteral(value) => write!(f, "\"{value}\""),
            Self::ClassString(None) => f.write_str("class-string"),
            Self::ClassString(Some(name)) => write!(f, "class-string<{name}>"),
            Self::Object => f.write_str("object"),
            Self::Callable => f.write_str("callable"),
            Self::Iterable => f.write_str("iterable"),
            Self::Array { value, .. } if **value == Self::Missing => f.write_str("array"),
            Self::Array { key: None, value } => match **value {
                Self::Union(_) | Self::Intersection(_) | Self::Nullable(_) => {
                    write!(f, "({value})[]")
                }
                _ => write!(f, "{value}[]"),
            },
            Self::Array {
                key: Some(key),
                value,
            } => write!(f, "array<{key},{value}>"),
            Self::ArrayLiteral(items) => {
                let is_list = (0..)
                    .zip(items.iter())
                    .all(|(i, (key, _))| *key == ArrayKey::Int(i));
                f.write_str("array{")?;
                for (index, (key, value)) in items.iter().enumerate() {
                    if index > 0 {
                        f.write_str(",")?;
                    }
                    if !is_list {
                        write!(f, "{key}:")?;
                    }
                    value.fmt(f)?;
                }
                f.write_str("}")
            }
            Self::Class { name, arguments } => {
                f.write_str(name)?;
                for (index, argument) in arguments.iter().enumerate() {
                    write!(f, "{}{argument}", if index == 0 { "<" } else { "," })?;
                }
                if arguments.is_empty() {
                    Ok(())
                } else {
                    f.write_str(">")
                }
            }
            Self::Closure {
                parameters,
                returned,
            } => {
                f.write_str("Closure(")?;
                for (index, parameter) in parameters.iter().enumerate() {
                    write!(f, "{}{parameter}", if index == 0 { "" } else { "," })?;
                }
                f.write_str(")")?;
                if returned.is_defined() {
                    write!(f, ": {returned}")?;
                }
                Ok(())
            }
            Self::EnumCase { class, case } => write!(f, "enum({class}::{case})"),
            Self::SelfClass => f.write_str("self"),
            Self::Static => f.write_str("static"),
            Self::Nullable(inner) => write!(f, "?{inner}"),
            Self::Union(types) => write_joined(f, types, "|"),
            Self::Intersection(types) => write_joined(f, types, "&"),
            Self::Template(name) | Self::Alias { name, .. } => f.write_str(name),
            Self::TemplateClassString(name) => write!(f, "class-string<{name}>"),
            Self::StaticOf(arguments) => {
                f.write_str("static<")?;
                write_list(f, arguments)?;
                f.write_str(">")
            }
            Self::Conditional(conditional) => {
                let Conditional {
                    subject,
                    negated,
                    is,
                    then,
                    otherwise,
                } = &**conditional;
                let not = if *negated { "not " } else { "" };
                write!(f, "({subject} is {not}{is} ? {then} : {otherwise})")
            }
            Self::TypedIterable { key, value } => {
                f.write_str("iterable<")?;
                if let Some(key) = key {
                    write!(f, "{key},")?;
                }
                write!(f, "{value}>")
            }
            Self::TypedCallable {
                parameters,
                returned,
            } => {
                f.write_str("callable(")?;
                write_list(f, parameters)?;
                f.write_str(")")?;
                if returned.is_defined() {
                    write!(f, ": {returned}")?;
                }
                Ok(())
            }
        }
    }
}

fn write_list(f: &mut fmt::Formatter<'_>, types: &[Type]) -> fmt::Result {
    for (index, r#type) in types.iter().enumerate() {
        write!(f, "{}{type}", if index == 0 { "" } else { "," })?;
    }
    Ok(())
}

fn write_joined(f: &mut fmt::Formatter<'_>, types: &[Type], separator: &str) -> fmt::Result {
    for (index, r#type) in types.iter().enumerate() {
        if index > 0 {
            f.write_str(separator)?;
        }
        match r#type {
            Type::Union(inner) | Type::Intersection(inner) if inner.len() > 1 => {
                write!(f, "({type})")?;
            }
            _ => write!(f, "{type}")?,
        }
    }
    Ok(())
}
