//! HTML の中に PHP か Blade を書いたものの整形。並べ方は、Laravel の Pint の Blade の整形に合わせる。
//!
//! ソースを木にし（[`read`]）、幅に合わせて並べ（[`print`]・[`layout`]）、もう 1 度読んで、意味が変わって
//! いないことを確かめる（[`check`]）。

mod check;
mod cover;
mod display;
mod kind;
mod layout;
mod print;
mod read;
mod tokens;
mod tree;

use std::path::{Component, Path};

use super::Options;
use layout::{Layout, Shape};

/// 1 行の幅。Pint と同じ。
const WIDTH: usize = 120;

/// 整形しないディレクトリ。空白に意味があるメールと Boost の指示、人が書いたのではないもの。
const LEFT_ALONE: [&[&str]; 5] = [
    &["resources", "views", "emails"],
    &["resources", "views", "mail"],
    &["resources", "boost", "guidelines"],
    &["storage", "framework", "views"],
    &["node_modules"],
];

/// `path` のテンプレートを整形しないか。Pint と同じ。
#[must_use]
pub fn is_left_alone(path: &Path) -> bool {
    let is_envoy = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("envoy.blade.php"));
    let directories: Vec<_> = path.components().map(Component::as_os_str).collect();
    is_envoy
        || LEFT_ALONE.iter().any(|left| {
            let mut windows = directories.windows(left.len());
            windows.any(|part| part.iter().zip(*left).all(|(one, other)| one == other))
        })
}

/// 整形した `source`。改行は `\n`。読めないか、整形すると意味が変わるなら `None`。
#[must_use]
pub fn format(source: &str, is_blade: bool, options: Options) -> Option<String> {
    let source = source.replace("\r\n", "\n");
    let (output, is_joined) = arranged(&source, is_blade, options)?;
    // 字下げが入ると、行をつなげなくてよくなることがある。
    if is_joined {
        return arranged(&output, is_blade, options).map(|(output, _)| output);
    }
    Some(output)
}

/// 1 度だけ並べたものと、`?>` の後の空白を残すために行をつなげたか。
fn arranged(source: &str, is_blade: bool, options: Options) -> Option<(String, bool)> {
    let root = read::read(source, is_blade)?;
    let mut layout = Layout::new(options);
    print::document(&mut layout, &root);
    let shape = Shape {
        width: WIDTH,
        tab_width: options.tab_width,
        uses_tabs: options.uses_tabs,
    };
    let (mut output, is_joined) = layout.print(shape, source.len() * 5 / 4);
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    let is_same = check::is_same(&root, &read::read(&output, is_blade)?);
    is_same.then_some((output, is_joined))
}

/// 整形の前後で、意味が変わっていないか。
pub(super) fn is_same(before: &str, after: &str, is_blade: bool) -> bool {
    let (before, after) = (before.replace("\r\n", "\n"), after.replace("\r\n", "\n"));
    let trees = read::read(&before, is_blade).zip(read::read(&after, is_blade));
    trees.is_some_and(|(before, after)| check::is_same(&before, &after))
}

/// `html` に、HTML の要素の開始タグか閉じタグがあるか。平文や XML と見分ける。
pub(super) fn has_element(html: &str) -> bool {
    memchr::memchr_iter(b'<', html.as_bytes()).any(|at| {
        let rest = &html[at + 1..];
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        let is_name = |next: char| next.is_ascii_alphanumeric();
        let name = &rest[..rest.find(|next| !is_name(next)).unwrap_or(rest.len())];
        display::is_known(name)
    })
}
