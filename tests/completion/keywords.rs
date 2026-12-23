// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Tests/Integration/Bridge/TolerantParser/WorseReflection/KeywordCompletorTest.php @ 8244fb37

use php_taso_lsp::completion::ItemKind;

use super::{Checks, labels, of_kind};

fn keywords(marked: &str) -> Vec<String> {
    of_kind(marked, &[ItemKind::Keyword])
}

#[test]
fn exactly_the_keywords_that_fit() {
    let mut checks = Checks::default();
    let cases: &[(&str, &[&str])] = &[
        ("<?php class A { p<>", &["public", "protected", "private"]),
        ("<?php class A { private func<>", &["function"]),
        ("<?php class A { private c<>", &["const", "callable"]),
        ("<?php class A { public p<>", &["parent"]),
        ("<?php class A <>", &["extends", "implements"]),
        ("<?php class A impl<>", &["implements"]),
        ("<?php class A extends B <>", &["implements"]),
        ("<?php interface A <>", &["extends"]),
        ("<?php enum A <>", &["implements"]),
        ("<?php enum A: <>", &["string", "int"]),
        ("<?php cl<>", &["class", "clone"]),
        (
            "<?php class F { function fo() {} } cl<>",
            &["class", "clone"],
        ),
        ("<?php abstract <>", &["final", "readonly", "class"]),
        ("<?php if ($this i<>", &["instanceof"]),
        (
            "<?php class A { function f() { if ($this i<>} }",
            &["instanceof"],
        ),
        ("<?php while ($node->getParent() i<>", &["instanceof"]),
        ("<?php foreach ($a <>) {}", &["as", "instanceof"]),
        ("<?php $f = function () <>", &["use"]),
        (
            "<?php class A { function __construct(pr<>",
            &["private", "protected"],
        ),
        ("<?php class A { function f(pr<>", &[]),
        ("<?php use A\\B <>", &["as"]),
        ("<?php class A { public $x { <> } }", &["get", "set"]),
        ("<?php while (inst<>", &[]),
        ("<?php $a->cl<>", &[]),
        ("<?php ca<>", &[]),
        ("<?php switch ($a) { ca<>", &["case"]),
        ("<?php enum E { ca<>", &["case"]),
        ("<?php bre<>", &[]),
        ("<?php foreach ($a as $b) { if ($b) bre<>", &["break"]),
        ("<?php foreach ($a as $b) { $f = function () { bre<>", &[]),
        ("<?php el<>", &[]),
        ("<?php if ($a) { } el<>", &["else", "elseif"]),
        ("<?php if ($a): foo(); el<>", &["else", "elseif"]),
        ("<?php try { } ca<>", &["catch"]),
        (
            "<?php try { } catch (E $e) { } fin<>",
            &["final", "finally"],
        ),
    ];
    for (source, expected) in cases {
        checks.equal(source, keywords(source), *expected);
    }
}

#[test]
fn magic_methods_are_offered_as_method_names() {
    for source in [
        "<?php class A { public function __c<>",
        "<?php class A extends B implements C {    public function __c<> }",
    ] {
        let expected = ["__construct", "__call", "__callStatic", "__clone"];
        assert_eq!(labels(source), expected);
    }
}

#[test]
fn nothing_where_a_new_name_is_written() {
    for source in [
        "<?php function <>",
        "<?php class <>",
        "<?php class A { public function x($a <>)",
        "<?php class A { const <>",
        "<?php namespace <>",
        "<?ph<>",
        "<?php <<<F<>",
        "text <>",
        "<?php $a = 'cl<>';",
        "<?php // cl<>",
        "<?php $a = 12<>",
    ] {
        assert_eq!(labels(source), [""; 0], "{source}");
    }
}
