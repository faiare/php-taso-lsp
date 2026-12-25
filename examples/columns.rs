//! モデルの列を、実際のアプリの `@property`（ide-helper がデータベースから作ったもの）と比べる。
//!
//! `cargo run --release --example columns -- <ディレクトリ>...`
//!
//! `vendor` のないアプリには、サンプルの Laravel を使う。`@property` は除いてから索引に入れるので、答えはマイグレーションなどから分かるもの。`@property` が
//! 古いこともあるので、違いは正しい答えとは限らない。

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, io};

use mago_allocator::LocalArena;
use php_taso_lsp::completion::{ItemKind, complete};
use php_taso_lsp::index::summarize;
use php_taso_lsp::parse::{Syntax, parse};
use php_taso_lsp::project::{index_files, source_files};

#[derive(Default)]
struct Counts {
    models: usize,
    /// モデルでないか、表が見つからないもの。
    unknown: usize,
    /// `@property` の列と、そのうち答えたもの。
    written: usize,
    answered: usize,
    /// 答えたが、`@property` にないもの。
    extra: usize,
    /// 型も分かったものと、`@property` と違ったもの。
    typed: usize,
    different: usize,
    slowest: Duration,
}

fn main() -> io::Result<()> {
    let mut all = Counts::default();
    for directory in env::args().skip(1) {
        check(Path::new(&directory), &mut all)?;
    }
    println!(
        "列の分かるモデル {}、分からないクラス {}、@property {}、答えたもの {}、@property にないもの {}、型の分かったもの {}、型の違うもの {}、最も遅い補完 {:.2?}",
        all.models,
        all.unknown,
        all.written,
        all.answered,
        all.extra,
        all.typed,
        all.different,
        all.slowest
    );
    Ok(())
}

fn check(directory: &Path, all: &mut Counts) -> io::Result<()> {
    let vendor = directory.join("vendor");
    let mut files = source_files(directory)?;
    if !vendor.join("laravel/framework").exists() {
        let sample = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/laravel/vendor");
        files.extend(source_files(Path::new(sample))?);
    }
    let mut index = index_files(files, || {});
    let paths = index.paths();
    let paths = paths.filter(|path| path.starts_with(directory) && !path.starts_with(&vendor));
    let paths: Vec<_> = paths.map(Path::to_owned).collect();
    let mut models = Vec::new();
    for path in paths {
        let source = fs::read_to_string(&path).unwrap_or_default();
        let written: BTreeMap<_, _> = source.lines().filter_map(property).collect();
        let summary = index.file(&path).filter(|_| !written.is_empty());
        let Some(class) = summary.and_then(|summary| summary.classes.first()) else {
            continue;
        };
        models.push((class.name.to_string(), written));
        let bare: String = source
            .lines()
            .map(|line| {
                if line.contains("@property") {
                    " *\n"
                } else {
                    line
                }
                .to_owned()
                    + "\n"
            })
            .collect();
        let arena = LocalArena::new();
        index.set(path, summarize(parse(&arena, bare.as_bytes())));
    }
    for (class, written) in models {
        let source = format!("<?php (new \\{class})->;");
        let start = Instant::now();
        let found = complete(&index, Syntax::Php, &source, source.len() - 1);
        all.slowest = all.slowest.max(start.elapsed());
        let items = found.items.into_iter();
        let answers: BTreeMap<_, _> = items
            .filter(|item| item.kind == ItemKind::Property && item.symbol.is_none())
            .map(|item| (item.label, item.detail))
            .collect();
        if !written.keys().any(|name| answers.contains_key(name)) {
            println!("{class}: 列が分からない（@property {}）", written.len());
            all.unknown += 1;
            continue;
        }
        all.models += 1;
        all.written += written.len();
        for (name, r#type) in &written {
            let Some(answer) = answers.get(name) else {
                println!("{class}::{name}: 答えない（@property {type}）");
                continue;
            };
            all.answered += 1;
            if let Some(answer) = answer {
                all.typed += 1;
                if !agrees(answer, r#type) {
                    all.different += 1;
                    println!("{class}::{name}: {answer}（@property {type}）");
                }
            }
        }
        for name in answers.keys().filter(|name| !written.contains_key(*name)) {
            all.extra += 1;
            println!("{class}::{name}: @property にない");
        }
    }
    Ok(())
}

/// ` * @property int|null $age` の、名前と型。関係などの `@property-read` は除く。
fn property(line: &str) -> Option<(String, String)> {
    let mut words = line.split_once("@property ")?.1.split_whitespace();
    let r#type = words.next()?;
    let name = words.next()?.strip_prefix('$')?;
    Some((name.to_owned(), r#type.to_owned()))
}

/// null を除いて、同じ型を含むか。日時のクラスと配列の要素は区別しない。
fn agrees(answer: &str, written: &str) -> bool {
    let kinds = |text: &str| {
        let text = text.replace('?', "").to_lowercase();
        let kinds = text.split('|').filter(|kind| *kind != "null").map(|kind| {
            let kind = kind.rsplit('\\').next().unwrap_or(kind);
            match kind {
                "integer" => "int",
                "boolean" => "bool",
                kind if kind.starts_with("carbon") => "carbon",
                kind if kind.starts_with("array") => "array",
                kind if kind.starts_with("collection") => "collection",
                kind => kind,
            }
            .to_owned()
        });
        kinds.collect::<Vec<_>>()
    };
    let written = kinds(written);
    written.iter().any(|kind| kind == "mixed") || kinds(answer).iter().any(|k| written.contains(k))
}
