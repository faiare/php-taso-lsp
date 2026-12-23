//! ディレクトリの下の PHP をすべて評価し、かかった時間と、型の分かった引数の割合を出す。
//!
//! 使い方: `cargo run --release --example analyze -- <ディレクトリ>...`

use std::path::{Path, PathBuf};
use std::time::Instant;
use std::{env, fs, io, thread};

use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_syntax::parser::parse_file_content_with_settings;
use mago_syntax::settings::ParserSettings;
use php_taso_lsp::infer::analyze;

fn collect(directory: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect(&path, files)?;
        } else if kind.is_file() && path.extension().is_some_and(|extension| extension == "php") {
            files.push(path);
        }
    }
    Ok(())
}

fn run() -> io::Result<()> {
    for directory in env::args().skip(1) {
        let mut files = Vec::new();
        collect(Path::new(&directory), &mut files)?;
        let sources = files.iter().map(fs::read).collect::<io::Result<Vec<_>>>()?;
        let settings = ParserSettings {
            recover_incomplete: true,
            ..ParserSettings::default()
        };

        let (mut arguments, mut known) = (0_usize, 0_usize);
        let mut slowest = (0.0, 0);
        let start = Instant::now();
        let mut arena = LocalArena::new();
        for (index, source) in sources.iter().enumerate() {
            let began = Instant::now();
            let program = parse_file_content_with_settings(
                &arena,
                FileId::new(b"file.php"),
                source,
                settings,
            );
            analyze(program, &mut |call| {
                arguments += call.arguments.len();
                known += call.arguments.iter().filter(|t| t.is_defined()).count();
            });
            arena.reset();
            let took = began.elapsed().as_secs_f64() * 1e3;
            if took > slowest.0 {
                slowest = (took, index);
            }
        }
        let total = start.elapsed().as_secs_f64() * 1e3;
        println!("{directory}: {} ファイル、{total:.0} ms", files.len());
        println!("  関数の引数 {arguments} 件のうち、型が分かったもの {known} 件");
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
