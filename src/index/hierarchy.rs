//! クラスの親子の関係。

use std::collections::HashSet;
use std::path::Path;

use foldhash::HashMap;

use super::{Class, FileSummary, Index, Location, add, drop_file};

/// 小文字にした完全な名前から、それを直接に継承・実装・使用するクラスの宣言。
#[derive(Clone, Debug, Default)]
pub(super) struct Children(HashMap<Box<str>, Vec<Location>>);

impl Children {
    pub(super) fn add(&mut self, file: usize, summary: &FileSummary) {
        for (position, class) in summary.classes.iter().enumerate() {
            for parent in class.direct_ancestors() {
                add(
                    &mut self.0,
                    parent.to_ascii_lowercase(),
                    Location { file, position },
                );
            }
        }
    }

    pub(super) fn forget(&mut self, file: usize, summary: &FileSummary) {
        for parent in summary.classes.iter().flat_map(Class::direct_ancestors) {
            drop_file(&mut self.0, &parent.to_ascii_lowercase(), file);
        }
    }
}

impl Class {
    /// 直接の、トレイト・親・インターフェースの名前。
    pub fn direct_ancestors(&self) -> impl Iterator<Item = &str> {
        let names = self.traits.iter().chain(&self.parents);
        names.chain(&self.interfaces).map(|name| &**name)
    }
}

/// クラスの祖先。
#[derive(Debug, Default)]
pub struct Ancestors<'a> {
    /// 標準の宣言では、ファイルは `None`。
    pub classes: Vec<(Option<&'a Path>, &'a Class)>,
    /// 索引にないもの。その先は分からない。
    pub unknown: Vec<&'a str>,
}

impl Index {
    /// `name` を、直接か間接に継承・実装・使用するクラスすべて。標準の宣言は含まない。
    #[must_use]
    pub fn descendants(&self, name: &str) -> Vec<(&Path, &Class)> {
        let mut found: Vec<(&Path, &Class)> = Vec::new();
        let mut seen = HashSet::new();
        let start = name;
        let mut followed = HashSet::from([name.to_ascii_lowercase()]);
        let mut pending = vec![name];
        while let Some(name) = pending.pop() {
            for (path, summary, at) in self.locate(&self.children.0, &name.to_ascii_lowercase()) {
                let class = &summary.classes[at];
                // 同じ名前の宣言が複数あれば、どれも含める。
                if !class.name.eq_ignore_ascii_case(start) && seen.insert((path, at)) {
                    found.push((path, class));
                }
                if followed.insert(class.name.to_ascii_lowercase()) {
                    pending.push(&class.name);
                }
            }
        }
        found
    }

    /// [`Self::descendants`] に、標準の宣言（ファイルは `None`）と、それを通して継承するものを加えたもの。
    #[must_use]
    pub fn all_descendants(&self, name: &str) -> Vec<(Option<&Path>, &Class)> {
        let known = |name: &str| {
            let found = self.descendants(name).into_iter();
            found.map(|(path, class)| (Some(path), class))
        };
        let mut found: Vec<_> = known(name).collect();
        // 標準の宣言が継承するのは、標準の宣言だけ。
        if !self.php.classes.contains_key(&*name.to_ascii_lowercase()) {
            return found;
        }
        let mut seen: HashSet<*const Class> = found.iter().map(|(_, c)| &raw const **c).collect();
        for class in &self.php.summary.classes {
            // 同じ名前の宣言がプロジェクトにあれば、そちらが使われる。
            let is_used = self
                .class(&class.name)
                .is_some_and(|c| std::ptr::eq(c, class));
            let mut ancestors = self.ancestors(class).classes.into_iter();
            if is_used && ancestors.any(|(_, c)| c.name.eq_ignore_ascii_case(name)) {
                let below = std::iter::once((None, class)).chain(known(&class.name));
                found.extend(below.filter(|(_, class)| seen.insert(&raw const **class)));
            }
        }
        found
    }

    /// `class` が、直接か間接に継承・実装・使用するクラスすべて。
    #[must_use]
    pub fn ancestors<'a>(&'a self, class: &'a Class) -> Ancestors<'a> {
        let mut ancestors = Ancestors::default();
        let mut seen = HashSet::from([class.name.to_ascii_lowercase()]);
        let mut pending: Vec<&str> = class.direct_ancestors().collect();
        while let Some(name) = pending.pop() {
            if !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            let known = ancestors.classes.len();
            ancestors.classes.extend(self.classes(name));
            let declared = &ancestors.classes[known..];
            pending.extend(declared.iter().flat_map(|(_, c)| c.direct_ancestors()));
            if declared.is_empty() {
                ancestors.unknown.push(name);
            }
        }
        ancestors
    }
}
