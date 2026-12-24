//! 作業フォルダー。片方がもう片方の中にあってもよい。

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 相手の並べた順の、作業フォルダー。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folders(Arc<[PathBuf]>);

impl Folders {
    /// 同じものは 1 つにする。
    pub fn new(paths: impl IntoIterator<Item = impl Into<PathBuf>>) -> Self {
        let mut folders: Vec<PathBuf> = Vec::new();
        for path in paths {
            let path = path.into();
            if !folders.contains(&path) {
                folders.push(path);
            }
        }
        Self(folders.into())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().map(PathBuf::as_path)
    }

    /// `path` の属するフォルダーと、そこからのパス。重なっていれば、いちばん内側のもの。
    #[must_use]
    pub fn split<'a>(&'a self, path: &'a Path) -> Option<(&'a Path, &'a Path)> {
        let containing = self
            .iter()
            .filter_map(|folder| Some((folder, path.strip_prefix(folder).ok()?)));
        containing.min_by_key(|(_, inner)| inner.as_os_str().len())
    }

    /// `removed` を除いて、`added` を加えたもの。
    #[must_use]
    pub fn changed(&self, removed: &[PathBuf], added: &[PathBuf]) -> Self {
        let kept = self.0.iter().filter(|folder| !removed.contains(folder));
        Self::new(kept.chain(added))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_belongs_to_the_innermost_folder() {
        let folders = Folders::new(["/a", "/a/b/", "/ab", "/a"]);
        assert_eq!(folders.iter().count(), 3);
        let split = |path: &str| {
            let (folder, inner) = folders.split(Path::new(path))?;
            Some((folder.to_owned(), inner.to_owned()))
        };
        let pair = |folder: &str, inner: &str| Some((folder.into(), inner.into()));
        assert_eq!(split("/a/c.php"), pair("/a", "c.php"));
        assert_eq!(split("/a/b/c.php"), pair("/a/b", "c.php"));
        assert_eq!(split("/ab/c.php"), pair("/ab", "c.php"));
        assert_eq!(split("/abc/c.php"), None);
    }

    #[test]
    fn folders_are_added_and_removed() {
        let folders = Folders::new(["/a", "/b"]);
        let changed = folders.changed(&["/a/".into(), "/none".into()], &["/b".into(), "/c".into()]);
        assert_eq!(changed, Folders::new(["/b", "/c"]));
        assert_eq!(folders.changed(&[], &["/a".into()]), folders);
    }
}
