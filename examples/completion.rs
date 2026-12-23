//! 補完の速度を測る。
//!
//! `cargo run --release --example completion -- <ディレクトリ> <ファイル> <足すコード>...`
//!
//! `<ファイル>` の、最後の `}` の前にメソッドを足し、その中に `<足すコード>` を書いた終わりで尋ねる。

use std::path::Path;
use std::time::Instant;
use std::{env, fs};

use mago_allocator::LocalArena;
use php_taso_lsp::completion::complete;
use php_taso_lsp::index::summarize;
use php_taso_lsp::parse::{Syntax, parse};
use php_taso_lsp::project::index_directory;

const TIMES: usize = 50;

fn main() {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [directory, file, codes @ ..] = arguments.as_slice() else {
        eprintln!("使い方: completion <ディレクトリ> <ファイル> <足すコード>...");
        return;
    };
    let mut index = index_directory(Path::new(directory)).expect("読めないディレクトリ");
    let original = fs::read_to_string(file).expect("読めないファイル");
    let end = original.rfind('}').expect("クラスがない");
    for code in codes {
        let written = format!("{}function added() {{ {code}", &original[..end]);
        let source = format!("{written}\n}}\n{}", &original[end..]);
        let arena = LocalArena::new();
        index.set(file.into(), summarize(parse(&arena, source.as_bytes())));
        let mut times: Vec<_> = (0..TIMES)
            .map(|_| {
                let start = Instant::now();
                let found = complete(&index, Syntax::Php, &source, written.len());
                (start.elapsed(), found.items.len())
            })
            .collect();
        times.sort();
        let (median, count) = times[TIMES / 2];
        let (longest, _) = times[TIMES - 1];
        println!("{code}: {count} 件、中央値 {median:.2?}、最大 {longest:.2?}");
    }
}
