//! どのファイルを調べるか、索引に宣言がすべてそろっているか。

use std::fs;
use std::path::{Component, Path};

use crate::parse::Syntax;
use serde_json::Value;

/// それだけで動くパッケージの種類。`wordpress-plugin` などは、ほかのアプリの中で動き、その宣言を使う。
const STANDALONE: [&str; 3] = ["project", "library", "symfony-bundle"];

/// `root` の下のファイル `path` が、利用者の書く PHP か。
///
/// Blade のテンプレートは、PHP として読める所のほかでも名前を使う。`vendor` の中には、入れていない任意の
/// 依存を使うコードが多く、利用者は直さない。`.phpstorm.meta.php` は道具に見せるもので、動かない。
#[must_use]
pub fn is_checked(root: Option<&Path>, path: &Path) -> bool {
    let inner = root.and_then(|root| path.strip_prefix(root).ok());
    let mut names = inner.unwrap_or(path).iter();
    Syntax::of(path) != Syntax::Blade
        && !names.any(|name| name == "vendor" || name == ".phpstorm.meta.php")
}

/// `root` の下を索引に入れれば、`path` のファイルが使う宣言が、すべてそろうか。
///
/// 依存を Composer で入れてあり、`root` の外のコードを使わないときだけ、そろうとみなす。
#[must_use]
pub fn is_complete(root: &Path, path: &Path) -> bool {
    let directories = path.ancestors().skip(1);
    let mut inside = directories.take_while(|directory| directory.starts_with(root));
    let Some(package) = inside.find(|directory| directory.join("composer.json").is_file()) else {
        return false;
    };
    if path.parent() == Some(package) {
        // `.php-cs-fixer.php` や `deploy.php` は、別に入れた道具が読み、その宣言を使う。
        return false;
    }
    let composer = fs::read(package.join("composer.json")).ok();
    let composer = composer.and_then(|json| serde_json::from_slice::<Value>(&json).ok());
    let Some(composer) = composer else {
        return false;
    };
    let is_standalone = match &composer["type"] {
        Value::Null => true,
        kind => kind.as_str().is_some_and(|kind| STANDALONE.contains(&kind)),
    };
    let vendor = package.join("vendor");
    is_standalone
        && vendor.join("autoload.php").is_file()
        && !["autoload", "autoload-dev"]
            .iter()
            .any(|key| leaves(&composer[key]))
        && !has_links(&vendor)
}

/// 読み込む場所に、パッケージの外のものがあるか。
fn leaves(autoload: &Value) -> bool {
    match autoload {
        Value::String(path) => {
            let mut parts = Path::new(path).components();
            parts.any(|part| matches!(part, Component::ParentDir | Component::RootDir))
        }
        Value::Array(paths) => paths.iter().any(leaves),
        Value::Object(paths) => paths
            .iter()
            // 除く場所は、パッケージからの相対のパスを `/` で始めて書く。
            .any(|(key, paths)| key != "exclude-from-classmap" && leaves(paths)),
        _ => false,
    }
}

/// パッケージがシンボリックリンクになっているか（`path` のリポジトリ）。索引はリンクをたどらない。
fn has_links(vendor: &Path) -> bool {
    let entries = |directory: &Path| fs::read_dir(directory).into_iter().flatten().flatten();
    let is_link = |entry: &fs::DirEntry| entry.file_type().is_ok_and(|kind| kind.is_symlink());
    entries(vendor).any(|owner| {
        // `vendor/bin` には、実行ファイルへのリンクが並ぶ。
        owner.file_name() != "bin"
            && (is_link(&owner) || entries(&owner.path()).any(|package| is_link(&package)))
    })
}
