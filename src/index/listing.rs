//! クラスのメンバーの一覧。
//!
//! 名前で探す [`super::members`] と同じ順にたどり、同じ名前では近い宣言だけを残す。

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use super::{Class, Constant, FileSummary, Function, Index, Property, Visibility};
use crate::types::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemberKind {
    Method,
    Property,
    Constant,
    /// 列挙型の `case`。
    Case,
}

#[derive(Debug)]
pub struct Listed<'a> {
    pub kind: MemberKind,
    /// `$` は付けない。
    pub name: &'a Arc<str>,
    /// 宣言しているクラス（トレイトのメンバーでは、トレイトを使うクラス）。
    pub user: &'a Arc<str>,
    pub visibility: Visibility,
    pub is_static: bool,
}

fn visibility(private: bool, protected: bool) -> Visibility {
    if private {
        Visibility::Private
    } else if protected {
        Visibility::Protected
    } else {
        Visibility::Public
    }
}

impl<'a> Listed<'a> {
    fn method(method: &'a Function, user: &'a Arc<str>) -> Self {
        Self {
            kind: MemberKind::Method,
            name: &method.name,
            user,
            visibility: visibility(method.private, method.protected),
            is_static: method.r#static,
        }
    }

    fn property(property: &'a Property, user: &'a Arc<str>) -> Self {
        Self {
            kind: MemberKind::Property,
            name: &property.name,
            user,
            visibility: visibility(property.private, property.protected),
            is_static: property.r#static,
        }
    }

    fn constant(constant: &'a Constant, user: &'a Arc<str>) -> Self {
        Self {
            kind: match constant.r#type {
                Type::EnumCase { .. } if constant.value.is_none() => MemberKind::Case,
                _ => MemberKind::Constant,
            },
            name: &constant.name,
            user,
            visibility: visibility(constant.private, constant.protected),
            is_static: true,
        }
    }
}

/// 一覧に入れた名前。
#[derive(Default)]
struct Seen {
    /// 小文字にしたもの。
    methods: HashSet<String>,
    properties: HashSet<Arc<str>>,
    constants: HashSet<Arc<str>>,
}

impl Seen {
    fn insert(&mut self, member: &Listed) -> bool {
        match member.kind {
            MemberKind::Method => self.methods.insert(member.name.to_ascii_lowercase()),
            MemberKind::Property => self.properties.insert(member.name.clone()),
            MemberKind::Constant | MemberKind::Case => self.constants.insert(member.name.clone()),
        }
    }
}

impl Index {
    /// すべてのクラスの宣言。標準の宣言を最後に返す。同じ名前のものは、そのまま含める。
    pub fn all_classes(&self) -> impl Iterator<Item = &Class> {
        self.summaries().flat_map(|summary| &summary.classes)
    }

    /// クラスの外の、すべての関数。[`Self::all_classes`] と同じ順。
    pub fn all_functions(&self) -> impl Iterator<Item = &Function> {
        self.summaries().flat_map(|summary| &summary.functions)
    }

    /// クラスの外の、すべての定数。[`Self::all_classes`] と同じ順。
    pub fn all_constants(&self) -> impl Iterator<Item = &Constant> {
        self.summaries().flat_map(|summary| &summary.constants)
    }

    /// 索引にあるファイルと、その要約。標準の宣言は含まない。
    pub fn files(&self) -> impl Iterator<Item = (&Path, &FileSummary)> {
        let files = self.files.iter().flatten();
        files.map(|(path, summary)| (&**path, &**summary))
    }

    fn summaries(&self) -> impl Iterator<Item = &FileSummary> {
        let files = self.files().map(|(_, summary)| summary);
        files.chain([&self.php.summary])
    }

    /// `class` のメンバーすべて。近い宣言から順に並べ、見える範囲では除かない。
    #[must_use]
    pub fn members(&self, class: &str) -> Vec<Listed<'_>> {
        let mut found = Vec::new();
        if let Some(class) = self.class(class) {
            self.list(class, &mut Seen::default(), &mut Vec::new(), &mut found);
        }
        found
    }

    fn list<'a>(
        &'a self,
        class: &'a Class,
        seen: &mut Seen,
        // 互いに `@mixin` するクラスで止まらないように、調べたクラスを覚える。
        searched: &mut Vec<&'a str>,
        found: &mut Vec<Listed<'a>>,
    ) {
        searched.push(&class.name);
        let mut add = |member: Listed<'a>| {
            if seen.insert(&member) {
                found.push(member);
            }
        };
        // `insteadof` で使わないとした、トレイトとメソッド。
        let mut excluded: Vec<&(Arc<str>, Arc<str>)> = Vec::new();
        for (owner, user) in self.lineage(class) {
            excluded.extend(&owner.excluded);
            for method in &owner.methods {
                let is_excluded = excluded.iter().any(|(r#trait, name)| {
                    r#trait.eq_ignore_ascii_case(&owner.name)
                        && name.eq_ignore_ascii_case(&method.name)
                });
                if !is_excluded {
                    add(Listed::method(method, user));
                }
            }
            for alias in &owner.aliases {
                if let Some(method) = self.method(&owner.name, &alias.alias) {
                    let method = Listed::method(method.member, user);
                    add(Listed {
                        name: &alias.alias,
                        visibility: alias.visibility.unwrap_or(method.visibility),
                        ..method
                    });
                }
            }
            let properties = owner.properties.iter();
            properties.for_each(|property| add(Listed::property(property, user)));
            let constants = owner.constants.iter();
            constants.for_each(|constant| add(Listed::constant(constant, user)));
        }
        let mut mixins = Vec::new();
        for (owner, user) in self.lineage(class) {
            if let Some(docs) = &owner.documented {
                let methods = docs.methods.iter();
                methods.for_each(|method| add(Listed::method(method, user)));
                let properties = docs.properties.iter();
                properties.for_each(|property| add(Listed::property(property, user)));
                mixins.extend(docs.mixins.iter().filter_map(Type::class_name));
            }
        }
        for mixin in mixins.into_iter().filter_map(|name| self.class(name)) {
            if !searched.contains(&&*mixin.name) {
                self.list(mixin, seen, searched, found);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mago_allocator::LocalArena;

    use super::*;
    use crate::index::summarize;
    use crate::parse::parse;

    #[test]
    fn members_are_listed_from_the_nearest_declaration() {
        let mut index = Index::default();
        let source = "<?php
            trait A { public function hi() {} protected function own() {} }
            trait B { private static function hi() {} public $b; }
            class P { protected const X = 1; private $p; public function own() {} }
            /** @method static void far() @method void own() @mixin M */
            class C extends P {
                use A, B { B::hi insteadof A; A::own as private first; }
            }
            /** @mixin C @property int $q */
            class M { public function mixed() {} }
            enum E { case One; const Two = self::One; }";
        index.set(
            "a.php".into(),
            summarize(parse(&LocalArena::new(), source.as_bytes())),
        );
        let list = |class: &str| {
            let members = index.members(class);
            let members = members.iter().map(|m| {
                let place = if m.is_static { "static " } else { "" };
                format!("{:?} {place}{}::{}", m.visibility, m.user, m.name)
            });
            members.collect::<Vec<_>>()
        };
        assert_eq!(
            list("C"),
            [
                "Private C::first",
                "Protected C::own",
                "Private static C::hi",
                "Public C::b",
                "Private P::p",
                "Protected static P::X",
                "Public static C::far",
                "Public M::mixed",
                "Public M::q",
            ]
        );
        let kinds: Vec<_> = index.members("E").iter().map(|m| m.kind).collect();
        assert_eq!(kinds, [MemberKind::Case, MemberKind::Constant]);
        assert!(index.members("Gone").is_empty());
    }
}
