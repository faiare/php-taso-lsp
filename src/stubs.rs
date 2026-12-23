//! PHP の標準の関数とクラス。
//!
//! `jetbrains/phpstorm-stubs` を要約に変換したものと、読むためのソース。`tools/stubs/update.sh` で作り直す。

use miniz_oxide::inflate::decompress_to_vec;

use crate::index::FileSummary;

static DATA: &[u8] = include_bytes!("stubs/php.postcard");

/// [`summary`] に入れていない宣言（PECL の拡張と、古い版の PHP のもの）の名前の、[`name_hash`]。
/// 4 バイトのリトルエンディアンで、小さい順。
static ELSEWHERE: &[u8] = include_bytes!("stubs/elsewhere.hashes");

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

/// `name` が、[`summary`] にはないが、動かす環境によってはあるものか。
///
/// `name` は、クラス・関数・定数の完全な名前か、`クラス::メソッド`。知っている名前空間の中のものも、あるとする。
#[must_use]
pub fn is_known_elsewhere(name: &str) -> bool {
    let (hashes, _) = ELSEWHERE.as_chunks::<4>();
    let contains = |name: &str| {
        let hash = name_hash(name);
        let found = hashes.binary_search_by_key(&hash, |bytes| u32::from_le_bytes(*bytes));
        found.is_ok()
    };
    let namespace = name.find('\\').map(|end| &name[..=end]);
    contains(name) || namespace.is_some_and(contains)
}

/// 大文字と小文字を区別しない、名前の要約値（FNV-1a）。重なると、ない名前をあるとみなすだけ。
#[must_use]
pub fn name_hash(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte.to_ascii_lowercase())).wrapping_mul(0x0100_0193)
    })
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
