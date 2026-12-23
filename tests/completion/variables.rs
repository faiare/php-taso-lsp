// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Tests/Integration/Bridge/TolerantParser/WorseReflection/WorseLocalVariableCompletorTest.php @ 8244fb37

use php_taso_lsp::completion::ItemKind;

use super::{Checks, items};

/// 変数の名前と型。どこからでも読める配列は除く。
fn variables(marked: &str) -> Vec<String> {
    let items = items(marked).into_iter();
    let items = items.filter(|item| {
        let is_global = item.label.starts_with("$_") || item.label == "$GLOBALS";
        item.kind == ItemKind::Variable && !is_global
    });
    items
        .map(|item| match item.detail {
            Some(detail) => format!("{} {detail}", item.label),
            None => item.label,
        })
        .collect()
}

#[test]
fn variables_are_listed_from_the_latest() {
    let mut checks = Checks::default();
    let cases: &[(&str, &[&str])] = &[
        ("<?php $<>", &[]),
        ("<?php $foobar = 'hello'; $<>", &["$foobar string"]),
        (
            "<?php $barfoo = 'a'; $foobar = 'b'; $foo<>",
            &["$foobar string"],
        ),
        (
            "<?php $barfoo = 12; $foobar = 'b'; $<>",
            &["$foobar string", "$barfoo int"],
        ),
        (
            "<?php $callMe = foobar(); /** @var Barfoo $callMe */ $callMe = foobar(); $call<>",
            &["$callMe Barfoo"],
        ),
        (
            "<?php $std = new \\stdClass(); $std = $st<>",
            &["$std stdClass"],
        ),
        (
            "<?php $barfoo = 12; $foobar = 'b'; $f = function () use ($<>",
            &["$foobar string", "$barfoo int"],
        ),
        ("<?php $barfoo = 12; $f = function () { $<>", &[]),
        (
            "<?php $barfoo = 12; $f = fn (int $x) => $<>",
            &["$x int", "$barfoo int"],
        ),
        (
            "<?php class A { public $p; function f(int $x) { $this->p = 1; $<> } }",
            &["$x int", "$this A"],
        ),
        (
            "<?php class A { static function f(int $x) { $<> } }",
            &["$x int"],
        ),
        (
            "<?php foreach ([1, 2] as $key => $value) { $<> }",
            &["$value int", "$key int"],
        ),
        // 打った文字と同じ名前を先にする。
        (
            "<?php $item = 1; $items = 'b'; $itemized = 'c'; $item<>",
            &["$item int", "$itemized string", "$items string"],
        ),
        ("<?php $a = 1; echo \"text $<>\";", &["$a int"]),
        ("<?php $a = 1; echo \"text {$<>}\";", &["$a int"]),
    ];
    for (source, expected) in cases {
        checks.equal(source, variables(source), *expected);
    }
}

#[test]
fn superglobals_are_variables() {
    let labels: Vec<_> = items("<?php $_S<>").into_iter().map(|i| i.label).collect();
    assert_eq!(labels, ["$_SERVER", "$_SESSION"]);
}

#[test]
fn no_variables_where_a_name_is_declared_or_text_is_written() {
    for source in [
        "<?php  <>",
        "<?php $foo <>",
        "<?php $a = 1; Foobar::$<>",
        "<?php $a = 1; function f($<>) {}",
        "<?php $a = 1; function f(int $a, $<>",
        "<?php $a = 1; class A { public $<> }",
        "<?php $a = 1; try {} catch (Exception $<>) {}",
        "<?php $a = 1; foreach ([] as $<>) {}",
        "<?php $a = 1; echo 'text $<>';",
        "<?php $a = 1; // $<>",
        "<?php $a = 1; /* $<> */",
        "<?php $a = 1; ?> html $<>",
    ] {
        assert_eq!(variables(source), [""; 0], "{source}");
    }
}
