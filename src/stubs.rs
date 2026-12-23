//! PHP の標準の関数とクラス。
//!
//! `jetbrains/phpstorm-stubs` を要約に変換したもの。`tools/stubs/update.sh` で作り直す。

use crate::index::FileSummary;

static DATA: &[u8] = include_bytes!("stubs/php.postcard");

/// 標準の宣言。ソースがないので、名前の範囲はすべて空。
///
/// # Panics
///
/// 埋め込んだデータが [`FileSummary`] の今の形と合わないとき。
#[must_use]
pub fn summary() -> FileSummary {
    postcard::from_bytes(DATA).expect("データが古い。tools/stubs/update.sh で作り直す")
}
