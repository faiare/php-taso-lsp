//! 型宣言と docblock の型の選び方。
//!
//! Phpactor は、宣言そのものの docblock をいつも優先する。ここでは、型宣言は PHP が実行時に守らせるので、
//! それに反する部分（古い docblock など）を除いてから使う。

use crate::types::Type;

/// `declared` に反する部分を除いた `documented`。何も残らなければ `None`。
///
/// 型引数による型（[`Type::Template`]）は、置き換えるまで分からない。広い `declared`（`object` など）を
/// 答えずに [`Type::Missing`] とする。
///
/// `is_subclass(a, b)` は、クラス `a` が `b` を継承していることがあるか。
pub(super) fn narrow(
    declared: &Type,
    documented: &Type,
    is_subclass: &impl Fn(&str, &str) -> bool,
) -> Option<Type> {
    match documented {
        Type::Missing => return None,
        Type::Template(_) => return Some(Type::Missing),
        _ => {}
    }
    let accepts = |documented: &Type| accepts(declared, documented, is_subclass);
    match documented {
        Type::Union(types) => {
            let kept: Vec<_> = types.iter().filter(|t| accepts(t)).cloned().collect();
            (!kept.is_empty()).then(|| Type::union(kept).reduce())
        }
        Type::Nullable(inner) => match (accepts(inner), accepts(&Type::Null)) {
            (true, true) => Some(documented.clone()),
            (true, false) => Some((**inner).clone()),
            _ => None,
        },
        _ => accepts(documented).then(|| documented.clone()),
    }
    // `null` だけが残るのは、型の名前が古いとき。
    .filter(|narrowed| *narrowed != Type::Null || *documented == Type::Null)
}

/// docblock が `declared` を詳しくできるか。単純な型では、調べるまでもない。
pub(super) fn can_be_narrowed(declared: &Type) -> bool {
    match declared {
        Type::Nullable(inner) => can_be_narrowed(inner),
        Type::Union(types) => types.iter().any(can_be_narrowed),
        other => matches!(
            other,
            Type::Missing
                | Type::Mixed
                | Type::Object
                | Type::Iterable
                | Type::Callable
                | Type::Array { .. }
                | Type::Class { .. }
        ),
    }
}

fn accepts(declared: &Type, documented: &Type, is_subclass: &impl Fn(&str, &str) -> bool) -> bool {
    let accepts = |declared: &Type, documented: &Type| accepts(declared, documented, is_subclass);
    if declared == documented {
        return true;
    }
    match (declared, documented) {
        (Type::Missing | Type::Mixed, _) => true,
        (Type::Union(types), _) => types.iter().any(|t| accepts(t, documented)),
        (Type::Nullable(inner), _) => *documented == Type::Null || accepts(inner, documented),
        (Type::Intersection(types), _) => types.iter().all(|t| accepts(t, documented)),
        (_, Type::Intersection(types)) => types.iter().any(|t| accepts(declared, t)),
        (Type::Bool, Type::BoolLiteral(_))
        | (Type::Int, Type::IntLiteral { .. })
        | (Type::Float, Type::FloatLiteral(_))
        | (Type::String, Type::StringLiteral(_) | Type::ClassString(_))
        | (Type::Array { .. }, Type::Array { .. } | Type::ArrayLiteral(_))
        | (
            Type::Iterable,
            Type::Array { .. } | Type::ArrayLiteral(_) | Type::Class { .. },
        )
        | (
            Type::Callable,
            Type::Array { .. } | Type::ArrayLiteral(_) | Type::Class { .. } | Type::String,
        )
        | (Type::Object, Type::Class { .. } | Type::SelfClass | Type::Static)
        | (Type::SelfClass, Type::Class { .. } | Type::Static)
        // 継承していることは、宣言だけでは確かめられない。
        | (Type::Class { .. }, Type::SelfClass | Type::Static) => true,
        (Type::Class { name: declared, .. }, Type::Class { name, .. }) => {
            declared.eq_ignore_ascii_case(name) || is_subclass(name, declared)
        }
        _ => false,
    }
}
