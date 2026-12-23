//! 書きかけの入力。

use super::{Checks, labels};

const CLASS: &str = "<?php
class Foo {
    public int $count;
    public function bar(): Foo {}
    private function secret() {}
    public function test(Foo $foo, array $list) {
        BODY
    }
    public function after() {}
}
";

/// メソッドの中に `body` を書いたときの候補。
fn inside(body: &str) -> Vec<String> {
    labels(&CLASS.replace("BODY", body))
}

const ALL: [&str; 5] = ["bar", "secret", "test", "after", "count"];

#[test]
fn members_after_an_arrow_whatever_follows() {
    let mut checks = Checks::default();
    for body in [
        "$foo-><>",
        "$foo-><>\n        $bar = 1;",
        "$foo-><>\n        bar();",
        "$foo-><>\n        $this->bar();",
        "$foo-><>\n        if ($foo) { return; }",
        "$foo-><>\n        return $foo;",
        "$foo-><>\n        foreach ($list as $item) {}",
        "$this-><>",
        "$this->bar()-><>",
        "$foo->bar()\n            -><>\n        $x = 1;",
        "$x = $foo-><>",
        "return $foo-><>",
        "if ($foo-><>",
        "if ($foo-><>)",
        "if ($foo-><>) {",
        "if ($foo) { $foo-><>",
        "if ($list) {\n $foo-><>\n }",
        "bar($foo-><>",
        "bar(1, $foo-><>, 2);",
        "bar([$foo-><>",
        "$x = ['a' => $foo-><>",
        "$x = $list[$foo-><>",
        "while ($foo-><>",
        "for ($i = 0; $i < $foo-><>",
        "foreach ($foo-><>",
        "foreach ($foo-><>) {}",
        "foreach ($foo-><> as $x) {}",
        "match ($foo-><>",
        "$x = match (true) { $foo-><>",
        "$x = match (true) { true => $foo-><>",
        "$f = fn () => $foo-><>",
        "$f = function () use ($foo) { $foo-><>",
        "$foo?-><>",
        "echo \"a {$foo-><>}\";",
        "echo \"a $foo-><>\";",
        "switch ($foo-><>",
        "try { $foo-><>",
        "do { $foo-><>",
        "$foo-><>;",
        "$foo-><>()",
        "$foo-><>->bar();",
        "$foo-><> = 1;",
    ] {
        let mut found = inside(body);
        found.sort();
        let mut expected = ALL;
        expected.sort_unstable();
        checks.equal(body, found, expected);
    }
}

#[test]
fn static_members_whatever_follows() {
    let mut checks = Checks::default();
    for body in [
        "Foo::<>",
        "Foo::<>\n        $bar = 1;",
        "Foo::<>\n        bar();",
        "self::<>\n        return 1;",
        "static::<>",
        "if (Foo::<>",
        "bar(Foo::<>",
        "[Foo::<>",
    ] {
        checks.equal(body, inside(body), ["class"]);
    }
}

#[test]
fn variables_whatever_follows() {
    for body in [
        "$<>",
        "$<>\n        $bar = 1;",
        "bar($<>",
        "bar($foo, $<>)",
        "if ($<>",
        "if ($<>) {}",
        "foreach ($<>",
        "foreach ($<>) {}",
        "foreach ($<> as $x) {}",
        "return $<>",
        "$x = [$<>",
        "$x = $list[$<>",
        "$f = function () use ($<>",
        "$f = function () use ($<>) {}",
        "match ($<>",
    ] {
        let found = inside(body);
        for name in ["$foo", "$list"] {
            assert!(
                found.iter().any(|label| label == name),
                "{body}: {name}: {found:?}"
            );
        }
    }
}

#[test]
fn an_unclosed_method_does_not_hide_the_next_member() {
    let source = "<?php class Foo { function a() { if ($x) { foo(  public function b() {} pri<> }";
    assert_eq!(labels(source), ["private"]);
    let source = "<?php class Foo { private $p; function a() { if ($x) {  public function b() { $this-><> } }";
    let found = labels(source);
    assert!(found.contains(&"p".into()), "{found:?}");
}

#[test]
fn any_position_of_a_broken_source_is_answered() {
    let source = CLASS.replace(
        "BODY",
        "$x = \"é {$foo->bar(}\"; [($foo-> <<<T\n $a\n T; #[A( match { } ) => 'x",
    );
    let index = super::index(&[&source]);
    for offset in 0..=source.len() + 1 {
        let found = php_taso_lsp::completion::complete(
            &index,
            php_taso_lsp::parse::Syntax::Php,
            &source,
            offset,
        );
        let end = found.range.end as usize;
        assert!(found.items.is_empty() || end == offset, "{offset}");
        let _ = php_taso_lsp::completion::signature(
            &index,
            php_taso_lsp::parse::Syntax::Php,
            &source,
            offset,
        );
    }
}
