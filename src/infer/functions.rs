// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/FunctionStub @ 8244fb37

//! 宣言の型だけでは粗い標準の関数の型を、渡した引数から決める。
//!
//! 規則は PHP で動かした結果に合わせている。Phpactor と違い、分からない引数があれば答えず、
//! 空のことがある配列から取り出した値には null か false を含める。
//!
//! `json_decode` は宣言の `mixed` のままにする。値の範囲（配列・文字列など）を答えると、
//! `$data['key']` を文字列から読んだ 1 文字とみなしてしまう。

use mago_syntax::cst::{
    Access, Argument, ArgumentList, ArrayElement, Binary, BinaryOperator, Expression, Literal,
    Variable,
};

use super::Analyzer;
use super::array::Items;
use super::generics::is_closure;
use super::narrow::{is_single_value, members, type_check};
use super::operator::{Operation, operate};
use crate::index::{ClassKind, Parameter};
use crate::names::{text, variable_name, written};
use crate::php_value::Arithmetic;
use crate::types::{ArrayKey, Type};

const PREG_SET_ORDER: i64 = 2;
const PREG_OFFSET_CAPTURE: i64 = 256;
const PREG_UNMATCHED_AS_NULL: i64 = 512;
const PREG_SPLIT_OFFSET_CAPTURE: i64 = 4;
const PHP_URL_PORT: i64 = 2;
const PATHINFO_ALL: i64 = 15;
const ARRAY_FILTER_USE_BOTH: i64 = 1;
const ARRAY_FILTER_USE_KEY: i64 = 2;

/// 引数の意味を決める定数。標準の宣言は、定数の値を持たない。
const FLAGS: [(&str, i64); 22] = [
    ("ARRAY_FILTER_USE_BOTH", ARRAY_FILTER_USE_BOTH),
    ("ARRAY_FILTER_USE_KEY", ARRAY_FILTER_USE_KEY),
    ("PREG_PATTERN_ORDER", 1),
    ("PREG_SET_ORDER", PREG_SET_ORDER),
    ("PREG_OFFSET_CAPTURE", PREG_OFFSET_CAPTURE),
    ("PREG_UNMATCHED_AS_NULL", PREG_UNMATCHED_AS_NULL),
    ("PREG_SPLIT_NO_EMPTY", 1),
    ("PREG_SPLIT_DELIM_CAPTURE", 2),
    ("PREG_SPLIT_OFFSET_CAPTURE", PREG_SPLIT_OFFSET_CAPTURE),
    ("PHP_URL_SCHEME", 0),
    ("PHP_URL_HOST", 1),
    ("PHP_URL_PORT", PHP_URL_PORT),
    ("PHP_URL_USER", 3),
    ("PHP_URL_PASS", 4),
    ("PHP_URL_PATH", 5),
    ("PHP_URL_QUERY", 6),
    ("PHP_URL_FRAGMENT", 7),
    ("PATHINFO_DIRNAME", 1),
    ("PATHINFO_BASENAME", 2),
    ("PATHINFO_EXTENSION", 4),
    ("PATHINFO_FILENAME", 8),
    ("PATHINFO_ALL", PATHINFO_ALL),
];

/// 呼び出しの引数を、宣言の引数の順に並べたもの。
pub(super) struct Arguments<'a, 'b> {
    values: Vec<Option<(&'a Expression<'b>, &'a Type)>>,
}

impl<'a, 'b> Arguments<'a, 'b> {
    /// 展開（`...$list`）や知らない名前の引数があって、並べられなければ `None`。
    pub(super) fn new(
        list: &'a ArgumentList<'b>,
        types: &'a [Type],
        parameters: &[Parameter],
    ) -> Option<Self> {
        let mut values = Vec::with_capacity(types.len());
        for (argument, r#type) in list.arguments.iter().zip(types) {
            match argument {
                Argument::Positional(argument) if argument.ellipsis.is_some() => return None,
                Argument::Positional(argument) => values.push(Some((argument.value, r#type))),
                Argument::Named(argument) => {
                    let name = text(argument.name.value);
                    let position = parameters.iter().position(|p| *p.name == *name)?;
                    if values.len() <= position {
                        values.resize(position + 1, None);
                    }
                    values[position] = Some((argument.value, r#type));
                }
            }
        }
        Some(Self { values })
    }

    pub(super) fn get(&self, position: usize) -> Option<(&'a Expression<'b>, &'a Type)> {
        *self.values.get(position)?
    }

    pub(super) fn r#type(&self, position: usize) -> Option<&'a Type> {
        self.get(position).map(|(_, r#type)| r#type)
    }

    pub(super) fn len(&self) -> usize {
        self.values.len()
    }

    /// 省いてもよい真偽値の引数。値が分からなければ `None`。
    pub(super) fn flag(&self, position: usize, default: bool) -> Option<bool> {
        match self.r#type(position) {
            None => Some(default),
            Some(Type::BoolLiteral(value)) => Some(*value),
            Some(_) => None,
        }
    }

    /// 省いてもよい、定数の組み合わせの引数。値が分からなければ `None`。
    fn flags(&self, position: usize, default: i64) -> Option<i64> {
        match self.get(position) {
            None => Some(default),
            Some((expression, r#type)) => flags(expression, r#type),
        }
    }

    /// `position` 番目からのすべて。
    fn rest(&self, position: usize) -> Option<Vec<&'a Type>> {
        let rest = self.values.get(position..)?.iter();
        rest.map(|value| value.map(|(_, r#type)| r#type)).collect()
    }
}

fn flags(expression: &Expression, r#type: &Type) -> Option<i64> {
    match expression {
        Expression::Parenthesized(inner) => flags(inner.expression, r#type),
        Expression::Binary(Binary {
            lhs,
            operator: BinaryOperator::BitwiseOr(_),
            rhs,
        }) => Some(flags(lhs, &Type::Missing)? | flags(rhs, &Type::Missing)?),
        Expression::ConstantAccess(constant) => {
            let written = written(&constant.name);
            let name = written.trim_start_matches('\\');
            let known = FLAGS.iter().find(|(known, _)| *known == name);
            known.map(|(_, value)| *value)
        }
        Expression::Literal(Literal::Integer(integer)) => {
            integer.value.and_then(|value| value.try_into().ok())
        }
        _ => match r#type {
            Type::IntLiteral { value, .. } => Some(*value),
            _ => None,
        },
    }
}

/// ループの中で読んだ配列の型。`$list = []` の後のループでは、前の回に要素を足している。
fn in_loop(expression: &Expression, r#type: &Type) -> Type {
    match r#type {
        Type::ArrayLiteral(items) if items.is_empty() && !is_written_array(expression) => {
            Type::array_of(Type::Missing)
        }
        other => other.clone(),
    }
}

/// 配列の中身。空だと分かっている配列では、どちらも `never`。
struct Contents {
    /// 分からなければ `None`。
    key: Option<Type>,
    value: Type,
}

impl Contents {
    /// `type` の配列の中身。標準の関数に配列でないものを渡すと例外になるので、配列の部分だけを見る。
    fn of(r#type: &Type) -> Option<Self> {
        let types = members(r#type);
        // `$a + $b` の型は、`A&B` になる。
        let unknown = |t: &Type| {
            matches!(
                t,
                Type::Missing
                    | Type::Mixed
                    | Type::Iterable
                    | Type::TypedIterable { .. }
                    | Type::Intersection(_)
            )
        };
        if types.iter().any(unknown) {
            return None;
        }
        let arrays: Vec<_> = types.iter().filter(|t| t.is_array()).collect();
        if arrays.is_empty() {
            return None;
        }
        let part = |array: &Type| match array {
            Type::ArrayLiteral(items) if items.is_empty() => Self {
                key: Some(Type::Never),
                value: Type::Never,
            },
            Type::ArrayLiteral(_) => Self {
                key: Some(widen(&array.key_type())),
                value: widen(&array.value_type()),
            },
            _ => Self {
                key: Some(array.key_type()).filter(Type::is_defined),
                value: array.value_type(),
            },
        };
        Some(Self::joined(arrays.into_iter().map(part)))
    }

    fn joined(parts: impl IntoIterator<Item = Self>) -> Self {
        let (keys, values): (Vec<_>, Vec<_>) =
            parts.into_iter().map(|part| (part.key, part.value)).unzip();
        Self {
            key: keys.into_iter().collect::<Option<Vec<_>>>().map(either),
            value: either(values),
        }
    }

    fn list(value: Type) -> Self {
        Self {
            key: Some(Type::Int),
            value,
        }
    }

    fn array(self) -> Type {
        if self.value == Type::Never {
            return Type::ArrayLiteral([].into());
        }
        Type::Array {
            key: self.key.filter(Type::is_defined).map(Box::new),
            value: Box::new(self.value),
        }
    }

    /// 整数のキーは書かずに、`Foo[]` とする。
    fn plain_array(mut self) -> Type {
        self.key = self.key.filter(|key| *key != Type::Int);
        self.array()
    }
}

/// どれかの型。1 つでも分からなければ、分からない。
fn either(types: impl IntoIterator<Item = Type>) -> Type {
    let types: Vec<_> = types.into_iter().filter(|t| *t != Type::Never).collect();
    if types.is_empty() {
        Type::Never
    } else if types.iter().all(Type::is_defined) && types.contains(&Type::Mixed) {
        Type::Mixed
    } else {
        Type::known_union(types)
    }
}

/// スカラーのリテラルを、その値の属する型にする。配列の形は残す。
fn widen(r#type: &Type) -> Type {
    let widened = members(r#type).into_iter().map(|t| match t {
        // 後で要素を足す、初期値のことが多い。
        Type::ArrayLiteral(items) if items.is_empty() => Type::array_of(Type::Missing),
        Type::ArrayLiteral(_) => t,
        other => other.generalize(),
    });
    either(widened)
}

/// 配列のキーとして使った値の型。
fn as_key(r#type: &Type) -> Option<Type> {
    let widened = widen(r#type);
    let is_key = |t: &Type| matches!(t, Type::Int | Type::String | Type::ClassString(_));
    (widened == Type::Never || members(&widened).iter().all(is_key)).then_some(widened)
}

/// `array_merge` などに渡した配列すべての中身。
fn all_contents(types: &[&Type]) -> Option<Contents> {
    let parts: Option<Vec<_>> = types.iter().map(|t| Contents::of(t)).collect();
    parts.map(Contents::joined)
}

/// キーが 0 から順に並ぶリテラルの、要素の型。
fn list_items(r#type: &Type) -> Option<Vec<Type>> {
    let Type::ArrayLiteral(items) = r#type else {
        return None;
    };
    let is_next = |(at, (key, value)): (i64, &(ArrayKey, Type))| {
        (*key == ArrayKey::Int(at)).then(|| value.clone())
    };
    (0..).zip(items.iter()).map(is_next).collect()
}

fn literal_list(values: impl IntoIterator<Item = Type>) -> Type {
    let items = values.into_iter().enumerate();
    let items = items.filter_map(|(at, value)| Some((ArrayKey::Int(at.try_into().ok()?), value)));
    Type::ArrayLiteral(items.collect())
}

fn or_false(r#type: Type) -> Type {
    either([r#type, Type::BoolLiteral(false)])
}

fn or_null(r#type: Type) -> Type {
    either([r#type, Type::Null])
}

/// 決まった名前のキーを持つ配列。
fn shape(items: &[(&str, Type)]) -> Type {
    let items = items.iter();
    Type::ArrayLiteral(
        items
            .map(|(key, value)| (ArrayKey::String((*key).into()), value.clone()))
            .collect(),
    )
}

/// 正規表現で一致した 1 つの部分。
fn matched(flags: i64) -> Type {
    let part = if flags & PREG_UNMATCHED_AS_NULL == 0 {
        Type::String
    } else {
        Type::Nullable(Box::new(Type::String))
    };
    if flags & PREG_OFFSET_CAPTURE == 0 {
        part
    } else {
        literal_list([part, Type::Int])
    }
}

/// 文字列か、その配列を置き換える関数の結果。
fn replaced(subject: &Type) -> Option<Type> {
    let types = members(subject);
    let arrays = types.iter().filter(|t| t.is_array()).count();
    if arrays == types.len() {
        let key = Contents::of(subject)?.key;
        let value = Type::String;
        return Some(Contents { key, value }.array());
    }
    let unknown = |t: &Type| {
        matches!(
            t,
            Type::Missing | Type::Mixed | Type::Iterable | Type::TypedIterable { .. }
        )
    };
    (arrays == 0 && !types.iter().any(unknown)).then_some(Type::String)
}

impl Analyzer<'_> {
    /// [`Arguments`] に渡す、引数の型。
    pub(super) fn argument_types(&self, list: &ArgumentList, types: Vec<Type>) -> Vec<Type> {
        if self.loops == 0 {
            return types;
        }
        let arguments = list.arguments.iter().map(Argument::value);
        let types = arguments.zip(&types);
        types
            .map(|(argument, r#type)| in_loop(argument, r#type))
            .collect()
    }

    /// クロージャを受け取る標準の関数 `name` の引数を評価する。クロージャの引数の型は、ほかの引数から決める。
    ///
    /// 宣言に `callable(TValue)` などと書かれているものは、[`Self::apply`] に任せる。
    /// そういう呼び出しでなければ、評価せずに `None`。
    pub(super) fn callback_arguments(
        &mut self,
        name: &str,
        list: &ArgumentList,
    ) -> Option<Vec<Type>> {
        let callback = match name {
            "array_map" => 0,
            "array_filter"
            | "array_walk"
            | "usort"
            | "uasort"
            | "uksort"
            | "preg_replace_callback" => 1,
            _ => return None,
        };
        let is_plain = |argument: &Argument| matches!(argument, Argument::Positional(a) if a.ellipsis.is_none());
        let closure = list.arguments.get(callback)?.value();
        if !is_closure(closure) || !list.arguments.iter().all(is_plain) {
            return None;
        }
        let mut types = Vec::new();
        for (at, argument) in list.arguments.iter().enumerate() {
            types.push(if at == callback {
                Type::Missing
            } else {
                self.expression(argument.value())
            });
        }
        let seen = self.argument_types(list, types.clone());
        let received = Arguments::new(list, &seen, &[]).and_then(|a| received(name, &a));
        self.expected = received.unwrap_or_default();
        types[callback] = self.expression(closure);
        Some(types)
    }

    /// 標準の関数 `name` の、宣言より詳しい戻り値の型。
    pub(super) fn builtin_return(&self, name: &str, arguments: &Arguments) -> Option<Type> {
        let contents = |position: usize| Contents::of(arguments.r#type(position)?);
        let r#type = match name {
            "array_map" => self.mapped(arguments)?,
            "array_filter" => {
                let mut contents = contents(0)?;
                if arguments.r#type(1).is_none_or(|t| *t == Type::Null) {
                    contents.value = self.when_truthy(&contents.value);
                }
                contents.array()
            }
            "array_merge" => self.merged(arguments)?,
            "array_replace" => all_contents(&arguments.rest(0)?)?.array(),
            "array_values" => match list_items(arguments.r#type(0)?) {
                Some(items) => literal_list(items),
                None => Contents::list(contents(0)?.value).array(),
            },
            // 宣言の `int[]|string[]` と違い、両方が混ざることもある。
            "array_keys" => {
                let key = contents(0).and_then(|contents| contents.key);
                let either = || Type::Union(vec![Type::Int, Type::String]);
                Contents::list(key.unwrap_or_else(either)).array()
            }
            // 残した要素のキーは、文字列ならそのまま、整数なら整数のまま。
            "array_slice"
            | "array_splice"
            | "array_reverse"
            | "array_unique"
            | "array_diff"
            | "array_diff_key"
            | "array_diff_assoc"
            | "array_udiff"
            | "array_diff_ukey"
            | "array_intersect"
            | "array_intersect_key"
            | "array_intersect_assoc"
            | "array_uintersect"
            | "array_intersect_ukey"
            | "array_change_key_case" => contents(0)?.array(),
            "array_pad" => {
                Contents::joined([contents(0)?, Contents::list(widen(arguments.r#type(2)?))])
                    .array()
            }
            "array_pop" | "end" | "array_last" => self.taken(name, arguments, <[Type]>::last)?,
            "array_shift" | "reset" | "array_first" => {
                self.taken(name, arguments, <[Type]>::first)?
            }
            "current" | "next" | "prev" => or_false(contents(0)?.value),
            "array_find" => or_null(contents(0)?.value),
            "key" | "array_key_first" | "array_key_last" | "array_find_key" => {
                or_null(contents(0)?.key?)
            }
            "array_search" => or_false(contents(1)?.key?),
            "array_rand" if arguments.len() == 1 => contents(0)?.key?,
            "array_reduce" => self.reduced(arguments)?,
            "array_sum" => self.total(arguments, Arithmetic::Add)?,
            "array_product" => self.total(arguments, Arithmetic::Multiply)?,
            "array_column" => self.column(arguments)?,
            "array_combine" => Contents {
                key: as_key(&contents(0)?.value),
                value: contents(1)?.value,
            }
            .array(),
            "array_flip" => {
                let contents = contents(0)?;
                Contents {
                    key: as_key(&contents.value),
                    value: contents.key.unwrap_or(Type::Missing),
                }
                .array()
            }
            "array_fill" => Contents::list(widen(arguments.r#type(2)?)).array(),
            "array_fill_keys" => Contents {
                key: as_key(&contents(0)?.value),
                value: widen(arguments.r#type(1)?),
            }
            .array(),
            "array_count_values" => Contents {
                key: as_key(&contents(0)?.value),
                value: Type::Int,
            }
            .array(),
            "array_chunk" => {
                let chunk = contents(0)?;
                let chunk = match arguments.flag(2, false) {
                    Some(true) => chunk,
                    Some(false) => Contents::list(chunk.value),
                    None => Contents { key: None, ..chunk },
                };
                Contents::list(chunk.array()).array()
            }
            "range" => {
                let bounds = arguments.rest(0)?;
                let is_integer = |t: &&Type| widen(t) == Type::Int;
                if !bounds.iter().all(is_integer) {
                    return None;
                }
                Contents::list(Type::Int).array()
            }
            "iterator_to_array" => self.collected(arguments)?,
            "max" | "min" => match arguments.rest(0)?.as_slice() {
                [] => return None,
                [_] => contents(0)?.value,
                values => either(values.iter().map(|t| widen(t))),
            },
            "compact" => self.compacted(&arguments.rest(0)?)?,
            "call_user_func" | "call_user_func_array" => self.returned_value(arguments.r#type(0)?),
            "str_replace" | "str_ireplace" => replaced(arguments.r#type(2)?)?,
            "substr_replace" => replaced(arguments.r#type(0)?)?,
            "preg_replace" | "preg_replace_callback" | "preg_filter" => {
                match replaced(arguments.r#type(2)?)? {
                    Type::String => or_null(Type::String),
                    array => array,
                }
            }
            "preg_split" => or_false(match arguments.flags(3, 0) {
                Some(flags) if flags & PREG_SPLIT_OFFSET_CAPTURE == 0 => return None,
                Some(_) => Contents::list(literal_list([Type::String, Type::Int])).array(),
                None => Type::array_of(Type::Missing),
            }),
            "parse_url" => match arguments.flags(1, -1)? {
                -1 => or_false(shape(&[
                    ("scheme", Type::String),
                    ("host", Type::String),
                    ("port", Type::Int),
                    ("user", Type::String),
                    ("pass", Type::String),
                    ("path", Type::String),
                    ("query", Type::String),
                    ("fragment", Type::String),
                ])),
                PHP_URL_PORT => either([Type::Int, Type::Null, Type::BoolLiteral(false)]),
                _ => either([Type::String, Type::Null, Type::BoolLiteral(false)]),
            },
            "pathinfo" => match arguments.flags(1, PATHINFO_ALL)? {
                PATHINFO_ALL => {
                    let parts = ["dirname", "basename", "extension", "filename"];
                    shape(&parts.map(|part| (part, Type::String)))
                }
                _ => Type::String,
            },
            "microtime" if arguments.flag(0, false)? => Type::Float,
            "microtime" => Type::String,
            "hrtime" if arguments.flag(0, false)? => {
                either([Type::Int, Type::Float, Type::BoolLiteral(false)])
            }
            "print_r" | "var_export" if arguments.flag(1, false)? => Type::String,
            "getenv" if arguments.len() == 0 => Contents {
                key: Some(Type::String),
                value: Type::String,
            }
            .array(),
            "getenv" if widen(arguments.r#type(0)?) == Type::String => or_false(Type::String),
            "abs" => {
                let number = widen(arguments.r#type(0)?);
                Some(number).filter(|t| matches!(t, Type::Int | Type::Float))?
            }
            _ => self.checked_literal(name, arguments)?,
        };
        // 分からなければ、宣言の型の方がよい。
        Some(r#type).filter(|t| !matches!(t, Type::Missing | Type::Mixed | Type::Never))
    }

    /// `is_string('a')` などの結果。
    fn checked_literal(&self, name: &str, arguments: &Arguments) -> Option<Type> {
        // 呼び出せる関数の名前かどうかは、文字列だけでは決まらない。ループの中では、値が回ごとに変わる。
        if self.loops > 0 || name == "is_callable" {
            return None;
        }
        let checked = type_check(name).filter(|(_, exact)| *exact);
        let (wanted, _) = checked?;
        let value = arguments.r#type(0)?;
        if !is_single_value(value) {
            return None;
        }
        let wanted = members(&wanted);
        let holds = wanted.iter().any(|wanted| self.covers(wanted, value));
        Some(Type::BoolLiteral(holds))
    }

    /// 参照で渡した引数の位置と、呼び出した後の型。宣言の型でよければ `None`。
    pub(super) fn builtin_reference(
        &self,
        name: &str,
        arguments: &Arguments,
    ) -> Option<(usize, Type)> {
        if let "preg_match" | "preg_match_all" = name {
            return Some((2, matches(name, arguments.flags(3, 0))));
        }
        let before = arguments.r#type(0)?;
        // 配列でないものを渡したときや、中身の分からないときは、宣言の型。
        let contents = Contents::of(before)?;
        let after = match name {
            // 中の位置だけが変わる。
            "reset" | "end" | "next" | "prev" => before.clone(),
            "sort" | "rsort" | "usort" | "shuffle" => Contents::list(contents.value).array(),
            "asort" | "arsort" | "uasort" | "ksort" | "krsort" | "uksort" | "natsort"
            | "natcasesort" => match before {
                // 名前のキーと値の組は変わらない。
                Type::ArrayLiteral(_) if list_items(before).is_none() => before.clone(),
                _ => contents.array(),
            },
            "array_pop" | "array_shift" => match list_items(before) {
                Some(mut items) if self.loops == 0 && !items.is_empty() => {
                    items.remove(if name == "array_pop" {
                        items.len() - 1
                    } else {
                        0
                    });
                    literal_list(items)
                }
                _ => contents.array(),
            },
            "array_push" => {
                let pushed = arguments.rest(1)?;
                let array = if before.is_array() {
                    before.clone()
                } else {
                    contents.array()
                };
                let mut pushed = pushed.into_iter();
                pushed.try_fold(array, |array, value| Some(array.with_pushed(value.clone())))?
            }
            "array_unshift" => {
                let values = arguments.rest(1)?.into_iter().map(widen);
                Contents::joined([contents, Contents::list(either(values))]).array()
            }
            "array_splice" => match arguments.r#type(3) {
                None => contents.array(),
                Some(inserted) => {
                    let inserted = if inserted.scalar().is_some() {
                        widen(inserted)
                    } else {
                        Contents::of(inserted).map_or(Type::Missing, |inserted| inserted.value)
                    };
                    Contents::joined([contents, Contents::list(inserted)]).array()
                }
            },
            // コールバックが参照で受け取って、値を変えることがある。
            "array_walk" => Contents {
                value: Type::Missing,
                ..contents
            }
            .array(),
            _ => return None,
        };
        Some((0, after))
    }

    /// 書かれたとおりの要素を、必ず持つ配列か。
    ///
    /// 型だけでは決まらない。`[]` と `['a']` のどちらかになる変数の型は、`['a']` の型になる
    /// （[`Type::reduce`]）。
    pub(super) fn is_exact_array(&self, expression: &Expression) -> bool {
        match expression {
            Expression::Parenthesized(inner) => self.is_exact_array(inner.expression),
            Expression::Variable(Variable::Direct(variable)) => {
                self.loops == 0 && self.scope.fixed.contains(&variable_name(variable))
            }
            Expression::ConstantAccess(_) | Expression::Access(Access::ClassConstant(_)) => true,
            other => is_written_array(other),
        }
    }

    /// 配列の端から取り出した値。
    fn taken(
        &self,
        name: &str,
        arguments: &Arguments,
        edge: fn(&[Type]) -> Option<&Type>,
    ) -> Option<Type> {
        let (written, array) = arguments.get(0)?;
        if self.is_exact_array(written)
            && let Some(item) = list_items(array).as_deref().and_then(edge)
        {
            return Some(item.clone());
        }
        let value = Contents::of(array)?.value;
        Some(if let "reset" | "end" = name {
            or_false(value)
        } else {
            or_null(value)
        })
    }

    /// `callback` を呼んだ値。何も返さなければ null。
    fn returned_value(&self, callback: &Type) -> Type {
        match self.invoke(callback) {
            Type::Void => Type::Null,
            Type::Never => Type::Missing,
            other => other,
        }
    }

    fn mapped(&self, arguments: &Arguments) -> Option<Type> {
        let callback = arguments.r#type(0)?;
        let arrays = arguments.rest(1)?;
        // 2 つ以上の配列を渡すと、キーは捨てられる。
        let key = match arrays.as_slice() {
            [array] => Contents::of(array).and_then(|contents| contents.key),
            _ => None,
        };
        if *callback == Type::Null {
            return match arrays.as_slice() {
                [array] => Some(Contents::of(array)?.array()),
                _ => None,
            };
        }
        let value = self.returned_value(callback);
        // 空の配列を渡しても、変換した後の型を答える。
        let key = key.filter(|key| *key != Type::Never);
        Some(Contents { key, value }.plain_array())
    }

    fn merged(&self, arguments: &Arguments) -> Option<Type> {
        let arrays = arguments.rest(0)?;
        let literals = arrays.iter().map(|array| match array {
            Type::ArrayLiteral(items) => Some(items),
            _ => None,
        });
        // ループの中では、前の回に足した要素もある。
        if self.loops == 0
            && let Some(literals) = literals.collect::<Option<Vec<_>>>()
        {
            let mut merged = Items::default();
            literals.into_iter().for_each(|items| merged.spread(items));
            return Some(merged.into_type());
        }
        Some(all_contents(&arrays)?.array())
    }

    fn reduced(&self, arguments: &Arguments) -> Option<Type> {
        let returned = self.returned_value(arguments.r#type(1)?);
        let (written, array) = arguments.get(0)?;
        let is_filled = matches!(array, Type::ArrayLiteral(items) if !items.is_empty());
        if is_filled && self.is_exact_array(written) {
            return Some(returned);
        }
        // 要素がなければ、初期値のまま。
        let initial = match arguments.r#type(2) {
            None => Type::Null,
            Some(initial) if initial.is_array() => initial.clone(),
            Some(initial) => widen(initial),
        };
        Some(either([initial, returned]))
    }

    fn total(&self, arguments: &Arguments, operator: Arithmetic) -> Option<Type> {
        let (written, array) = arguments.get(0)?;
        let start = Type::int(i64::from(operator == Arithmetic::Multiply));
        if let Type::ArrayLiteral(items) = array
            && (items.is_empty() || self.is_exact_array(written))
        {
            let numbers = items.iter().map(|(_, value)| value);
            let is_number = |t: &Type| t.scalar().is_some_and(|value| value.to_number().is_some());
            if numbers.clone().all(is_number) {
                return Some(numbers.fold(start, |total, number| {
                    operate(Operation::Arithmetic(operator), total, number.clone())
                }));
            }
        }
        // 小数の合計は、空なら整数の 0 になる。
        (Contents::of(array)?.value == Type::Int).then_some(Type::Int)
    }

    fn column(&self, arguments: &Arguments) -> Option<Type> {
        let row = Contents::of(arguments.r#type(0)?)?.value;
        let value = match arguments.r#type(1)? {
            Type::Null => row.clone(),
            column => self.cell(&row, column),
        };
        let key = match arguments.r#type(2) {
            None | Some(Type::Null) => Some(Type::Int),
            // 列のない行のキーは整数になる。
            Some(_) if matches!(row, Type::Array { .. }) => None,
            Some(index) => as_key(&self.cell(&row, index)),
        };
        Some(Contents { key, value }.array())
    }

    /// `array_column` で取り出す、1 行の中の値。
    fn cell(&self, row: &Type, column: &Type) -> Type {
        let cells = members(row).into_iter().map(|row| match &row {
            Type::Null => Type::Never,
            Type::Array { value, .. } => (**value).clone(),
            Type::ArrayLiteral(_) => {
                ArrayKey::from_type(column).map_or(Type::Missing, |key| widen(&row.at(&key)))
            }
            // 列挙型でなければ、見えないプロパティかもしれない。
            _ => {
                let class = row.class_name().and_then(|name| self.index.class(name));
                match (class, column) {
                    (Some(class), Type::StringLiteral(name)) if class.kind == ClassKind::Enum => {
                        match &**name {
                            "name" => Type::String,
                            "value" => class.backing.clone().unwrap_or_default(),
                            _ => Type::Missing,
                        }
                    }
                    _ => Type::Missing,
                }
            }
        });
        either(cells)
    }

    fn collected(&self, arguments: &Arguments) -> Option<Type> {
        let iterable = arguments.r#type(0)?;
        let contents = Contents::of(iterable).unwrap_or_else(|| {
            let (key, value) = self.iterated(iterable);
            Contents {
                key: Some(widen(&key)),
                value: widen(&value),
            }
        });
        let contents = match arguments.flag(1, true) {
            Some(true) => contents,
            Some(false) => Contents::list(contents.value),
            None => Contents {
                key: None,
                ..contents
            },
        };
        Some(contents.plain_array())
    }

    /// 変数の名前と値の配列。名前の分からないものがあれば `None`。
    fn compacted(&self, names: &[&Type]) -> Option<Type> {
        let mut items = Vec::new();
        for name in names {
            match name {
                Type::StringLiteral(name) => {
                    let key = ArrayKey::String(name.clone());
                    if !items.iter().any(|(known, _)| *known == key) {
                        items.push((key, self.scope.value(name)));
                    }
                }
                Type::ArrayLiteral(names) => {
                    let names: Vec<_> = names.iter().map(|(_, name)| name).collect();
                    let Type::ArrayLiteral(inner) = self.compacted(&names)? else {
                        return None;
                    };
                    items.extend(inner.iter().cloned());
                }
                _ => return None,
            }
        }
        Some(Type::ArrayLiteral(items.into()))
    }
}

/// 標準の関数 `name` が、コールバックに渡す値の型。
fn received(name: &str, arguments: &Arguments) -> Option<Vec<Type>> {
    let known = |t: Type| Some(t).filter(|t| *t != Type::Never).unwrap_or_default();
    if name == "array_map" {
        let arrays = arguments.rest(1)?;
        // 長さの違う配列を渡すと、足りない分は null になる。
        let uneven = arrays.len() > 1;
        let values = arrays.into_iter().map(|array| {
            let value = Contents::of(array).map_or(Type::Missing, |contents| known(contents.value));
            if uneven { or_null(value) } else { value }
        });
        return Some(values.collect());
    }
    if name == "preg_replace_callback" {
        return Some(vec![Type::array_of(matched(arguments.flags(5, 0)?))]);
    }
    let contents = Contents::of(arguments.r#type(0)?)?;
    let (key, value) = (
        known(contents.key.unwrap_or_default()),
        known(contents.value),
    );
    Some(match name {
        "array_filter" => match arguments.flags(2, 0)? {
            ARRAY_FILTER_USE_KEY => vec![key],
            ARRAY_FILTER_USE_BOTH => vec![value, key],
            _ => vec![value],
        },
        "usort" | "uasort" => vec![value.clone(), value],
        "uksort" => vec![key.clone(), key],
        _ => vec![value, key],
    })
}

/// `preg_match` と `preg_match_all` が、一致した部分を入れる引数の型。
fn matches(name: &str, flags: Option<i64>) -> Type {
    let Some(flags) = flags else {
        return Type::array_of(Type::Missing);
    };
    // 名前を付けた部分があるかは調べないので、キーは分からない。
    let part = matched(flags);
    if name == "preg_match" {
        Type::array_of(part)
    } else if flags & PREG_SET_ORDER == 0 {
        Type::array_of(Contents::list(part).array())
    } else {
        Contents::list(Type::array_of(part)).array()
    }
}

/// 要素をすべて書いた配列か。
pub(super) fn is_written_array(expression: &Expression) -> bool {
    let elements = match expression {
        Expression::Array(array) => &array.elements,
        Expression::LegacyArray(array) => &array.elements,
        _ => return false,
    };
    let mut elements = elements.iter();
    !elements.any(|element| matches!(element, ArrayElement::Variadic(_)))
}
