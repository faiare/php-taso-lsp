//! ファイルに出てくる単語。名前を探すときに、読むファイルを絞る。

use std::path::Path;

use mago_syntax::cst::Program;

use super::Index;

/// 1 つのファイルの単語（識別子の形の並び）の要約値。小さい順で、重複はない。
///
/// 構文によらず、コメントと文字列の中も含む。大文字と小文字は区別しない。違う単語の要約値が重なると、
/// 余分なファイルが候補に入るが、漏れることはない。
#[derive(Debug, Default, PartialEq)]
pub struct Words(Box<[u32]>);

impl Words {
    pub(super) fn of(program: &Program) -> Self {
        let mut hashes = hashes(program.source_text);
        hashes.sort_unstable();
        hashes.dedup();
        Self(hashes.into())
    }

    /// `word` があるか。違う単語でも、要約値が同じなら `true`。
    pub(super) fn contains(&self, word: &str) -> bool {
        self.0.binary_search(&hash(word.as_bytes())).is_ok()
    }
}

impl Index {
    /// `word` が出てくるかもしれないファイル。`word` は、名前空間の区切りを含まない 1 つの単語。
    pub fn files_with(&self, word: &str) -> impl Iterator<Item = &Path> {
        let word = hash(word.as_bytes());
        self.files.iter().flatten().filter_map(move |file| {
            let (path, summary) = file;
            summary.words.0.binary_search(&word).ok().map(|_| &**path)
        })
    }
}

/// PHP の識別子に使えるバイト。
#[must_use]
pub const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

/// `source` のすべての単語の [`hash`]。ソースの全体を読むので、切り出しながら計算する。
fn hashes(source: &[u8]) -> Vec<u32> {
    let mut hashes = Vec::new();
    let mut bytes = source.iter();
    while let Some(first) = bytes.next() {
        let mut lower = WORD[usize::from(*first)];
        if lower == 0 {
            continue;
        }
        let mut hash = START;
        while lower != 0 {
            hash = mix(hash, lower);
            lower = bytes.next().map_or(0, |byte| WORD[usize::from(*byte)]);
        }
        if !first.is_ascii_digit() {
            hashes.push(hash);
        }
    }
    hashes
}

/// 小文字にした単語の要約値（FNV-1a）。
fn hash(word: &[u8]) -> u32 {
    word.iter()
        .fold(START, |hash, byte| mix(hash, byte.to_ascii_lowercase()))
}

const START: u32 = 0x811c_9dc5;

fn mix(hash: u32, byte: u8) -> u32 {
    (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
}

/// 単語のバイトは小文字にしたもの、ほかは 0。
static WORD: [u8; 256] = {
    let mut table = [0; 256];
    let mut byte = u8::MAX;
    while byte > 0 {
        if is_word_byte(byte) {
            table[byte as usize] = byte.to_ascii_lowercase();
        }
        byte -= 1;
    }
    table
};
