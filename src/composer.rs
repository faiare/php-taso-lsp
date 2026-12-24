//! `composer.json` の `psr-4` による、ファイルとクラスの名前の対応。

use std::cmp::Reverse;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// `autoload` と `autoload-dev` の `psr-4`。
#[derive(Debug, Default)]
pub(crate) struct Autoload {
    /// 名前の前置き（終わりの `\` を含む）と、そのディレクトリ。
    roots: Vec<(String, PathBuf)>,
}

/// パスから決まる、クラスの名前。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Named<'a> {
    pub prefix: &'a str,
    /// 完全な名前。PHP の名前として正しいとは限らない。
    pub class: String,
}

impl Autoload {
    /// 作業フォルダーと、そこに置いた `composer.json` の内容を読む。壊れていれば、対応がないものとする。
    pub(crate) fn read<'a>(composers: impl IntoIterator<Item = (&'a Path, Vec<u8>)>) -> Self {
        let mut roots = Vec::new();
        for (folder, json) in composers {
            let json: Value = serde_json::from_slice(&json).unwrap_or_default();
            for section in ["autoload", "autoload-dev"] {
                let Some(prefixes) = json[section]["psr-4"].as_object() else {
                    continue;
                };
                for (prefix, directories) in prefixes {
                    let directories = match directories {
                        Value::Array(directories) => directories.as_slice(),
                        directory => std::slice::from_ref(directory),
                    };
                    let directories = directories.iter().filter_map(Value::as_str);
                    roots.extend(directories.map(|d| (prefix.clone(), folder.join(d))));
                }
            }
        }
        // 内側のディレクトリほど、同じディレクトリでは前置きが長いほど、確かな対応とする。
        roots.sort_by_key(|(prefix, directory)| {
            Reverse((directory.components().count(), prefix.len()))
        });
        Self { roots }
    }

    /// `path` にあるクラスの名前。確かなものから並べる。
    pub(crate) fn names(&self, path: &Path) -> Vec<Named<'_>> {
        if path.extension().is_none_or(|extension| extension != "php") {
            return Vec::new();
        }
        let stem = path.with_extension("");
        let named = |(prefix, directory): &'_ (String, PathBuf)| {
            let parts = stem.strip_prefix(directory).ok()?.components();
            let parts: Option<Vec<&str>> = parts
                .map(|part| match part {
                    Component::Normal(part) => part.to_str(),
                    _ => None,
                })
                .collect();
            Some(format!("{prefix}{}", parts?.join("\\")))
        };
        let named = self.roots.iter().filter_map(|root| {
            let class = named(root)?;
            Some(Named {
                prefix: &root.0,
                class,
            })
        });
        named.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_named_by_the_nearest_directory() {
        let json = br#"{
            "autoload": {"psr-4": {"App\\": "app/", "App\\Core\\": ["./app/Core", "core/"], "": "src"}},
            "autoload-dev": {"psr-4": {"Tests\\": "app/tests/"}}
        }"#;
        let other = br#"{"autoload": {"psr-4": {"App\\": "app/"}}}"#;
        let autoload = Autoload::read([
            (Path::new("/p"), json.to_vec()),
            (Path::new("/q"), other.to_vec()),
        ]);
        let names = |path: &str| -> Vec<String> {
            let names = autoload.names(Path::new(path)).into_iter();
            names.map(|named| named.class).collect()
        };
        assert_eq!(names("/p/app/Models/Post.php"), ["App\\Models\\Post"]);
        assert_eq!(names("/p/app/Core/A.php"), ["App\\Core\\A"; 2]);
        assert_eq!(names("/p/core/A.php"), ["App\\Core\\A"]);
        assert_eq!(names("/p/app/tests/A.php"), ["Tests\\A", "App\\tests\\A"]);
        assert_eq!(names("/p/src/Foo.php"), ["Foo"]);
        assert_eq!(names("/q/app/Foo.php"), ["App\\Foo"]);
        assert_eq!(names("/q/src/Foo.php"), [""; 0]);
        assert_eq!(names("/p/lib/Foo.php"), [""; 0]);
        assert_eq!(names("/p/app/Foo.txt"), [""; 0]);
        assert_eq!(names("/p/application/Foo.php"), [""; 0]);
    }

    #[test]
    fn broken_files_have_no_names() {
        for json in ["", "{", "[]", r#"{"autoload": {"psr-4": 1}}"#] {
            let autoload = Autoload::read([(Path::new("/p"), json.as_bytes().to_vec())]);
            assert_eq!(autoload.names(Path::new("/p/a.php")), []);
        }
    }
}
