//! ログインする利用者のクラスを設定したファイルの表。

use std::path::Path;
use std::sync::Arc;

use super::{FileSummary, Index};

/// ファイルの番号。順に意味はない。
#[derive(Clone, Debug, Default)]
pub(super) struct Users(Vec<usize>);

impl Users {
    pub(super) fn add(&mut self, file: usize, summary: &FileSummary) {
        if !user_classes(summary).is_empty() {
            self.0.push(file);
        }
    }

    pub(super) fn forget(&mut self, file: usize, summary: &FileSummary) {
        if !user_classes(summary).is_empty() {
            self.0.retain(|other| *other != file);
        }
    }
}

fn user_classes(summary: &FileSummary) -> &[Option<Arc<str>>] {
    summary
        .framework
        .as_ref()
        .map_or(&[], |facts| &facts.user_classes)
}

impl Index {
    /// Symfony の `security` の設定に書かれた利用者のクラスと、そのファイル。
    pub(crate) fn user_classes(&self) -> impl Iterator<Item = (&Path, &[Option<Arc<str>>])> {
        let files = self.users.0.iter();
        files.filter_map(|file| {
            let (path, summary) = self.files[*file].as_ref()?;
            Some((&**path, user_classes(summary)))
        })
    }
}

#[cfg(test)]
mod tests {
    use mago_allocator::LocalArena;

    use super::*;
    use crate::index::summarize;
    use crate::parse::parse;

    #[test]
    fn replacing_and_removing_a_file_updates_its_users() {
        let mut index = Index::default();
        let set = |index: &mut Index, path: &str, class: &str| {
            let source = format!(
                "<?php return ['security' => ['providers' => ['a' => ['entity' => ['class' => {class}]]]]];"
            );
            let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
            index.set(path.into(), summary);
        };
        let users = |index: &Index| {
            let files = index.user_classes();
            files
                .flat_map(|(path, classes)| {
                    let classes = classes.iter().flatten();
                    classes.map(|class| format!("{} {class}", path.display()))
                })
                .collect::<Vec<_>>()
        };
        set(&mut index, "a.php", "A::class");
        set(&mut index, "b.php", "B::class");
        assert_eq!(users(&index), ["a.php A", "b.php B"]);
        set(&mut index, "b.php", "C::class");
        assert_eq!(users(&index), ["a.php A", "b.php C"]);

        index.set("a.php".into(), FileSummary::default());
        assert_eq!(users(&index), ["b.php C"]);
        index.remove(Path::new("b.php"));
        assert!(users(&index).is_empty());
        set(&mut index, "b.php", "B::class");
        assert_eq!(users(&index), ["b.php B"]);
    }
}
