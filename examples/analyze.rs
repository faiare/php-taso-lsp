//! ディレクトリの下の PHP をすべて索引に入れて評価し、かかった時間と、分かったものの割合を出す。
//!
//! 使い方: `cargo run --release --example analyze -- <ディレクトリ>...`

use std::path::Path;
use std::time::Instant;
use std::{env, fs, io, thread};

use mago_allocator::LocalArena;
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{Syntax, TextRange};
use php_taso_lsp::project::{index_directory, php_files};
use php_taso_lsp::types::Type;

#[derive(Default)]
struct Known {
    types: (usize, usize),
    references: (usize, usize),
}

impl Observer for Known {
    fn expression(&mut self, _: TextRange, r#type: &Type) {
        self.types.0 += usize::from(r#type.is_defined());
        self.types.1 += 1;
    }

    fn reference(&mut self, _: TextRange, symbol: Option<&Symbol>) {
        // 変数とクラスの名前は、いつも答えられるので数えない。
        if !matches!(symbol, Some(Symbol::Variable(_) | Symbol::Class(_))) {
            self.references.0 += usize::from(symbol.is_some());
            self.references.1 += 1;
        }
    }

    fn documented(&mut self, _: TextRange, _: &Symbol) {
        // 直前の `reference` が `None` で数えているので、分かったものにだけ足す。
        self.references.0 += 1;
    }
}

fn milliseconds(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}

fn run() -> io::Result<()> {
    for directory in env::args().skip(1) {
        let start = Instant::now();
        let index = index_directory(Path::new(&directory))?;
        println!(
            "{directory}\n  索引（読み込みを含む、並列）: {:.0} ms",
            milliseconds(start)
        );

        let files = php_files(Path::new(&directory))?;
        let sources = files.iter().map(fs::read).collect::<io::Result<Vec<_>>>()?;
        let mut known = Known::default();
        let mut slowest = (0.0, 0);
        let start = Instant::now();
        let mut arena = LocalArena::new();
        for (position, source) in sources.iter().enumerate() {
            let began = Instant::now();
            let program = Syntax::of(&files[position]).parse(&arena, source);
            analyze(program, &index, &mut known);
            arena.reset();
            let took = milliseconds(began);
            if took > slowest.0 {
                slowest = (took, position);
            }
        }
        println!(
            "  解析と推論（1 スレッド）: {:.0} ms、{} ファイル",
            milliseconds(start),
            files.len()
        );
        println!("  型の分かった式: {} / {}", known.types.0, known.types.1);
        println!(
            "  指すものの分かった関数とメンバー: {} / {}",
            known.references.0, known.references.1
        );
        if let Some(file) = files.get(slowest.1) {
            println!("  最も遅いファイル: {:.1} ms {}", slowest.0, file.display());
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    // 深く入れ子になった式に備える。
    let worker = thread::Builder::new().stack_size(64 << 20).spawn(run)?;
    worker
        .join()
        .map_err(|_| io::Error::other("評価の途中で落ちた"))?
}
