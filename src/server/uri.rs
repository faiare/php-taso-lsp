//! 文書の URI と、索引などで使う名前（パス）の対応。
//!
//! `file:` の文書の名前は、ディスクのパス。ほかの文書（保存していないものなど）の名前は、URI の `/` を NUL に
//! 替え、書き方の決まる拡張子を付けたもの。NUL はディスクのパスにも URI にも書けないので、どのファイルとも
//! 重ならず、読もうとしても必ず失敗する。`/` で始まらないので、どのディレクトリの中でもない。

use std::path::{Path, PathBuf};

use lsp_types::Uri;
use taso_lsp_base::uri::is_file;
pub use taso_lsp_base::uri::{from_path, to_path};

/// `file:` でない文書の名前の終わり。
const PHP: &str = "\0.php";
const BLADE: &str = "\0.blade.php";

/// `language` の文書として開いたものの名前。扱わないものは `None`。
///
/// `file:` では、言語をパスで決める。
pub fn opened(uri: &Uri, language: &str) -> Option<PathBuf> {
    if is_file(uri) {
        return to_path(uri);
    }
    match language {
        "php" => Some(named(uri, PHP)),
        "blade" => Some(named(uri, BLADE)),
        _ => None,
    }
}

/// `uri` の指す文書の名前。`file:` でないものは、開いている（`is_open`）ときだけ。
pub fn name(uri: &Uri, is_open: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    if is_file(uri) {
        return to_path(uri);
    }
    let mut names = [PHP, BLADE].into_iter().map(|end| named(uri, end));
    names.find(|name| is_open(name))
}

fn named(uri: &Uri, end: &str) -> PathBuf {
    let name = uri.as_str().replace('/', "\0");
    PathBuf::from(name + end)
}

/// 利用者に見せる文の中の名前を、もとの URI に戻したもの。
pub fn readable(text: &str) -> String {
    let text = text.replace(BLADE, "").replace(PHP, "");
    text.replace('\0', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::Syntax;

    #[test]
    fn other_documents_have_names_that_no_file_has() {
        let parsed = |uri: &str| -> Uri { uri.parse().unwrap() };
        let mut names = Vec::new();
        for uri in [
            "untitled:Untitled-1",
            "untitled:/p/vendor/a.blade.php",
            "untitled:/p//vendor/a.blade.php",
            "untitled:%2Fp/vendor/a.blade.php",
            "git:/p/a.php?ref=~#1",
        ] {
            let uri = parsed(uri);
            for (language, is_blade) in [("php", false), ("blade", true)] {
                let name = opened(&uri, language).unwrap();
                assert!(name.is_relative() && name.iter().count() == 1, "{name:?}");
                assert!(std::fs::read(&name).is_err());
                assert_eq!(Syntax::of(&name).is_blade(), is_blade);
                assert_eq!(super::name(&uri, |open| open == name).as_ref(), Some(&name));
                let shown = readable(&format!("{} を読めない", name.display()));
                assert_eq!(shown, format!("{} を読めない", uri.as_str()));
                names.push(name);
            }
            assert_eq!(opened(&uri, "plaintext"), None);
            assert_eq!(super::name(&uri, |_| false), None);
        }
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
    }

    #[test]
    fn the_path_decides_the_language_of_files() {
        let uri = "file:///a/b.php".parse().unwrap();
        assert_eq!(opened(&uri, "plaintext"), Some("/a/b.php".into()));
        assert_eq!(name(&uri, |_| false), Some("/a/b.php".into()));
        for uri in ["file://host/a.php", "FILE:a.php"] {
            assert_eq!(opened(&uri.parse().unwrap(), "php"), None, "{uri}");
        }
    }
}
