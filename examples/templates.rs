//! ディレクトリの下のテンプレートをすべて整形して、整形しないもの、2 度目に変わるもの、中身の変わるものと、かかった時間を
//! 出す。中身は、サーバーの確かめ方（木の比較）とは別に、空白・引用符・`/`・最後の要素の後の `,` を除いた文字で
//! 比べる。画面に出る空白は、HTML の決まりで空白をまとめた文字列（`tests/template/rendered.rs`）で比べる。
//!
//! 使い方: `cargo run --release --example templates -- <ディレクトリ>...`

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs, io};

use php_taso_lsp::formatting::template::format;
use php_taso_lsp::formatting::{Options, Style};

#[path = "../tests/template/rendered.rs"]
mod rendered;

const PINT: Options = Options {
    style: Style::Pint,
    tab_width: 4,
    uses_tabs: false,
};

fn templates(directory: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            templates(&path, found)?;
        } else if path.extension().is_some_and(|extension| extension == "php") {
            found.push(path);
        }
    }
    Ok(())
}

/// `text` の文字。`use` 文は名前の順に並べ替えるので、後ろにまとめる。
fn solid(text: &str) -> String {
    let (mut imports, lines): (Vec<&str>, Vec<&str>) =
        text.lines().partition(|line| line.starts_with("use "));
    imports.sort_unstable();
    let text = [lines, imports].concat().concat();
    let mut solid = String::with_capacity(text.len());
    let kept = text
        .chars()
        .filter(|next| !next.is_whitespace() && !"\"'/".contains(*next));
    for next in kept {
        if ")]}".contains(next) && solid.ends_with(',') {
            solid.pop();
        }
        solid.push(next);
    }
    solid
}

fn main() -> io::Result<()> {
    for directory in env::args().skip(1) {
        let mut files = Vec::new();
        templates(Path::new(&directory), &mut files)?;
        files.sort();
        let (mut bytes, mut refused, mut unstable, mut altered, mut respaced) = (0, 0, 0, 0, 0);
        let mut times: Vec<(Duration, usize)> = Vec::new();
        for path in &files {
            let Ok(source) = String::from_utf8(fs::read(path)?) else {
                continue;
            };
            bytes += source.len();
            // ほかの `.php` は、HTML に PHP を書いたものとして読む。
            let is_blade = path.to_string_lossy().ends_with(".blade.php");
            let start = Instant::now();
            let formatted = format(&source, is_blade, PINT);
            times.push((start.elapsed(), source.len()));
            let Some(formatted) = formatted else {
                refused += 1;
                println!("整形しない\t{}", path.display());
                continue;
            };
            if solid(&source) != solid(&formatted) {
                altered += 1;
                println!("中身が変わる\t{}", path.display());
            }
            if let Some(difference) = rendered::difference(&source, &formatted) {
                respaced += 1;
                println!("画面の空白が変わる\t{}\t{difference}", path.display());
            }
            if format(&formatted, is_blade, PINT).as_ref() != Some(&formatted) {
                unstable += 1;
                println!("もう 1 度変わる\t{}", path.display());
            }
        }
        times.sort_unstable();
        let total: Duration = times.iter().map(|(time, _)| time).sum();
        eprintln!(
            "{directory}: {} ファイル、{bytes} バイト。整形しない {refused}、もう 1 度変わる {unstable}、中身が変わる {altered}、画面の空白が変わる {respaced}",
            files.len()
        );
        if let (Some(median), Some(slowest)) = (times.get(times.len() / 2), times.last()) {
            eprintln!(
                "  整形 {total:.1?}、中央値 {:.0?}、最大 {:.2?}（{} バイト）",
                median.0, slowest.0, slowest.1
            );
        }
    }
    Ok(())
}
