//! 探す記号と、クラスからその記号に行き着くか。

use std::collections::HashSet;

use crate::index::{Class, Index};
use crate::infer::Symbol;
use crate::parse::TextRange;
use crate::types::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemberKind {
    Method,
    Property,
    Constant,
}

impl MemberKind {
    pub(crate) fn same_name(self, left: &str, right: &str) -> bool {
        match self {
            Self::Method => left.eq_ignore_ascii_case(right),
            Self::Property | Self::Constant => left == right,
        }
    }

    /// `class` に書かれた宣言の、名前だけの範囲と、`private` か。
    pub(crate) fn declared(self, class: &Class, name: &str) -> Option<(TextRange, bool)> {
        match self {
            Self::Method => {
                let mut methods = class.methods.iter();
                let method = methods.find(|m| self.same_name(&m.name, name))?;
                Some((method.range, method.private))
            }
            Self::Property => {
                let property = class.properties.iter().find(|p| *p.name == *name)?;
                Some((property.range.last(name.len()), property.private))
            }
            Self::Constant => {
                let constant = class.constants.iter().find(|c| *c.name == *name)?;
                Some((constant.range, constant.private))
            }
        }
    }

    /// `class` から使えるメンバーを宣言しているクラス。
    pub(crate) fn owner<'a>(self, index: &'a Index, class: &str, name: &str) -> Option<&'a Class> {
        match self {
            Self::Method => index.method(class, name).map(|found| found.owner),
            Self::Property => index.property(class, name).map(|found| found.owner),
            Self::Constant => index.constant(class, name).map(|found| found.owner),
        }
    }
}

/// クラスのメンバー。上書きの関係にある複数の宣言を、まとめて探すことがある。
#[derive(Clone, Debug)]
pub(crate) struct Member {
    pub kind: MemberKind,
    /// ソースに書かれる名前。
    pub name: String,
    /// 宣言の名前。トレイトのメソッドの別名を探すときだけ、`name` と違う。
    declared: String,
    /// 宣言しているクラスの、小文字にした名前。
    owners: HashSet<String>,
    /// `owners` と、その子孫と、それらの祖先の、小文字にした名前。同じ値が、両方の型を持ちうるもの。
    relatives: HashSet<String>,
}

#[derive(Debug)]
pub(crate) enum Target {
    /// 完全な名前。
    Class(String),
    /// 完全な名前。
    Function(String),
    Member(Member),
    /// 名前付き引数。`function` は、引数のある関数かメソッド。
    Argument {
        function: Box<Target>,
        name: String,
    },
}

/// 名前が、探す記号を指すか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    Certain,
    /// 持ち主が分からず、その記号かもしれない。
    Maybe,
    Not,
}

impl Reach {
    /// 持ち主が、いくつかのうちのどれか。
    pub(crate) fn any(each: impl Iterator<Item = Self>) -> Self {
        let mut all: Vec<Self> = each.collect();
        all.dedup();
        match all[..] {
            [only] => only,
            [] => Self::Not,
            _ => Self::Maybe,
        }
    }
}

impl Target {
    /// 変数でない記号。
    pub(crate) fn of(symbol: &Symbol, index: &Index) -> Option<Self> {
        let member = |kind, class: &str, name: &str| {
            Self::Member(Member::new(kind, name, [class].into_iter(), index))
        };
        Some(match symbol {
            Symbol::Class(name) => Self::Class(name.to_string()),
            Symbol::Function(name) => Self::Function(name.to_string()),
            Symbol::Method { class, name } => member(MemberKind::Method, class, name),
            Symbol::Property { class, name } => member(MemberKind::Property, class, name),
            Symbol::Constant { class, name } => member(MemberKind::Constant, class, name),
            Symbol::Variable(_) => return None,
        })
    }

    pub(crate) fn method(class: &str, name: &str, index: &Index) -> Self {
        let owners = [class].into_iter();
        Self::Member(Member::new(MemberKind::Method, name, owners, index))
    }

    /// ソースに書かれる、最後の部分の名前。
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Class(name) | Self::Function(name) => short(name),
            Self::Member(member) => &member.name,
            Self::Argument { name, .. } => name,
        }
    }

    pub(crate) fn is(&self, symbol: &Symbol) -> bool {
        match (self, symbol) {
            (Self::Class(name), Symbol::Class(other))
            | (Self::Function(name), Symbol::Function(other)) => name.eq_ignore_ascii_case(other),
            (Self::Member(member), symbol) => member.is(symbol),
            _ => false,
        }
    }
}

impl Member {
    pub(crate) fn new<'a>(
        kind: MemberKind,
        name: &str,
        owners: impl Iterator<Item = &'a str>,
        index: &Index,
    ) -> Self {
        let owners: HashSet<String> = owners.map(str::to_ascii_lowercase).collect();
        let mut relatives = owners.clone();
        for owner in &owners {
            let own = index.classes(owner).map(|(_, class)| class);
            let descendants = index.descendants(owner).into_iter().map(|(_, c)| c);
            for class in own.chain(descendants) {
                relatives.insert(class.name.to_ascii_lowercase());
                let ancestors = index.ancestors(class).classes;
                relatives.extend(ancestors.iter().map(|(_, c)| c.name.to_ascii_lowercase()));
            }
        }
        Self {
            kind,
            name: name.to_owned(),
            declared: name.to_owned(),
            owners,
            relatives,
        }
    }

    pub(crate) fn is(&self, symbol: &Symbol) -> bool {
        let (kind, class, name) = match symbol {
            Symbol::Method { class, name } => (MemberKind::Method, class, name),
            Symbol::Property { class, name } => (MemberKind::Property, class, name),
            Symbol::Constant { class, name } => (MemberKind::Constant, class, name),
            _ => return false,
        };
        self.kind == kind && kind.same_name(&self.declared, name) && self.owned_by(class)
    }

    /// `as` で付けた別名で書いたもの。
    pub(crate) fn renamed(&self, name: String) -> Self {
        Self {
            name,
            ..self.clone()
        }
    }

    fn owned_by(&self, class: &str) -> bool {
        self.owners.contains(&class.to_ascii_lowercase())
    }

    /// `class` から `kind` のメンバーとして使った、同じ名前の指すもの。
    pub(crate) fn reach(&self, index: &Index, class: &str, kind: MemberKind) -> Reach {
        if let Some(owner) = kind.owner(index, class, &self.name) {
            return if self.kind == kind && self.owned_by(&owner.name) {
                Reach::Certain
            } else {
                Reach::Not
            };
        }
        let Some(declared) = index.class(class) else {
            return Reach::Maybe;
        };
        // 親が子のメンバーを使う、途中の親が分からない、`__call` で別のクラスに渡す、のどれか。
        let forwards = || {
            kind == MemberKind::Method
                && ["__call", "__callStatic"]
                    .iter()
                    .any(|magic| index.method(class, magic).is_some())
        };
        if self.relatives.contains(&declared.name.to_ascii_lowercase())
            || forwards()
            || !index.ancestors(declared).unknown.is_empty()
        {
            Reach::Maybe
        } else {
            Reach::Not
        }
    }
}

/// 名前空間を除いた、最後の部分。
pub(crate) fn short(name: &str) -> &str {
    name.rsplit('\\').next().unwrap_or(name)
}

/// 値の型から、メンバーを探すクラス。1 つでも分からなければ `None`。
pub(crate) fn receivers(r#type: &Type) -> Option<Vec<&str>> {
    match r#type {
        Type::Class { name, .. } | Type::ClassString(Some(name)) => Some(vec![name]),
        Type::StringLiteral(name) => Some(vec![name.trim_start_matches('\\')]),
        Type::Nullable(inner) => receivers(inner),
        Type::Union(types) => {
            let classes = types.iter().filter(|t| **t != Type::Null).map(receivers);
            Some(classes.collect::<Option<Vec<_>>>()?.concat())
        }
        _ => None,
    }
}
