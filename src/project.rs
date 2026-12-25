//! プロジェクトのファイルを読んで、索引を作る。

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::{fs, io};

use mago_allocator::LocalArena;
use rayon::Scope;
use rayon::prelude::*;

use crate::compact::Strings;
use crate::folders::Folders;
use crate::framework::snapshot::{self, is_snapshot};
use crate::index::{FileSummary, Index, summarize_with};
use crate::parse::Syntax;
use crate::stubs;

/// Laravel Idea が `vendor` に作るディレクトリ。`Request` や `Builder`、アプリのモデルと同じ名前の、中身のない
/// クラスが入っていて、本物を隠す。
const GENERATED: &str = "_laravel_idea";

/// 索引に入れるファイルの大きさの上限。構文木のメモリはソースの大きさに比例し、小さな要素が並ぶと
/// 倍率が高い（`[1],[1],…` で約 190 倍、`function f($a,$a,…)` で約 510 倍）。
///
/// 実際のコードで最も大きいのは、Composer の `autoload_static.php` などの約 1.6 MB。
const MAX_SIZE: u64 = 4 * 1024 * 1024;

/// `directory` の下の PHP のファイル。シンボリックリンクと [`GENERATED`] はたどらない。
///
/// # Errors
///
/// `directory` を読めないとき。下のディレクトリで読めないものは飛ばす。
pub fn php_files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    files(directory, is_php)
}

/// 索引に入れるファイル。[`php_files`] と、Laravel の書き出したデータベースの構造。
///
/// # Errors
///
/// [`php_files`] と同じ。
pub fn source_files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    files(directory, is_source)
}

fn files(directory: &Path, is_wanted: fn(&Path) -> bool) -> io::Result<Vec<PathBuf>> {
    let entries = fs::read_dir(directory)?;
    let found = Mutex::new(Vec::new());
    rayon::scope(|scope| collect(entries, is_wanted, scope, &found));
    let mut files = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    // 同じ名前の宣言が複数あるときに、いつも同じものを選ぶ。
    files.par_sort_unstable();
    Ok(files)
}

/// `entries` の、`is_wanted` が真のファイルを `found` に加える。下のディレクトリは、別の仕事として並列に読む。
fn collect<'scope>(
    entries: fs::ReadDir,
    is_wanted: fn(&Path) -> bool,
    scope: &Scope<'scope>,
    found: &'scope Mutex<Vec<PathBuf>>,
) {
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            if entry.file_name() != GENERATED {
                scope.spawn(move |scope| {
                    if let Ok(entries) = fs::read_dir(path) {
                        collect(entries, is_wanted, scope, found);
                    }
                });
            }
        } else if kind.is_file() && is_wanted(&path) {
            files.push(path);
        }
    }
    found
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .append(&mut files);
}

/// `folders` の下の、索引に入れるファイルすべて。フォルダーの順に並べ、重なる所のものは 1 度だけ入れる。
///
/// 読めないフォルダーは飛ばす。
#[must_use]
pub fn source_files_in(folders: &Folders) -> Vec<PathBuf> {
    merged(folders.iter().map(source_files_of))
}

/// `path` の指す、索引に入れるファイルのうち、`folders` の下のもの。ディレクトリなら、その下のすべて。
#[must_use]
pub fn source_files_under(folders: &Folders, path: &Path) -> Vec<PathBuf> {
    let found = if folders.iter().any(|folder| folder == path) {
        source_files_of(path)
    } else if folders.split(path).is_some() {
        source_files_at(path)
    } else {
        Vec::new()
    };
    // 外側のフォルダーだけを除いたときは、内側のものが残る。
    let inner = folders.iter().filter(|folder| *folder != path);
    let inner = inner.filter(|folder| folder.starts_with(path));
    merged([found].into_iter().chain(inner.map(source_files_of)))
}

fn source_files_of(folder: &Path) -> Vec<PathBuf> {
    source_files(folder).unwrap_or_else(|error| {
        eprintln!(
            "cannot open the workspace folder {}: {error}",
            folder.display()
        );
        Vec::new()
    })
}

/// 重なりを除いてつなぐ。
fn merged(lists: impl Iterator<Item = Vec<PathBuf>>) -> Vec<PathBuf> {
    let mut lists = lists.filter(|list| !list.is_empty());
    let mut all = lists.next().unwrap_or_default();
    for mut list in lists {
        let known: HashSet<&Path> = all.iter().map(PathBuf::as_path).collect();
        list.retain(|path| !known.contains(&**path));
        all.append(&mut list);
    }
    all
}

/// `path` が指す、索引に入れるファイル。ディレクトリなら、その下のすべて。なければ空。
fn source_files_at(path: &Path) -> Vec<PathBuf> {
    if path.iter().any(|name| name == GENERATED) {
        return Vec::new();
    }
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => source_files(path).unwrap_or_default(),
        Ok(found) if found.is_file() && is_source(path) => vec![path.to_owned()],
        _ => Vec::new(),
    }
}

fn is_source(path: &Path) -> bool {
    is_php(path) || is_snapshot(path)
}

fn is_php(path: &Path) -> bool {
    path.extension().is_some_and(|name| name == "php")
}

/// ソースの宣言。解析が落ちたら `None`（1 つのファイルのために、ほかを巻き込まない）。
#[must_use]
pub fn summarize_source(arena: &LocalArena, source: &[u8], syntax: Syntax) -> Option<FileSummary> {
    summarize_sharing(arena, source, syntax, &Strings::default())
}

/// ファイル `path` の内容 `source` の宣言。
#[must_use]
pub fn summarize_file(path: &Path, source: &[u8]) -> Option<FileSummary> {
    summarize_kind(&LocalArena::new(), path, source, &Strings::default())
}

/// `path` の種類に合わせて読む。
fn summarize_kind(
    arena: &LocalArena,
    path: &Path,
    source: &[u8],
    strings: &Strings,
) -> Option<FileSummary> {
    if is_snapshot(path) {
        return Some(FileSummary::of_snapshot(snapshot::read(source)));
    }
    summarize_sharing(arena, source, Syntax::of(path), strings)
}

/// [`summarize_source`] と同じ。同じ `strings` を使う要約の間で、文字列を共有する。
fn summarize_sharing(
    arena: &LocalArena,
    source: &[u8],
    syntax: Syntax,
    strings: &Strings,
) -> Option<FileSummary> {
    let summarize = || summarize_with(syntax.parse(arena, source), strings);
    catch_unwind(AssertUnwindSafe(summarize)).ok()
}

/// ファイルの内容。読めないか、[`MAX_SIZE`] を超えるなら `None`。
fn read(path: &Path) -> Option<Vec<u8>> {
    let mut source = Vec::new();
    // 読む間に増えても、上限までしか読まない。
    let file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size > MAX_SIZE {
        return None;
    }
    source.reserve_exact(usize::try_from(size).ok()? + 1);
    file.take(MAX_SIZE + 1).read_to_end(&mut source).ok()?;
    (source.len() as u64 <= MAX_SIZE).then_some(source)
}

/// ファイルを並列に読んで、宣言を集める。読めないファイルと、大きすぎるファイルは飛ばす。
///
/// `done` は、1 つ終わるごとに呼ぶ。
pub fn summarize_files(files: Vec<PathBuf>, done: impl Fn() + Sync) -> Vec<(PathBuf, FileSummary)> {
    let strings = Strings::default();
    files
        .into_par_iter()
        .map_init(LocalArena::new, |arena, path| {
            let summary =
                read(&path).and_then(|source| summarize_kind(arena, &path, &source, &strings));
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

/// `directory` の下の、索引に入れるファイルすべてと、PHP の標準の宣言の索引。
///
/// # Errors
///
/// `directory` を読めないとき。読めないファイルは飛ばす。
pub fn index_directory(directory: &Path) -> io::Result<Index> {
    Ok(index_files(source_files(directory)?, || {}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_over_the_limit_are_skipped() {
        let directory =
            std::env::temp_dir().join(format!("php-taso-lsp-size-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let limit = usize::try_from(MAX_SIZE).unwrap();
        let mut files = Vec::new();
        for (name, size) in [("kept.php", limit), ("skipped.php", limit + 1)] {
            let mut source = b"<?php class A {} //".to_vec();
            source.resize(size, b'x');
            files.push(directory.join(name));
            fs::write(directory.join(name), source).unwrap();
        }
        let found = summarize_files(files, || {});
        fs::remove_dir_all(&directory).unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|(path, _)| path.file_name().unwrap())
            .collect();
        assert_eq!(names, ["kept.php"]);
    }
}
