//! ファイルのパスと `file://` の URI の変換。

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
