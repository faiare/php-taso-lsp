// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Tests/Integration/Bridge/TolerantParser/WorseReflection/WorseClassMemberCompletorTest.php @ 8244fb37

use super::{Checks, complete_with, labels};

/// `(ソース, 候補)`。候補は、出る順に並べる。
fn check(cases: &[(&str, &[&str])]) {
    let mut checks = Checks::default();
    for (source, expected) in cases {
        checks.equal(source, labels(source), *expected);
    }
}

#[test]
fn members_of_an_object() {
    check(&[
        ("<?php class A { public $foo; } $a = new A(); $a-><>", &["foo"]),
        ("<?php class A { private $foo; protected $bar; } $a = new A(); $a-><>", &[]),
        ("<?php class A { private function foo() {} } $a = new A(); $a-><>", &[]),
        (
            "<?php class B { public $bar; } class A { /** @var B */ public $foo; }
            $a = new A(); $a->foo-><>",
            &["bar"],
        ),
        (
            "<?php class A { public function a(string $z = 'bar', $d): B {} } $a = new A(); $a-><>",
            &["a"],
        ),
        (
            "<?php class A { public $foobar; }\n$a = new A();\n$a\n    ->    <>",
            &["foobar"],
        ),
        (
            "<?php class C { public function heyho() {} }
            class A { /** @return C<A> */ public function c() {} }
            $a = new A(); $c = $a->c(); $c-><>",
            &["heyho"],
        ),
        (
            "<?php class A { public function method1() {} } $a = new A(); $a = $a->meth<>",
            &["method1"],
        ),
        (
            "<?php class B { function hello($one, $two): A {} } class A { function goodbye(): B {} }
            $a = (new A())->goodbye()->hello('one', 'two')-><>",
            &["goodbye"],
        ),
        // `->` では、静的なメソッドも呼べる。
        (
            "<?php class A { function hello() {} static function goodbye() {} static $x; }
            $a = new A(); $a-><>",
            &["hello", "goodbye"],
        ),
        // 変数の名前を書いている。
        (
            "<?php class A { public $b; } $bar = 'b'; $a = new A(); $a->$bar<>;",
            &["$bar"],
        ),
    ]);
}

#[test]
fn members_of_a_class() {
    check(&[
        (
            "<?php class A { static $foo; } $a = new A(); $a::<>",
            &["$foo", "class"],
        ),
        (
            "<?php class A { static $foo; /** @var A */ public $me; } $a = new A(); $a->me::<>",
            &["$foo", "class"],
        ),
        (
            "<?php class A { static $foobar; static $bar; } A::$f<>",
            &["$foobar"],
        ),
        (
            "<?php class A { const X = 1; const Y = 2; } A::<>",
            &["X", "Y", "class"],
        ),
        (
            "<?php class A { const X = 1; private const Y = 2; protected const Z = 3; } A::<>",
            &["X", "class"],
        ),
        (
            "<?php class A { const X = 1; private const Y = 2; protected const Z = 3;
            function f() { $a = self::<> } }",
            &["X", "Y", "Z", "class"],
        ),
        (
            "<?php class A { static function hello() {} function goodbye() {} } A::<>",
            &["hello", "class"],
        ),
        ("<?php Unknown::<>", &["class"]),
    ]);
}

#[test]
fn documented_and_inherited_members() {
    check(&[
        (
            "<?php /** @method \\A foo() */ interface I {} class A implements I {} $a = new A(); $a-><>",
            &["foo"],
        ),
        (
            "<?php /** @method static \\A foo()\n * @property int $x */ interface I {}
            class A implements I {} A::<>",
            &["foo", "class"],
        ),
        (
            "<?php trait T { private function own() {} public $t; } class P { protected function up() {} private function no() {} }
            class A extends P { use T; function f() { $this-><> } }",
            &["f", "own", "t", "up"],
        ),
        (
            "<?php class M { public function mixed() {} } /** @mixin M */ class A {} (new A)-><>",
            &["mixed"],
        ),
    ]);
}

#[test]
fn visibility_follows_the_enclosing_class() {
    check(&[
        // 別のオブジェクトでも、同じクラスなら使える。
        (
            "<?php class A { private $p; function f(A $other) { $other-><> } }",
            &["f", "p"],
        ),
        // 子クラスの `protected` は使えて、`private` は使えない。
        (
            "<?php class P { function f(C $c) { $c-><> } } class C extends P { protected $q; private $r; }",
            &["q", "f"],
        ),
        (
            "<?php class A { private $p; function f() { $g = function () { $this-><> }; } }",
            &["f", "p"],
        ),
        (
            "<?php namespace N; class A { private $p; } class B { function f(A $a) { $a-><> } }",
            &[],
        ),
    ]);
}

#[test]
fn parent_calls_reach_instance_methods_and_the_constructor() {
    check(&[(
        "<?php class P { public function __construct() {} function up() {} private function no() {} const X = 1; public $p; }
        class A extends P { function f() { parent::<> } }",
        &["up", "X", "__construct"],
    )]);
}

#[test]
fn trait_adaptations_name_traits_and_their_methods() {
    check(&[
        (
            "<?php trait Traited { private function own() {} public $p; } class A { use Traited { Traited::<> } }",
            &["own"],
        ),
        (
            "<?php trait Traited {} class A { use Traited { Traite<> } }",
            &["Traited"],
        ),
    ]);
}

#[test]
fn members_in_attributes() {
    check(&[(
        "<?php class A { const X = 1; private const Y = 2; } #[Foo(A::<>)] class B {}",
        &["X", "class"],
    )]);
}

#[test]
fn enums_have_cases_and_their_implicit_members() {
    let source = "<?php enum E: string { case One = 'a'; const Two = self::One; function f() {} } ";
    let found = labels(&format!("{source} E::<>"));
    for name in ["One", "Two", "cases", "from", "tryFrom", "class"] {
        assert!(found.iter().any(|label| label == name), "{name}: {found:?}");
    }
    assert!(!found.contains(&"f".into()));
    let found = labels(&format!("{source} E::One-><>"));
    for name in ["f", "name", "value"] {
        assert!(found.iter().any(|label| label == name), "{name}: {found:?}");
    }
    let found = labels("<?php enum E { case One; } E::One-><>");
    assert!(found.contains(&"name".into()) && !found.contains(&"value".into()));
}

#[test]
fn unions_offer_the_members_of_every_class() {
    check(&[
        (
            "<?php class A { public $a; public $x; } class B { public $b; public $x; }
            function f(A|B|null $v) { $v-><> }",
            &["a", "x", "b"],
        ),
        (
            "<?php class A { public $a; } function f(?A $v) { $v?-><> }",
            &["a"],
        ),
    ]);
}

#[test]
fn nothing_is_offered_for_an_unknown_owner() {
    let mut checks = Checks::default();
    let others = ["<?php class Other { public $name; public function save() {} }"];
    for source in [
        "<?php function f($unknown) { $unknown-><> }",
        "<?php $undefined->na<>",
        "<?php (new Gone)-><>",
        "<?php $a = 1; $a-><>",
    ] {
        checks.equal(source, complete_with(source, &others).1.items, []);
    }
}

#[test]
fn members_of_expressions_in_attributes() {
    let declared = "#[Attribute] class Mark { function __construct($m = 0) {} }
        enum E: string { case One = 'one'; } class K { public $foo; }";
    let cases: &[(&str, &[&str])] = &[
        (
            "#[Mark(self::<>)] class A { private const X = 1; }",
            &["X", "class"],
        ),
        (
            "class A { private const X = 1; #[Mark(static::<>)] function f() {} }",
            &["X", "class"],
        ),
        (
            "class P { const X = 1; } #[Mark(parent::<>)] class A extends P {}",
            &["X"],
        ),
        ("#[Mark(m: E::One->v<>)] class A {}", &["value"]),
        ("function f(#[Mark((new K)-><>)] $a) {}", &["foo"]),
    ];
    let mut checks = Checks::default();
    for (source, expected) in cases {
        let source = format!("<?php {declared} {source}");
        checks.equal(&source, labels(&source), *expected);
    }
}

#[test]
fn members_are_ordered_by_what_is_typed() {
    let declared = "class P { function renderView() {} function render() {} function rend() {} public $renderer; }
        class A extends P { function renderBlock() {} function Render2() {} function other() {}";
    let cases: &[(&str, &[&str])] = &[
        // 打っていなければ、自分のクラスから、宣言した順。
        (
            "$this-><>",
            &[
                "renderBlock",
                "Render2",
                "other",
                "f",
                "renderView",
                "render",
                "rend",
                "renderer",
            ],
        ),
        (
            "$this->rend<>",
            &[
                "rend",
                "render",
                "renderer",
                "renderView",
                "renderBlock",
                "Render2",
            ],
        ),
        (
            "$this->render<>",
            &["render", "renderer", "renderView", "renderBlock", "Render2"],
        ),
        (
            "$this->Render<>",
            &["Render2", "render", "renderer", "renderView", "renderBlock"],
        ),
    ];
    let mut checks = Checks::default();
    for (written, expected) in cases {
        let source = format!("<?php {declared} function f() {{ {written} }} }}");
        checks.equal(&source, labels(&source), *expected);
    }
    check(&[
        // 長さが同じなら、自分のクラスのものを先にする。
        (
            "<?php class P { function getA() {} } class A extends P { function getB() {} } (new A)->get<>",
            &["getB", "getA"],
        ),
        (
            "<?php class A { static function clean() {} static function cleanAll() {} } A::cl<>",
            &["clean", "class", "cleanAll"],
        ),
        (
            "<?php class A { static $long; static $b; } A::$<>",
            &["$long", "$b"],
        ),
    ]);
}
