// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Tests/Integration/Bridge/TolerantParser/WorseReflection/DocblockCompletorTest.php @ 8244fb37

use super::{Checks, accept, complete_with};

const OTHER: &str = "<?php class Aardvark {}";

fn labels(marked: &str) -> Vec<String> {
    let items = complete_with(marked, &[OTHER]).1.items.into_iter();
    items.map(|item| item.label).collect()
}

#[test]
fn tags_types_and_parameters() {
    let mut checks = Checks::default();
    let cases: &[(&str, &[&str])] = &[
        ("<?php /** @para<> */", &["@param"]),
        ("<?php /**\n * @para<> */", &["@param"]),
        ("<?php /**\n   *    @para<> */", &["@param"]),
        ("<?php /**\n * @para<>", &["@param"]),
        ("<?php /** @param Aard<> */", &["Aardvark"]),
        ("<?php /** @param Zedd<> */", &[]),
        ("<?php /** @var Aard<> */", &["Aardvark"]),
        ("<?php /** @throws Aard<> */", &["Aardvark"]),
        ("<?php /** @param int|Aard<> */", &["Aardvark"]),
        ("<?php /** @param array<int, Aard<> */", &["Aardvark"]),
        ("<?php /** @param array<int, Aard<>> $a */", &["Aardvark"]),
        ("<?php /** @return ?Aard<> */", &["Aardvark"]),
        ("<?php /** @property Aard<> */ class A {}", &["Aardvark"]),
        (
            "<?php /** @param Foo $a<> */ function bar($aardvark, $foo)",
            &["$aardvark"],
        ),
        (
            "<?php /** @param Foo <> */ function bar($aardvark, $foo) {}",
            &["$aardvark", "$foo"],
        ),
        (
            "<?php class A {\n/**\n * @param string $s<>\n */\nprivate function f(string $search): string\n}",
            &["$search"],
        ),
        (
            "<?php /** @param Foo $<> */ #[A($no)] function bar(int $a = f($x), $b) { $c; }",
            &["$a", "$b"],
        ),
        (
            "<?php /** @var Foobar $a<> */ function bar($aardvark, $foo)",
            &[],
        ),
        ("<?php /** Aard<> */", &[]),
        ("<?php /** @param Foo $a the Aard<> */", &[]),
        ("<?php /** @deprecated Aard<> */", &[]),
        ("<?php /* @param Aard<> */", &[]),
        ("<?php // @param Aard<>", &[]),
    ];
    for (source, expected) in cases {
        checks.equal(source, labels(source), *expected);
    }
    assert!(labels("<?php /** @<> */").len() > 10);
}

#[test]
fn documented_classes_are_imported() {
    let other = "<?php namespace Foo; class Feline {}";
    assert_eq!(
        accept(
            "<?php\n\n/** @var Fel<> */\n$a;",
            &[other],
            "Feline",
            Some("Foo\\Feline")
        ),
        "<?php\n\nuse Foo\\Feline;\n\n/** @var Feline */\n$a;"
    );
}
