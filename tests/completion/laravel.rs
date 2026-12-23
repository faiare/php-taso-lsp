//! Laravel の規則が効くところ。索引はサンプルのもの。

use std::path::Path;

use mago_allocator::LocalArena;
use php_taso_lsp::completion::{ItemKind, complete, signature};
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::parse::parse;
use php_taso_lsp::project::index_directory;

use super::split;

fn index() -> Index {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel");
    index_directory(&root).unwrap()
}

#[test]
fn aliases_have_the_members_of_their_class() {
    let mut index = index();
    let (source, offset) = split("<?php Route::resou<>");
    let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
    index.set("/tried.php".into(), summary);
    let items = complete(&index, &source, offset).items;
    assert!(
        items.iter().any(|item| item.label == "resource"),
        "{items:?}"
    );
}

#[test]
fn arguments_given_by_laravel_are_not_written() {
    let mut index = index();
    for call in [
        "Draft::titled(<>",
        "Draft::query()->titled(<>);",
        "Draft::with('notes')->titled(wor<>)",
    ] {
        let (source, offset) = split(&format!("<?php use App\\Models\\Draft; {call}"));
        let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
        index.set("/tried.php".into(), summary);
        let found = signature(&index, &source, offset).expect(call);
        assert_eq!(found.symbol.to_string(), "App\\Models\\Draft::scopeTitled");
        assert_eq!((found.supplied, found.active), (1, 0), "{call}");
        let items = complete(&index, &source, offset).items.into_iter();
        let names = items.filter(|item| item.kind == ItemKind::Argument);
        let names: Vec<_> = names.map(|item| item.label).collect();
        assert_eq!(names, ["words:"], "{call}");
    }
}
