//! 型宣言と docblock の型の選び方。
//!
//! Phpactor は、宣言そのものの docblock をいつも優先する。ここでは、型宣言は PHP が実行時に守らせるので、
//! 型宣言の要素を docblock で詳しくするだけにする。古い docblock が `false` や `null` を書き落としたり、
//! 今とは違う型を書いたりしていても、型宣言より悪い答えにならない。

use crate::types::Type;

/// `declared` の要素を、当てはまる `documented` の要素で詳しくした型。詳しくできなければ `None`。
///
/// `fits(documented, declared)` は、名前の違うクラスの `documented` が `declared` を詳しくするか。
pub(super) fn narrow(
    declared: &Type,
    documented: &Type,
    fits: &impl Fn(&str, &str) -> bool,
) -> Option<Type> {
    match (declared, documented) {
        (_, Type::Missing) => return None,
        (Type::Missing | Type::Mixed, _) => return Some(documented.clone()),
        _ => {}
    }
    let documented = members(documented);
    let declared = members(declared);
    // 宣言にも同じ名前のクラスがあれば、その要素のこと。ほかの要素は詳しくしない。
    let is_declared = |name: &str| {
        let mut names = declared.iter().filter_map(|t| t.class_name());
        names.any(|declared| declared.eq_ignore_ascii_case(name))
    };
    let fits = |name: &str, declared: &str| !is_declared(name) && fits(name, declared);
    let mut found = false;
    let mut narrowed = Vec::new();
    for declared in &declared {
        let before = narrowed.len();
        let accepted = documented.iter().filter(|t| accepts(declared, t, &fits));
        narrowed.extend(accepted.map(|t| (*t).clone()));
        if narrowed.len() == before {
            narrowed.push((*declared).clone());
        } else {
            found = true;
        }
    }
    found.then(|| Type::union(narrowed).reduce())
}

/// 使う場所で決まった後の `documented` と、型宣言の型から選ぶ。
///
/// 決まらなかったときは、広い `declared`（`object` など）を代わりに答えない。
pub(super) fn settle(
    declared: &Type,
    documented: &Type,
    fits: &impl Fn(&str, &str) -> bool,
) -> Type {
    if *documented == Type::Missing && is_vague(declared) {
        return Type::Missing;
    }
    narrow(declared, documented, fits).unwrap_or_else(|| declared.clone())
}

/// `documented` が、`declared` のすべての要素について、当てはまるものだけを書いているか。
pub(super) fn covers(
    declared: &Type,
    documented: &Type,
    fits: &impl Fn(&str, &str) -> bool,
) -> bool {
    let (declared, documented) = (members(declared), members(documented));
    let is_written = |t: &&Type| documented.iter().any(|d| accepts(t, d, fits));
    let is_allowed = |d: &&Type| declared.iter().any(|t| accepts(t, d, fits));
    declared.iter().all(is_written) && documented.iter().all(is_allowed)
}

/// 合併の要素。合併でなければ、それ自身だけ。
fn members(r#type: &Type) -> Vec<&Type> {
    match r#type {
        Type::Union(types) => types.iter().flat_map(members).collect(),
        Type::Nullable(inner) => {
            let mut types = members(inner);
            types.push(&Type::Null);
            types
        }
        other => vec![other],
    }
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

/// 何のオブジェクトか分からない型を含むか。
pub(super) fn is_vague(declared: &Type) -> bool {
    let mut members = members(declared).into_iter();
    members.any(|t| matches!(t, Type::Mixed | Type::Object | Type::Missing))
}

/// 合併でない `documented` が、合併でない `declared` の値だけを表すか。
fn accepts(declared: &Type, documented: &Type, fits: &impl Fn(&str, &str) -> bool) -> bool {
    if declared == documented {
        return true;
    }
    match (declared, documented) {
        (Type::Intersection(types), _) => types.iter().all(|t| accepts(t, documented, fits)),
        (_, Type::Intersection(types)) => types.iter().any(|t| accepts(declared, t, fits)),
        (Type::Bool, Type::BoolLiteral(_))
        | (Type::Int, Type::IntLiteral { .. })
        | (Type::Float, Type::FloatLiteral(_))
        | (
            Type::String,
            Type::StringLiteral(_) | Type::ClassString(_) | Type::TemplateClassString(_),
        )
        | (Type::Array { .. }, Type::Array { .. } | Type::ArrayLiteral(_))
        | (
            Type::Iterable,
            Type::Array { .. }
            | Type::ArrayLiteral(_)
            | Type::TypedIterable { .. }
            | Type::Class { .. },
        )
        | (Type::Object, Type::Class { .. } | Type::Closure { .. } | Type::SelfClass | Type::Static)
        | (Type::SelfClass, Type::Class { .. } | Type::Static)
        // 継承していることは、宣言だけでは確かめられない。
        | (Type::Class { .. }, Type::SelfClass | Type::Static) => true,
        (Type::Class { name: declared, .. }, Type::Class { name, .. }) => {
            declared.eq_ignore_ascii_case(name) || fits(name, declared)
        }
        (Type::Callable, Type::Class { name, .. }) => **name == *"Closure",
        (Type::Callable, Type::Closure { .. } | Type::TypedCallable { .. }) => true,
        (Type::Class { name, .. }, Type::Closure { .. }) => **name == *"Closure",
        _ => false,
    }
}
