//! プロジェクトのファイルを読んで、索引を作る。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::{fs, io};

use mago_allocator::LocalArena;
use rayon::prelude::*;

use crate::index::{FileSummary, Index, summarize};
use crate::parse::parse;
use crate::stubs;

/// Laravel Idea が `vendor` に作るディレクトリ。`Request` や `Builder`、アプリのモデルと同じ名前の、中身のない
/// クラスが入っていて、本物を隠す。
const GENERATED: &str = "_laravel_idea";

/// `directory` の下の PHP のファイル。シンボリックリンクと [`GENERATED`] はたどらない。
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
                if entry.file_name() != GENERATED {
                    pending.push(path);
                }
            } else if kind.is_file() && is_php(&path) {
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

/// `path` が指す PHP のファイル。ディレクトリなら、その下のすべて。なければ空。
#[must_use]
pub fn php_files_at(path: &Path) -> Vec<PathBuf> {
    if path.iter().any(|name| name == GENERATED) {
        return Vec::new();
    }
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => php_files(path).unwrap_or_default(),
        Ok(found) if found.is_file() && is_php(path) => vec![path.to_owned()],
        _ => Vec::new(),
    }
}

fn is_php(path: &Path) -> bool {
    path.extension().is_some_and(|name| name == "php")
}

/// ソースの宣言。解析が落ちたら `None`（1 つのファイルのために、ほかを巻き込まない）。
#[must_use]
pub fn summarize_source(arena: &LocalArena, source: &[u8]) -> Option<FileSummary> {
    catch_unwind(AssertUnwindSafe(|| summarize(parse(arena, source)))).ok()
}

/// ファイルを並列に読んで、宣言を集める。読めないファイルは飛ばす。
///
/// `done` は、1 つ終わるごとに呼ぶ。
pub fn summarize_files(files: Vec<PathBuf>, done: impl Fn() + Sync) -> Vec<(PathBuf, FileSummary)> {
    files
        .into_par_iter()
        .map_init(LocalArena::new, |arena, path| {
            let source = fs::read(&path);
            let summary = source
                .ok()
                .and_then(|source| summarize_source(arena, &source));
            arena.reset();
            done();
            Some((path, summary?))
        })
        .flatten()
        .collect()
}

/// `files` と、PHP の標準の宣言の索引。`done` は、1 つ終わるごとに呼ぶ。
pub fn index_files(files: Vec<PathBuf>, done: impl Fn() + Sync) -> Index {
    let mut index = Index::with_php(stubs::summary());
    for (path, summary) in summarize_files(files, done) {
        index.set(path, summary);
    }
    index
}

/// `directory` の下の PHP のファイルすべてと、PHP の標準の宣言の索引。
///
/// # Errors
///
/// `directory` を読めないとき。読めないファイルは飛ばす。
pub fn index_directory(directory: &Path) -> io::Result<Index> {
    Ok(index_files(php_files(directory)?, || {}))
}
