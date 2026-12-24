//! 宣言の一覧。1 つのファイルのアウトライン（[`outline`]）と、索引からの検索（[`search`]）。

pub mod outline;
pub mod search;

use crate::index::ClassKind;

/// 宣言の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Namespace,
    Class,
    Interface,
    Trait,
    Enum,
    Function,
    Constructor,
    Method,
    Property,
    /// クラスの中と外の定数。
    Constant,
    /// 列挙型の `case`。
    Case,
}

impl Kind {
    fn of_class(kind: ClassKind) -> Self {
        match kind {
            ClassKind::Class => Self::Class,
            ClassKind::Interface => Self::Interface,
            ClassKind::Trait => Self::Trait,
            ClassKind::Enum => Self::Enum,
        }
    }

    fn of_method(name: &str) -> Self {
        if name.eq_ignore_ascii_case("__construct") {
            Self::Constructor
        } else {
            Self::Method
        }
    }
}
