// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/CodeTransform/Tests/Adapter/TolerantParser/Refactor/TolerantImportNameTest.php @ 8244fb37

//! 名前の候補と、足す `use` 文。

use php_taso_lsp::completion::ItemKind;

use super::{Checks, accept, complete_with, labels};

const KINDS: &str = "<?php namespace Kinds;
class KindClass {} abstract class KindAbstract {} final class KindFinal {}
interface KindInterface {} trait KindTrait {} enum KindEnum {}
class KindException extends \\Exception {}
#[\\Attribute(\\Attribute::TARGET_CLASS)] class KindOfClass {}
#[\\Attribute(\\Attribute::TARGET_METHOD | \\Attribute::TARGET_PROPERTY)] class KindOfMember {}
#[\\Attribute] class KindOfAll {}
function kind_function() {} const KIND_CONSTANT = 1;";

#[test]
fn only_the_fitting_kinds_are_offered() {
    let mut checks = Checks::default();
    let cases: &[(&str, &[&str])] = &[
        (
            "<?php new Kind<>",
            &[
                "Class",
                "Final",
                "OfAll",
                "OfClass",
                "Exception",
                "OfMember",
            ],
        ),
        (
            "<?php class A extends Kind<> {}",
            &[
                "Class",
                "OfAll",
                "OfClass",
                "Abstract",
                "OfMember",
                "Exception",
            ],
        ),
        ("<?php class A implements Kind<>", &["Interface"]),
        (
            "<?php class A extends B implements C, Kind<> {}",
            &["Interface"],
        ),
        ("<?php interface A extends Kind<> {}", &["Interface"]),
        ("<?php class A { use Kind<>", &["Trait"]),
        ("<?php try {} catch (Kind<>", &["Exception"]),
        ("<?php try {} catch (A | Kind<> $e) {}", &["Exception"]),
        ("<?php #[Kind<>] class A {}", &["OfAll", "OfClass"]),
        (
            "<?php class A { #[Kind<>] function f() {} }",
            &["OfAll", "OfMember"],
        ),
        ("<?php class A { #[Kind<>] const X = 1; }", &["OfAll"]),
        ("<?php function f(#[Kind<>] $a) {}", &["OfAll"]),
    ];
    for (source, expected) in cases {
        let mut expected: Vec<_> = expected.iter().map(|name| format!("Kind{name}")).collect();
        let found = complete_with(source, &[KINDS]).1.items;
        let mut found: Vec<_> = found.into_iter().map(|item| item.label).collect();
        expected.sort();
        found.sort();
        checks.equal(source, found, expected);
    }
}

#[test]
fn types_and_values_have_different_names() {
    let labels = |source| {
        let items = complete_with(source, &[KINDS]).1.items.into_iter();
        items.map(|item| item.label).collect::<Vec<_>>()
    };
    let has = |source, name: &str| labels(source).iter().any(|label| label == name);
    for source in [
        "<?php function f(Kind<>",
        "<?php function f(): Kind<>",
        "<?php function f(A|Kind<> $a) {}",
        "<?php class A { private Kind<>",
        "<?php class A { function f(): ?Kind<> }",
        "<?php $a instanceof Kind<>",
        "<?php $f = fn (Kind<>) => 1;",
    ] {
        assert!(
            has(source, "KindInterface") && has(source, "KindEnum"),
            "{source}"
        );
        assert!(
            !has(source, "KindTrait") && !has(source, "kind_function"),
            "{source}"
        );
    }
    for source in [
        "<?php Kind<>",
        "<?php $a = Kind<>",
        "<?php foo($b, Kind<>)",
        "<?php return [Kind<>",
        "<?php match (true) { Kind<>",
    ] {
        for name in ["KindClass", "KindTrait", "kind_function", "KIND_CONSTANT"] {
            assert!(has(source, name), "{source}: {name}");
        }
    }
    assert!(has("<?php function f(): vo<>", "void"));
    assert!(!has("<?php function f(vo<>", "void"));
}

#[test]
fn qualified_names_list_the_next_segment() {
    let mut checks = Checks::default();
    let others = [
        "<?php namespace App\\Models; class Post {} class User {}",
        "<?php namespace App\\Http\\Controllers; class Home {} function help() {}",
    ];
    let cases: &[(&str, &[&str])] = &[
        ("<?php new \\App\\<>", &["Http", "Models"]),
        ("<?php new \\App\\Models\\<>", &["Post", "User"]),
        ("<?php new \\App\\Models\\U<>", &["User"]),
        ("<?php namespace App; new Models\\<>", &["Post", "User"]),
        ("<?php use App\\Models; new Models\\P<>", &["Post"]),
        ("<?php use App\\<>", &["Http", "Models"]),
        ("<?php use App\\{Models\\<>}", &["Post", "User"]),
        ("<?php use App\\Models\\{Post, U<>}", &["User"]),
        ("<?php use function App\\Http\\Controllers\\<>", &["help"]),
        ("<?php use function App\\Http\\Controllers\\{<>}", &["help"]),
    ];
    for (source, expected) in cases {
        let items = complete_with(source, &others).1.items;
        let found: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        checks.equal(source, found, *expected);
        assert!(items.iter().all(|item| item.import.is_none()), "{source}");
    }
}

#[test]
fn near_and_short_names_come_first() {
    let others = [
        "<?php namespace Vendor; class Thin {} class ThingLong {} class Thing {}",
        "<?php namespace App\\Models; class ThingModel {}",
        "<?php namespace App\\Http; class ThingRequestLonger {}",
        "<?php namespace Used; class ThingImportedAndLong {}",
    ];
    let source = "<?php namespace App\\Http; use Used\\ThingImportedAndLong; new Thin<>";
    let items = complete_with(source, &others).1.items;
    let found: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(
        found,
        [
            "Thin",
            "ThingImportedAndLong",
            "ThingRequestLonger",
            "ThingModel",
            "Thing",
            "ThingLong"
        ]
    );
}

#[test]
fn long_lists_are_cut_and_marked() {
    let (_, found) = complete_with("<?php new <>", &[]);
    assert!(found.is_incomplete);
    assert!(found.items.len() < 110);
    let (_, found) = complete_with("<?php new ArrayObj<>", &[]);
    assert!(!found.is_incomplete);
}

/// `Name<>` を選んだ結果。
fn import(name: &str, marked: &str, expected: &str) {
    let (namespace, short) = name.rsplit_once('\\').unwrap_or(("", name));
    let other = format!("<?php namespace {namespace}; class {short} {{}}");
    let detail = (!namespace.is_empty()).then_some(name);
    assert_eq!(accept(marked, &[&other], short, detail), expected);
}

#[test]
fn a_use_statement_is_added() {
    let foo = "Foo\\Feline";
    import(
        foo,
        "<?php\nnew Fel<>;",
        "<?php\n\nuse Foo\\Feline;\n\nnew Feline;",
    );
    import(
        foo,
        "<?php\n\nclass X extends Fel<> {}",
        "<?php\n\nuse Foo\\Feline;\n\nclass X extends Feline {}",
    );
    import(
        foo,
        "<?php\n\nnamespace K;\n\nnew Fel<>;",
        "<?php\n\nnamespace K;\n\nuse Foo\\Feline;\n\nnew Feline;",
    );
    import(
        foo,
        "<?php\n\ndeclare(strict_types=1);\n\nnew Fel<>;",
        "<?php\n\ndeclare(strict_types=1);\n\nuse Foo\\Feline;\n\nnew Feline;",
    );
    import(
        foo,
        "<?php\r\n\r\nnew Fel<>;",
        "<?php\r\n\r\nuse Foo\\Feline;\r\n\r\nnew Feline;",
    );
}

#[test]
fn use_statements_are_kept_in_order() {
    let foo = "Foo\\Feline";
    import(
        foo,
        "<?php\n\nuse Bar;\nuse Zoo;\nuse function a;\n\nnew Fel<>;",
        "<?php\n\nuse Bar;\nuse Foo\\Feline;\nuse Zoo;\nuse function a;\n\nnew Feline;",
    );
    import(
        foo,
        "<?php\n\nuse Bar;\n\nnew Fel<>;",
        "<?php\n\nuse Bar;\nuse Foo\\Feline;\n\nnew Feline;",
    );
    import(
        foo,
        "<?php\n\nuse Bar;\nuse function a;\n\nnew Fel<>;",
        "<?php\n\nuse Bar;\nuse Foo\\Feline;\nuse function a;\n\nnew Feline;",
    );
}

#[test]
fn names_that_need_no_import() {
    let foo = "Foo\\Feline";
    for (source, expected) in [
        (
            "<?php namespace Foo; new Fel<>;",
            "<?php namespace Foo; new Feline;",
        ),
        (
            "<?php use Foo\\Feline; new Fel<>;",
            "<?php use Foo\\Feline; new Feline;",
        ),
        (
            "<?php use Foo\\{Bar, Feline}; new Fel<>;",
            "<?php use Foo\\{Bar, Feline}; new Feline;",
        ),
    ] {
        import(foo, source, expected);
    }
    // 名前空間のないファイルでは、大域のクラスはそのまま使える。
    import("Feline", "<?php new Fel<>;", "<?php new Feline;");
    import(
        "Feline",
        "<?php\n\nnamespace K;\n\nnew Fel<>;",
        "<?php\n\nnamespace K;\n\nuse Feline;\n\nnew Feline;",
    );
    // 別名で取り込んであれば、別名で書く。
    let other = "<?php namespace Foo; class Feline {}";
    let source = "<?php use Foo\\Feline as Cat; new Ca<>;";
    let found = accept(source, &[other], "Cat", Some("Foo\\Feline"));
    assert_eq!(found, "<?php use Foo\\Feline as Cat; new Cat;");
}

#[test]
fn a_taken_name_is_imported_under_another_name() {
    let foo = "Foo\\Feline";
    import(
        foo,
        "<?php\n\nuse Bar\\Feline;\n\nnew Fel<>;",
        "<?php\n\nuse Bar\\Feline;\nuse Foo\\Feline as FooFeline;\n\nnew FooFeline;",
    );
    import(
        foo,
        "<?php\n\nnamespace K;\n\nclass Feline extends Fel<> {}",
        "<?php\n\nnamespace K;\n\nuse Foo\\Feline as FooFeline;\n\nclass Feline extends FooFeline {}",
    );
    import(
        foo,
        "<?php\n\nuse Bar\\Feline;\nuse Bar\\FooFeline;\n\nnew Fel<>;",
        "<?php\n\nuse Bar\\Feline;\nuse Bar\\FooFeline;\nuse Foo\\Feline as AliasedFeline;\n\nnew AliasedFeline;",
    );
}

#[test]
fn functions_and_constants_are_imported_with_their_keyword() {
    let other = "<?php namespace Foo; function purr() {} const PURR = 1;";
    let source = "<?php\n\nnamespace K;\n\npur<>;";
    assert_eq!(
        accept(source, &[other], "purr", Some("Foo\\purr")),
        "<?php\n\nnamespace K;\n\nuse function Foo\\purr;\n\npurr;"
    );
    assert_eq!(
        accept(source, &[other], "PURR", Some("Foo\\PURR")),
        "<?php\n\nnamespace K;\n\nuse const Foo\\PURR;\n\nPURR;"
    );
    // 大域の関数は、取り込まない。
    let source = "<?php namespace K; array_ma<>;";
    assert_eq!(
        accept(source, &[], "array_map", None),
        "<?php namespace K; array_map;"
    );
    let source = "<?php namespace K; function strlen() {} strle<>;";
    assert_eq!(
        accept(source, &[], "strlen", None),
        "<?php namespace K; function strlen() {} \\strlen;"
    );
}

#[test]
fn use_statements_take_the_full_name() {
    let other = "<?php namespace Foo; class Feline {}";
    assert_eq!(
        accept("<?php use Fel<>;", &[other], "Feline", Some("Foo\\Feline")),
        "<?php use Foo\\Feline;"
    );
}

// lib/Completion/Tests/Integration/Bridge/TolerantParser/WorseReflection/WorseNamedParameterCompletorTest.php
#[test]
fn argument_names_come_first() {
    let mut checks = Checks::default();
    let class =
        "class A { function __construct(string $one) {} function bee(string $two, ...$rest) {}
        static function cee(string $three) {} } function dee(int $four) {} $a = new A('');
        #[Attribute] class T { function __construct(string $five) {} }";
    let cases: &[(&str, Option<&str>)] = &[
        ("new A(o<>", Some("one:")),
        ("$a->bee(t<>", Some("two:")),
        ("$a->bee('foo'<>", None),
        ("$a->bee($o<>", None),
        ("$a->bee(new A(o<>", Some("one:")),
        ("$a->bee($a-><>", None),
        ("A::cee(th<>", Some("three:")),
        ("A::cee(<>", Some("three:")),
        ("dee(<>", Some("four:")),
        ("dee([<>", None),
        ("dee(1 + <>", None),
        ("unknown(<>", None),
        ("#[T(<>)] class B {}", Some("five:")),
    ];
    for (source, expected) in cases {
        let items = super::items(&format!("<?php {class} {source}"));
        let mut names = items.iter().filter(|item| item.kind == ItemKind::Argument);
        checks.equal(
            source,
            names.next().map(|item| item.label.as_str()),
            *expected,
        );
        checks.equal(source, names.next(), None);
        if expected.is_some() {
            checks.equal(source, items[0].kind, ItemKind::Argument);
        }
    }
    assert!(!labels("<?php function f(...$rest) {} f(re<>").contains(&"rest:".into()));
}
