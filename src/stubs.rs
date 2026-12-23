//! PHP の標準の関数とクラス。
//!
//! `jetbrains/phpstorm-stubs` を要約に変換したものと、読むためのソース。`tools/stubs/update.sh` で作り直す。

use miniz_oxide::inflate::decompress_to_vec;

use crate::index::FileSummary;

static DATA: &[u8] = include_bytes!("stubs/php.postcard");

/// ファイルの名前と、deflate で圧縮したソースの並び。
static SOURCES: &[u8] = include_bytes!("stubs/sources.postcard");

/// 標準の宣言。ソースとは別に持つので、名前の範囲はすべて空。
///
/// # Panics
///
/// 埋め込んだデータが [`FileSummary`] の今の形と合わないとき。
#[must_use]
pub fn summary() -> FileSummary {
    postcard::from_bytes(DATA).expect("データが古い。tools/stubs/update.sh で作り直す")
}

/// 標準の宣言のソース。ファイルの名前（`Core/Core.php` など）と内容を、[`summary`] にまとめた順に返す。
///
/// # Panics
///
/// 埋め込んだデータが壊れているとき。
pub fn sources() -> impl Iterator<Item = (&'static str, Vec<u8>)> {
    let files: Vec<(&str, &[u8])> = postcard::from_bytes(SOURCES).expect("データが壊れている");
    files.into_iter().map(|(name, compressed)| {
        let source = decompress_to_vec(compressed).expect("データが壊れている");
        (name, source)
    })
}
