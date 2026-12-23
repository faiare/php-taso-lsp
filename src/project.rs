//! プロジェクトのファイルを読んで、索引を作る。

use std::path::{Path, PathBuf};
use std::{fs, io};

use mago_allocator::LocalArena;
use rayon::prelude::*;

use crate::index::{FileSummary, Index, summarize};
use crate::parse::parse;
use crate::stubs;

/// `directory` の下の PHP のファイル。シンボリックリンクはたどらない。
///
/// # Errors
///
/// `directory` を読めないとき。下のディレクトリで読めないものは飛ばす。
pub fn php_files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = Vec::new();
    let mut entries = fs::read_dir(directory)?;
    loop {
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() && path.extension().is_some_and(|name| name == "php") {
                files.push(path);
            }
        }
        entries = loop {
            let Some(directory) = pending.pop() else {
                // 同じ名前の宣言が複数あるときに、いつも同じものを選ぶ。
                files.sort();
                return Ok(files);
            };
            if let Ok(entries) = fs::read_dir(directory) {
                break entries;
            }
        };
    }
}

/// `directory` の下の PHP のファイルすべてと、PHP の標準の宣言の索引。
///
/// # Errors
///
/// `directory` を読めないとき。読めないファイルは飛ばす。
pub fn index_directory(directory: &Path) -> io::Result<Index> {
    let summaries: Vec<(PathBuf, FileSummary)> = php_files(directory)?
        .into_par_iter()
        .map_init(LocalArena::new, |arena, path| {
            let source = fs::read(&path).ok()?;
            let summary = summarize(parse(arena, &source));
            arena.reset();
            Some((path, summary))
        })
        .flatten()
        .collect();
    let mut index = Index::with_php(stubs::summary());
    for (path, summary) in summaries {
        index.set(path, summary);
    }
    Ok(index)
}
