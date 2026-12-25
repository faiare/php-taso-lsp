//! ファイルを移して、参照の書き換えをディスクに行う。変えなかったものと、かかった時間を出す。
//!
//! 使い方: `cargo run --release --example moved -- <プロジェクト> <前のパス> <後のパス> [<前> <後>]...`
//! 前と後のパスは、プロジェクトからの相対パス。`--dry-run` を先頭に付けると、何も書かない。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use std::{env, fs, io};

use php_taso_lsp::folders::Folders;
use php_taso_lsp::locale::Locale;
use php_taso_lsp::project::index_directory;
use php_taso_lsp::references::Project;
use php_taso_lsp::rename::moved;

fn main() -> io::Result<()> {
    let mut arguments: Vec<String> = env::args().skip(1).collect();
    let writes = arguments.first().is_none_or(|first| first != "--dry-run");
    if !writes {
        arguments.remove(0);
    }
    let Some((root, paths)) = arguments.split_first() else {
        return Err(io::Error::other("プロジェクトを指定する"));
    };
    let root = Path::new(root);
    let (pairs, []) = paths.as_chunks() else {
        return Err(io::Error::other("前と後のパスを組で指定する"));
    };
    let moves: Vec<(PathBuf, PathBuf)> = pairs
        .iter()
        .map(|[from, to]| (root.join(from), root.join(to)))
        .collect();
    let index = index_directory(root)?;
    let project = Project {
        index: &index,
        folders: &Folders::new([root]),
        read: &|path| fs::read(path).ok(),
        cancelled: &AtomicBool::new(false),
    };
    let start = Instant::now();
    let result = moved(&project, &moves).map_err(io::Error::other)?;
    let taken = start.elapsed();
    let mut files: BTreeMap<&Path, Vec<_>> = BTreeMap::new();
    for (place, text) in &result.edits {
        files
            .entry(&place.path)
            .or_default()
            .push((place.range, text));
    }
    println!(
        "編集 {} か所（{} ファイル）、不明 {}、索引の外 {}、{:.1} ms",
        result.edits.len(),
        files.len(),
        result.maybe.len(),
        result.remaining.len(),
        taken.as_secs_f64() * 1e3
    );
    for (path, kept) in &result.kept {
        println!(
            "変えない: {}: {}",
            path.display(),
            kept.text(Locale::Japanese)
        );
    }
    for place in result.maybe.iter().chain(&result.remaining) {
        let source = fs::read(&place.path)?;
        let line = source[..place.range.start as usize]
            .split(|byte| *byte == b'\n')
            .count();
        println!("不明: {}:{line}", place.path.display());
    }
    if !writes {
        return Ok(());
    }
    for (path, edits) in files {
        let mut source = fs::read(path)?;
        for (range, text) in edits.into_iter().rev() {
            source.splice(range.start as usize..range.end as usize, text.bytes());
        }
        fs::write(path, source)?;
    }
    for (from, to) in &moves {
        fs::create_dir_all(to.parent().unwrap_or(root))?;
        fs::rename(from, to)?;
    }
    Ok(())
}
