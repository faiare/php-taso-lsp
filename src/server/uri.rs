//! 文書の URI と、索引などで使う名前（パス）の対応。
//!
//! `file:` の文書の名前は、ディスクのパス。ほかの文書（保存していないものなど）の名前は、URI の `/` を NUL に
//! 替え、書き方の決まる拡張子を付けたもの。NUL はディスクのパスにも URI にも書けないので、どのファイルとも
//! 重ならず、読もうとしても必ず失敗する。`/` で始まらないので、どのディレクトリの中でもない。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use lsp_types::Uri;

/// 絶対パスの URI。
///
/// 使う側（Taso Code）は URI を文字列で比べるので、同じく unreserved と `/` のほかをすべて
/// `%XX` にする。
pub fn from_path(path: &Path) -> Option<Uri> {
    if !path.is_absolute() {
        return None;
    }
    let mut uri = String::from("file://");
    for byte in path.to_str()?.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").ok()?;
        }
    }
    uri.parse().ok()
}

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

fn is_file(uri: &Uri) -> bool {
    let scheme = uri.as_str().split(':').next();
    scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("file"))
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

/// `file://` の URI のパス。ほかのスキームと、ホストの付いたものは `None`。
pub fn to_path(uri: &Uri) -> Option<PathBuf> {
    let encoded = uri.as_str().strip_prefix("file://")?;
    if !encoded.starts_with('/') {
        return None;
    }
    let mut path = Vec::with_capacity(encoded.len());
    let mut bytes = encoded.bytes();
    while let Some(byte) = bytes.next() {
        path.push(if byte == b'%' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            u8::try_from(digit()? * 16 + digit()?).ok()?
        } else {
            byte
        });
    }
    String::from_utf8(path).ok().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::Syntax;

    #[test]
    fn paths_round_trip() {
        let path = Path::new("/a b/日本/c#(1)%.php");
        let uri = from_path(path).unwrap();
        assert_eq!(
            uri.as_str(),
            "file:///a%20b/%E6%97%A5%E6%9C%AC/c%23%281%29%25.php"
        );
        assert_eq!(to_path(&uri).unwrap(), path);
    }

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

    #[test]
    fn only_local_files_have_paths() {
        assert!(from_path(Path::new("a.php")).is_none());
        for uri in [
            "untitled:Untitled-1",
            "https://example.com/a",
            "file://host/a",
        ] {
            assert!(to_path(&uri.parse().unwrap()).is_none(), "{uri}");
        }
    }
}
