//! 探す記号と、クラスからその記号に行き着くか。

use std::collections::{BTreeSet, HashSet};

use crate::index::{Class, Constant, Index, constant_key};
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

    pub(crate) fn symbol(self, class: &str, name: &str) -> Symbol {
        let (class, name) = (class.into(), name.into());
        match self {
            Self::Method => Symbol::Method { class, name },
            Self::Property => Symbol::Property { class, name },
            Self::Constant => Symbol::Constant { class, name },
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

    /// `class` から使えるメンバーを宣言しているクラスと、宣言の名前。`@method` などしかなければ `None`。
    ///
    /// トレイトのメソッドを `as` の別名で使うときだけ、宣言の名前は `name` と違う。
    pub(crate) fn owner<'a>(
        self,
        index: &'a Index,
        class: &str,
        name: &str,
    ) -> Option<(&'a Class, &'a str)> {
        match self {
            Self::Method => index
                .method(class, name)
                .filter(|found| found.is_declared)
                .map(|found| (found.owner, &*found.member.name)),
            Self::Property => index
                .property(class, name)
                .filter(|found| found.is_declared)
                .map(|found| (found.owner, &*found.member.name)),
            Self::Constant => index
                .constant(class, name)
                .map(|found| (found.owner, &*found.member.name)),
        }
    }

    /// `class` のメンバーが `@method` か `@property` だけにあり、実際の宣言が分からないか。
    fn is_only_documented(self, index: &Index, class: &str, name: &str) -> bool {
        match self {
            Self::Method => index.method(class, name).is_some_and(|m| !m.is_declared),
            Self::Property => index.property(class, name).is_some_and(|p| !p.is_declared),
            Self::Constant => false,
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
    /// クラスの外の定数の、完全な名前。
    GlobalConstant(String),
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
    /// 書き方からは断定できないもの。
    pub(crate) fn at_most_maybe(self) -> Self {
        match self {
            Self::Not => Self::Not,
            Self::Certain | Self::Maybe => Self::Maybe,
        }
    }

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
            Symbol::GlobalConstant(name) => Self::GlobalConstant(name.to_string()),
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

    /// `function` に渡す、名前付き引数 `name`。
    pub(crate) fn argument(function: Self, name: &str) -> Self {
        Self::Argument {
            function: Box::new(function),
            name: name.to_owned(),
        }
    }

    /// ソースに書かれる、最後の部分の名前。
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Class(name) | Self::Function(name) | Self::GlobalConstant(name) => short(name),
            Self::Member(member) => &member.name,
            Self::Argument { name, .. } => name,
        }
    }

    /// 名前空間を除いた名前どうしが、同じものを指すか。
    pub(crate) fn same_name(&self, left: &str, right: &str) -> bool {
        match self {
            Self::Class(_) | Self::Function(_) => left.eq_ignore_ascii_case(right),
            Self::Member(member) => member.kind.same_name(left, right),
            Self::GlobalConstant(_) | Self::Argument { .. } => left == right,
        }
    }

    /// 完全な名前 `full` の、クラス・関数・定数か。
    pub(crate) fn is_named(&self, full: &str) -> bool {
        match self {
            Self::Class(name) | Self::Function(name) => name.eq_ignore_ascii_case(full),
            Self::GlobalConstant(name) => constant_key(name) == constant_key(full),
            Self::Member(_) | Self::Argument { .. } => false,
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

    /// トレイトのメソッドに `as` で付けた別名。小文字にする。
    pub(crate) fn aliases(&self, index: &Index) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        if self.kind != MemberKind::Method {
            return found;
        }
        let files = index.files_with(&self.declared);
        for class in files
            .filter_map(|path| index.file(path))
            .flat_map(|f| &f.classes)
        {
            for alias in &class.aliases {
                let traits = match &alias.r#trait {
                    Some(name) => std::slice::from_ref(name),
                    None => &class.traits,
                };
                let reaches = |name: &str| self.reach(index, name, self.kind) != Reach::Not;
                if self.kind.same_name(&self.declared, &alias.method)
                    && traits.iter().any(|name| reaches(name))
                {
                    found.insert(alias.alias.to_ascii_lowercase());
                }
            }
        }
        found
    }

    /// 探す宣言。
    pub(crate) fn symbols(&self) -> impl Iterator<Item = Symbol> {
        let owners = self.owners.iter();
        owners.map(|owner| self.kind.symbol(owner, &self.declared))
    }

    /// 文字列に書かれた、名前空間を省いたかもしれないクラス `written` から使った、同じ名前の指すもの。
    pub(crate) fn reach_written(&self, index: &Index, written: &str) -> Reach {
        if index.class(written).is_some() {
            return self.reach(index, written, self.kind);
        }
        let suffix = format!("\\{}", written.to_ascii_lowercase());
        let mut relatives = self.relatives.iter();
        if relatives.any(|class| class.ends_with(&suffix)) {
            Reach::Maybe
        } else {
            Reach::Not
        }
    }

    pub(crate) fn is(&self, symbol: &Symbol) -> bool {
        let (kind, class, name) = match symbol {
            Symbol::Method { class, name } => (MemberKind::Method, class, name),
            Symbol::Property { class, name } => (MemberKind::Property, class, name),
            Symbol::Constant { class, name } => (MemberKind::Constant, class, name),
            _ => return false,
        };
        self.kind == kind && self.is_declared_as(name) && self.owned_by(class)
    }

    /// 宣言の名前が `name` か。
    pub(crate) fn is_declared_as(&self, name: &str) -> bool {
        self.kind.same_name(&self.declared, name)
    }

    /// 宣言の名前で書いたもの。
    pub(crate) fn original(&self) -> Self {
        self.renamed(self.declared.clone())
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
        if let Some((owner, declared)) = kind.owner(index, class, &self.name) {
            let same = kind.same_name(&self.declared, declared);
            return if self.kind == kind && same && self.owned_by(&owner.name) {
                Reach::Certain
            } else if !kind.same_name(&self.name, declared)
                && self.relatives.contains(&class.to_ascii_lowercase())
            {
                // トレイトの別のメソッドに `as` でこの名前を付けて、上書きしている。
                Reach::Maybe
            } else {
                Reach::Not
            };
        }
        let Some(declared) = index.class(class) else {
            return Reach::Maybe;
        };
        // 親が子のメンバーを使う、途中の親が分からない、`__call` で別のクラスに渡す、
        // docblock だけで知らせている、のどれか。
        let forwards = || {
            kind == MemberKind::Method
                && ["__call", "__callStatic"]
                    .iter()
                    .any(|magic| index.method(class, magic).is_some())
        };
        if self.relatives.contains(&declared.name.to_ascii_lowercase())
            || forwards()
            || kind.is_only_documented(index, class, &self.name)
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

/// クラスの外の定数の、名前だけの範囲。`define` では、索引にあるのは引用符を含む文字列の範囲。
pub(crate) fn constant_name(constant: &Constant) -> TextRange {
    name_of_constant(&constant.name, constant.range)
}

/// [`constant_name`] と同じ。`range` は、索引に入れる範囲。
pub(crate) fn name_of_constant(name: &str, range: TextRange) -> TextRange {
    let length = short(name).len();
    if (range.end - range.start) as usize == length {
        return range;
    }
    let inside = TextRange {
        end: range.end.saturating_sub(1),
        ..range
    };
    inside.last(length)
}

/// 値の型から、メンバーを探すクラス。1 つでも分からなければ `None`。
pub(crate) fn receivers(r#type: &Type) -> Option<Vec<&str>> {
    match r#type {
        Type::Class { name, .. }
        | Type::EnumCase { class: name, .. }
        | Type::ClassString(Some(name)) => Some(vec![name]),
        Type::StringLiteral(name) => Some(vec![name.trim_start_matches('\\')]),
        Type::Nullable(inner) => receivers(inner),
        Type::Union(types) => {
            // メンバーを持てない値は、使えたときには含まれない。
            let objects = types.iter().filter(|t| {
                let scalar = matches!(t, Type::Null | Type::Void);
                !scalar && !t.is_array() && !t.is_number_or_bool()
            });
            let classes = objects.map(receivers);
            Some(classes.collect::<Option<Vec<_>>>()?.concat())
        }
        Type::Intersection(types) => {
            let classes = types.iter().map(receivers);
            Some(classes.collect::<Option<Vec<_>>>()?.concat())
        }
        _ => None,
    }
}
