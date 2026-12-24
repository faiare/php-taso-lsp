//! ディレクトリの下の PHP をすべて整形して、変わる行の数と、かかった時間を出す。
//!
//! 使い方: `cargo run --release --example formatting -- <ディレクトリ> <pint|per>`
//!
//! 整形した結果を、もう 1 度整形して変わるものと、整形しないものは、パスを出す。

use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

use php_taso_lsp::formatting::{Options, Style, apply, format};
use php_taso_lsp::project::php_files;

fn run() -> io::Result<()> {
    let mut arguments = env::args().skip(1);
    let directory = arguments.next().expect("ディレクトリがない");
    let style = match arguments.next().as_deref() {
        Some("pint") => Style::Pint,
        Some("per") => Style::Per,
        _ => panic!("pint か per を書く"),
    };
    let options = Options {
        style,
        tab_width: 4,
        uses_tabs: false,
    };
    let directory = Path::new(&directory);
    let (mut files, mut lines, mut touched, mut removed, mut added) = (0, 0, 0, 0, 0);
    let (mut refused, mut unstable) = (0, 0);
    let mut times = Vec::new();
    for path in php_files(directory)? {
        let name = path.strip_prefix(directory).unwrap_or(&path).display();
        if name.to_string().ends_with(".blade.php") {
            continue;
        }
        let Ok(source) = String::from_utf8(fs::read(&path)?) else {
            continue;
        };
        files += 1;
        lines += source.lines().count();
        let began = Instant::now();
        let edits = format(&source, None, options);
        times.push(began.elapsed());
        let Some(edits) = edits else {
            refused += 1;
            println!("整形しない\t{name}");
            continue;
        };
        touched += usize::from(!edits.is_empty());
        for edit in &edits {
            removed += source[edit.range.start as usize..edit.range.end as usize]
                .lines()
                .count();
            added += edit.text.lines().count();
        }
        let edited = apply(&source, &edits);
        if format(&edited, None, options).is_none_or(|edits| !edits.is_empty()) {
            unstable += 1;
            println!("もう 1 度変わる\t{name}");
        }
    }
    times.sort_unstable();
    let total: Duration = times.iter().sum();
    let percentage = 100.0 * f64::from(u32::try_from(removed).unwrap_or(u32::MAX))
        / f64::from(u32::try_from(lines).unwrap_or(u32::MAX)).max(1.0);
    eprintln!("{files} ファイル、{lines} 行。整形しない {refused}、もう 1 度変わる {unstable}");
    eprintln!("変わる: {touched} ファイル、-{removed} +{added} 行（{percentage:.2}%）");
    if let (Some(median), Some(slowest)) = (times.get(times.len() / 2), times.last()) {
        eprintln!("整形 {total:.0?}、中央値 {median:.0?}、最大 {slowest:.1?}");
    }
    Ok(())
}

fn main() -> io::Result<()> {
    // 深く入れ子になった式に備える。
    let worker = thread::Builder::new().stack_size(64 << 20).spawn(run)?;
    worker
        .join()
        .map_err(|_| io::Error::other("整形の途中で落ちた"))?
}
