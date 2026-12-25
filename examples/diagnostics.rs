//! ディレクトリの下の PHP をすべて調べて、診断と、かかった時間を出す。
//!
//! 使い方: `cargo run --release --example diagnostics -- <ディレクトリ> [調べる場所]`
//!
//! 索引は `<ディレクトリ>` 全体から作り、`[調べる場所]`（その下のパスの始まり）のファイルだけを調べる。
//! 宣言がすべてそろっているとみなすので、入れていない依存への参照も出す。

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

use mago_allocator::LocalArena;
use php_taso_lsp::diagnostics::diagnose;
use php_taso_lsp::infer::{Observer, analyze};
use php_taso_lsp::locale::Locale;
use php_taso_lsp::parse::parse;
use php_taso_lsp::project::{index_directory, php_files};

struct Nothing;

impl Observer for Nothing {}

fn run() -> io::Result<()> {
    let mut arguments = env::args().skip(1);
    let directory = arguments.next().expect("ディレクトリがない");
    let start = arguments.next().unwrap_or_default();
    let directory = Path::new(&directory);
    let index = index_directory(directory)?;

    let mut counts = BTreeMap::new();
    let (mut parsing, mut inferring, mut diagnosing) = <(Duration, Duration, Duration)>::default();
    let mut slowest = (Duration::ZERO, String::new());
    let mut checked = 0;
    let mut arena = LocalArena::new();
    for path in php_files(directory)? {
        let relative = path.strip_prefix(directory).unwrap_or(&path);
        if !relative.starts_with(&start) {
            continue;
        }
        checked += 1;
        let source = fs::read(&path)?;
        let began = Instant::now();
        let program = parse(&arena, &source);
        parsing += began.elapsed();
        let began = Instant::now();
        analyze(program, &index, &mut Nothing);
        inferring += began.elapsed();
        let began = Instant::now();
        let found = diagnose(program, &path, &index, &|path| fs::read(path).ok(), &|| {
            true
        });
        let took = began.elapsed();
        diagnosing += took;
        if took > slowest.0 {
            slowest = (took, relative.display().to_string());
        }
        for diagnostic in found {
            *counts.entry(diagnostic.message.kind()).or_insert(0) += 1;
            let before = &source[..diagnostic.range.start as usize];
            let line = before.iter().filter(|byte| **byte == b'\n').count() + 1;
            println!(
                "{:?}\t{}:{line}\t{}",
                diagnostic.message.kind(),
                relative.display(),
                diagnostic.message.text(Locale::Japanese)
            );
        }
        arena.reset();
    }
    eprintln!("{checked} ファイル: {counts:?}");
    eprintln!("構文解析 {parsing:.0?}、推論 {inferring:.0?}、診断（推論を含む） {diagnosing:.0?}");
    eprintln!("最も遅いファイル: {:.1?} {}", slowest.0, slowest.1);
    Ok(())
}

fn main() -> io::Result<()> {
    // 深く入れ子になった式に備える。
    let worker = thread::Builder::new().stack_size(64 << 20).spawn(run)?;
    worker
        .join()
        .map_err(|_| io::Error::other("診断の途中で落ちた"))?
}
