//! 補完と引数の案内。ソースの `<>` が、書きかけの位置。

#[path = "../annotations/mod.rs"]
#[allow(dead_code)] // 正解のコメントは使わない。
mod annotations;
mod broken;
mod docblock;
mod keywords;
mod laravel;
mod members;
mod names;
mod samples;
mod signature;
mod variables;

use std::fmt::Debug;
use std::sync::LazyLock;

use mago_allocator::LocalArena;
use php_taso_lsp::completion::{Completion, Edit, Item, ItemKind, complete};
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::parse::{Syntax, parse};
use php_taso_lsp::stubs;

/// 例ごとの食い違いを集めて、最後にまとめて失敗する。
#[derive(Default)]
pub struct Checks(Vec<String>);

impl Checks {
    pub fn equal<A: Debug + PartialEq<B>, B: Debug>(&mut self, case: &str, found: A, expected: B) {
        if found != expected {
            let failure = format!("{case}\n  答え: {found:?}\n  正解: {expected:?}");
            self.0.push(failure);
        }
    }
}

impl Drop for Checks {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
        }
    }
}

/// `<>` を除いたソースと、その位置。
pub fn split(marked: &str) -> (String, usize) {
    let offset = marked.find("<>").expect("`<>` がない");
    (marked.replacen("<>", "", 1), offset)
}

/// 標準の宣言に、`sources` を足した索引。
pub fn index(sources: &[&str]) -> Index {
    static PHP: LazyLock<Index> = LazyLock::new(|| Index::with_php(stubs::summary()));
    let mut index = PHP.clone();
    for (number, source) in sources.iter().enumerate() {
        let arena = LocalArena::new();
        let summary = summarize(parse(&arena, source.as_bytes()));
        index.set(format!("/{number}.php").into(), summary);
    }
    index
}

/// `marked` の候補。`others` は、ほかのファイル。
pub fn complete_with(marked: &str, others: &[&str]) -> (String, Completion) {
    let (source, offset) = split(marked);
    let mut sources = vec![source.as_str()];
    sources.extend(others);
    let found = complete(&index(&sources), Syntax::Php, &source, offset);
    (source, found)
}

pub fn items(marked: &str) -> Vec<Item> {
    complete_with(marked, &[]).1.items
}

pub fn labels(marked: &str) -> Vec<String> {
    items(marked).into_iter().map(|item| item.label).collect()
}

/// 種類が `kinds` の候補の名前。
pub fn of_kind(marked: &str, kinds: &[ItemKind]) -> Vec<String> {
    let items = items(marked).into_iter();
    let items = items.filter(|item| kinds.contains(&item.kind));
    items.map(|item| item.label).collect()
}

/// 名前が `label` で、完全な名前が `detail` の候補を選んだ後のソース。
pub fn accept(marked: &str, others: &[&str], label: &str, detail: Option<&str>) -> String {
    let (mut source, found) = complete_with(marked, others);
    let mut items = found.items.into_iter();
    let item = items
        .find(|item| item.label == label && item.detail.as_deref() == detail)
        .unwrap_or_else(|| panic!("{label}（{detail:?}）がない: {marked}"));
    let mut edits = vec![Edit {
        range: found.range,
        text: item.text,
    }];
    edits.extend(item.import);
    edits.sort_by_key(|edit| edit.range);
    for edit in edits.iter().rev() {
        let range = edit.range.start as usize..edit.range.end as usize;
        source.replace_range(range, &edit.text);
    }
    source
}
