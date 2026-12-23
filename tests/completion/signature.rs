// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Tests/Integration/Bridge/TolerantParser/WorseReflection/WorseSignatureHelperTest.php @ 8244fb37

use php_taso_lsp::completion::signature;
use php_taso_lsp::parse::Syntax;

use super::{Checks, index, split};

const DECLARED: &str = "function hello(string $foo, int $bar) {} function hi() {}
function rest($a, ...$b) {}
class Foo { function __construct($x, $y) {} static function stat($p, $q) {} function bar($p, $q) {} }
class Child extends Foo {} class Plain {}
#[Attribute] class Mark { function __construct($m, $n) {} }
$foo = new Foo(1, 2); ";

#[test]
fn the_innermost_call_and_its_argument() {
    let mut checks = Checks::default();
    let cases: &[(&str, Option<(&str, usize)>)] = &[
        ("echo \"h<>ello\";", None),
        ("foobar(<>", None),
        ("hi(<>", Some(("hi", 0))),
        ("hello(hi(<>", Some(("hi", 0))),
        ("hello(hi(<>)", Some(("hi", 0))),
        ("hello(hi()<>)", Some(("hello", 0))),
        ("hello(new Foo(<>", Some(("Foo::__construct", 0))),
        ("hello(new Foo(<>)", Some(("Foo::__construct", 0))),
        ("new Child(1, <>)", Some(("Foo::__construct", 1))),
        ("new Plain(<>)", None),
        ("hello(<>", Some(("hello", 0))),
        ("hello('hello',<>", Some(("hello", 1))),
        ("hello('hello', $test<>", Some(("hello", 1))),
        ("hello('hello', [1, [<>]]", Some(("hello", 1))),
        ("hello(\n    'hello',\n    <>\n);", Some(("hello", 1))),
        ("hello(rest(\n    1, 2,\n    <>\n));", Some(("rest", 1))),
        ("hello('a', h<>i('good', 'by'))", Some(("hello", 1))),
        ("hello('hello, ',<>", Some(("hello", 1))),
        ("hello(bar: <>", Some(("hello", 1))),
        ("hello(bar: 1, foo: <>)", Some(("hello", 0))),
        ("Foo::stat(<>", Some(("Foo::stat", 0))),
        ("Foo::stat('hello', <>", Some(("Foo::stat", 1))),
        ("Gone::stat(<>", None),
        ("$foo->bar(1, <>", Some(("Foo::bar", 1))),
        ("$foo?->bar(1, <>);", Some(("Foo::bar", 1))),
        ("$foo->gone(<>", None),
        ("#[Mark(1, <>)] class X {}", Some(("Mark::__construct", 1))),
        ("#[Mark(n: <>)] class X {}", Some(("Mark::__construct", 1))),
        (
            "class X { #[Mark(new Foo(1, <>))] public $p; }",
            Some(("Foo::__construct", 1)),
        ),
        (
            "function g(#[Mark(new Foo(<>",
            Some(("Foo::__construct", 0)),
        ),
        (
            "class Y extends Foo { function f() { parent::bar(1, <>",
            Some(("Foo::bar", 1)),
        ),
        // クロージャの中は、外側の呼び出しの引数ではない。
        ("hello(function () { <> })", None),
        ("hello(fn () => <>)", Some(("hello", 0))),
        ("function f(<>) {}", None),
        ("hello(1)<>;", None),
    ];
    for (body, expected) in cases {
        let (source, offset) = split(&format!("<?php {DECLARED}{body}"));
        let found = signature(&index(&[&source]), Syntax::Php, &source, offset);
        let found = found.map(|found| (found.symbol.to_string(), found.active));
        let expected = expected.map(|(symbol, active)| (symbol.to_owned(), active));
        checks.equal(body, found, expected);
    }
}
