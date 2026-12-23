// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! 値どうしの演算。

use std::cmp::Ordering;

use crate::php_value::{Arithmetic, Scalar, arithmetic};
use crate::types::Type;

/// 代入の演算子を含む、2 つの値の演算。
#[derive(Clone, Copy)]
pub(super) enum Operation {
    Arithmetic(Arithmetic),
    Concat,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
    Coalesce,
}

/// 値を比べられれば、その結果（大小が決まらなければ中が `None`）。
#[allow(clippy::option_option)]
pub(super) fn compare(left: &Type, right: &Type) -> Option<Option<Ordering>> {
    Some(left.scalar()?.loose_compare(&right.scalar()?))
}

pub(super) fn identical(left: &Type, right: &Type, expected: bool) -> Type {
    match (left.scalar(), right.scalar()) {
        (Some(left), Some(right)) => Type::BoolLiteral((left == right) == expected),
        _ => Type::Bool,
    }
}

/// 両辺の値が分かるときだけ計算する。
pub(super) fn logical(left: &Type, right: &Type, evaluate: impl Fn(bool, bool) -> bool) -> Type {
    match (left.to_bool(), right.to_bool()) {
        (Type::BoolLiteral(left), Type::BoolLiteral(right)) => {
            Type::BoolLiteral(evaluate(left, right))
        }
        _ => Type::Bool,
    }
}

pub(super) fn operate(operation: Operation, left: Type, right: Type) -> Type {
    match operation {
        // 空の配列に、中身の分からない配列を足したら、中身は分からない。
        Operation::Arithmetic(Arithmetic::Add)
            if left == Type::ArrayLiteral([].into()) && !right.is_defined() =>
        {
            Type::array_of(Type::Missing)
        }
        Operation::Arithmetic(Arithmetic::Add) if left.is_array() => {
            Type::intersection([left, right]).reduce()
        }
        Operation::Arithmetic(operator) => calculate(operator, &left, &right),
        Operation::Concat => match (left.scalar(), right.scalar()) {
            (Some(left), Some(right)) => {
                Type::string(&(left.to_php_string() + &right.to_php_string()))
            }
            _ => Type::String,
        },
        Operation::Coalesce => match left {
            // 分からない値は、null とは限らない。
            Type::Null => right,
            left if left.is_nullable() => Type::known_union([left.strip_null(), right]),
            left => left,
        },
        Operation::BitAnd
        | Operation::BitOr
        | Operation::BitXor
        | Operation::ShiftLeft
        | Operation::ShiftRight => match (&left, &right) {
            (Type::IntLiteral { value: a, .. }, Type::IntLiteral { value: b, .. }) => {
                bitwise(operation, *a, *b).map_or(Type::Int, Type::int)
            }
            (Type::String | Type::StringLiteral(_), Type::String | Type::StringLiteral(_)) => {
                Type::String
            }
            _ => Type::Int,
        },
    }
}

fn bitwise(operation: Operation, a: i64, b: i64) -> Option<i64> {
    Some(match operation {
        Operation::BitAnd => a & b,
        Operation::BitOr => a | b,
        Operation::BitXor => a ^ b,
        // 負の数だけずらすと、PHP では例外になる。
        Operation::ShiftLeft if b >= 64 => 0,
        Operation::ShiftLeft => a.wrapping_shl(u32::try_from(b).ok()?),
        Operation::ShiftRight => a >> u32::try_from(b.min(63)).ok()?,
        _ => return None,
    })
}

fn calculate(operator: Arithmetic, left: &Type, right: &Type) -> Type {
    let numbers = (
        left.scalar().and_then(|value| value.to_number()),
        right.scalar().and_then(|value| value.to_number()),
    );
    if let (Some(left), Some(right)) = &numbers {
        return Type::from_scalar(arithmetic(operator, left, right));
    }
    let is_float = |r#type: &Type, value: &Option<Scalar>| {
        *r#type == Type::Float || matches!(value, Some(Scalar::Float(_)))
    };
    let known = left.is_defined() && right.is_defined();
    if known
        && operator != Arithmetic::Modulo
        && (is_float(left, &numbers.0) || is_float(right, &numbers.1))
    {
        return Type::Float;
    }
    let is_integer = |r#type: &Type| {
        matches!(
            r#type,
            Type::Int | Type::IntLiteral { .. } | Type::Bool | Type::BoolLiteral(_) | Type::Null
        )
    };
    match operator {
        Arithmetic::Modulo => Type::Int,
        _ if !left.is_defined() || !right.is_defined() => Type::Missing,
        // 割り切れなければ `float` になる。負の数のべき乗も同じ。
        Arithmetic::Divide | Arithmetic::Power => Type::Union(vec![Type::Int, Type::Float]),
        _ if is_integer(left) && is_integer(right) => Type::Int,
        // 配列どうしの足し算かもしれない。
        Arithmetic::Add if !is_number(left) && !is_number(right) => Type::Missing,
        _ => Type::Union(vec![Type::Int, Type::Float]),
    }
}

/// 配列ではないと分かっているか。
fn is_number(r#type: &Type) -> bool {
    r#type.is_number_or_bool()
        || matches!(r#type, Type::Null | Type::String | Type::StringLiteral(_))
}
