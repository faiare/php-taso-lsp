//! 名前を揃えて変えないと、上書きや実装の関係が壊れる宣言。

use std::collections::HashSet;
use std::path::Path;

use crate::index::{Class, ClassKind, Index};
use crate::parse::TextRange;
use crate::references::MemberKind;

#[derive(Debug)]
pub(super) struct Declaration<'a> {
    /// PHP の標準の宣言では `None`。
    pub path: Option<&'a Path>,
    pub class: &'a Class,
    pub range: TextRange,
}

#[derive(Debug, Default)]
pub(super) struct Family<'a> {
    pub declarations: Vec<Declaration<'a>>,
    /// 子から見えない宣言だけか。
    pub hidden: bool,
    /// 索引にない祖先。ここに同じ名前の宣言があるかは、分からない。
    pub unknown: Vec<String>,
}

/// `class` の宣言する `name` と、親・子・インターフェース・トレイトでの同じメンバーの宣言。
pub(super) fn of<'a>(index: &'a Index, kind: MemberKind, class: &str, name: &str) -> Family<'a> {
    let mut family = Family::default();
    let mut unknown = HashSet::new();
    let mut seen = HashSet::from([class.to_ascii_lowercase()]);
    let mut pending = vec![class.to_owned()];
    while let Some(owner) = pending.pop() {
        let mut hidden = true;
        for (path, class) in index.classes(&owner) {
            if let Some((range, private)) = kind.declared(class, name) {
                hidden &= is_hidden(class, private);
                family.declarations.push(Declaration { path, class, range });
            }
        }
        if hidden {
            family.hidden = true;
            continue;
        }
        // 子を通して、直接の関係のない親とインターフェースもつながる。
        let own = index.classes(&owner).map(|(_, class)| class);
        let descendants = index.descendants(&owner).into_iter().map(|(_, c)| c);
        for class in own.chain(descendants) {
            let ancestors = index.ancestors(class);
            unknown.extend(ancestors.unknown.iter().map(ToString::to_string));
            let ancestors = ancestors.classes.iter().map(|(_, class)| *class);
            for related in ancestors.chain([class]) {
                let declared = kind.declared(related, name);
                if declared.is_some_and(|(_, private)| !is_hidden(related, private))
                    && seen.insert(related.name.to_ascii_lowercase())
                {
                    pending.push(related.name.to_string());
                }
            }
        }
    }
    family.unknown = unknown.into_iter().collect();
    family.unknown.sort_unstable();
    family
}

/// 子から見えないか。トレイトの `private` は、使うクラスのものになる。
pub(super) fn is_hidden(class: &Class, private: bool) -> bool {
    private && class.kind != ClassKind::Trait
}
