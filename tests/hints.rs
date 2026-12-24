//! コードの間に見せる、引数の名前と戻り値の型。

use std::path::{Path, PathBuf};

use mago_allocator::LocalArena;
use php_taso_lsp::hints::{HintKind, hints};
use php_taso_lsp::index::Index;
use php_taso_lsp::parse::{Syntax, TextRange};
use php_taso_lsp::project::{index_directory, summarize_source};
use php_taso_lsp::stubs;

/// `index` に `source` を足したときの、見せるものを `‹›` で書き込んだ `source`。
fn shown_in(mut index: Index, path: &Path, source: &str) -> String {
    let syntax = Syntax::of(path);
    let summary = summarize_source(&LocalArena::new(), source.as_bytes(), syntax).unwrap();
    index.set(path.into(), summary);
    let arena = LocalArena::new();
    let whole = TextRange::at(0, source.len());
    let found = hints(syntax.parse(&arena, source.as_bytes()), &index, whole);
    let mut shown = source.to_owned();
    for hint in found.iter().rev() {
        shown.insert_str(hint.at as usize, &format!("‹{}›", hint.label));
    }
    shown
}

fn laravel() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel");
    assert!(
        root.join("vendor/autoload.php").exists(),
        "先に composer install --working-dir=tests/fixtures/laravel を実行する"
    );
    root
}

/// どのテストのソースの前にも置く宣言。
const DECLARED: &str = "<?php
function pair(int $first, bool $is_active) {}
function setActive(bool $active) {}
function wait(int $seconds) {}
function each(string $name, callable $callback, ...$rest) {}
class User { public $name; const NAME = 1; function getName(): string {} }
";

fn shown(source: &str) -> String {
    let index = Index::with_php(stubs::summary());
    let whole = format!("{DECLARED}{source}");
    let shown = shown_in(index, Path::new("/a.php"), &whole);
    let at = shown.find("getName(): string {} }\n").unwrap() + "getName(): string {} }\n".len();
    shown[at..].to_owned()
}

/// `marked` から `‹›` を除いたソースに、`marked` のとおりに見せるか。
#[track_caller]
fn check(marked: &str) {
    let mut source = String::new();
    for (at, part) in marked.split('‹').enumerate() {
        source += if at == 0 {
            part
        } else {
            part.split_once('›').unwrap().1
        };
    }
    assert_eq!(shown(&source), marked);
}

#[test]
fn arguments_are_named() {
    for marked in [
        "pair(‹first:›1, ‹is_active:›true);",
        "pair(‹first:›$a, ‹is_active:›$b->c);",
        "new DateTime(‹datetime:›'now', ‹timezone:›null);",
        "(new Log)->write(‹text:›'a', ‹level:›1); class Log { function write($text, $level): void {} }",
        "Log::write(‹text:›'a', ‹level:›1); class Log { static function write($text, $level): void {} }",
        "str_replace(‹search:›'a', ‹replace:›'b', ‹subject:›$s);",
    ] {
        check(marked);
    }
}

/// 値を書いた式が、もう同じ名前を伝えている。
#[test]
fn arguments_that_say_the_name_are_not_named() {
    for marked in [
        "pair($first, $isActive);",
        "pair($a->first, $a?->is_active);",
        "pair($a['first'], IS_ACTIVE);",
        "pair(Foo::$first, (Foo::IS_ACTIVE));",
        "each($u->getName(), ‹callback:›$f); each(name(), ‹callback:›$f);",
    ] {
        check(marked);
    }
}

#[test]
fn named_spread_and_variadic_arguments_are_not_named() {
    for marked in [
        "pair(first: 1, is_active: true);",
        "pair(‹first:›1, is_active: true);",
        "pair(...$a);",
        "pair(‹first:›1, ...$a);",
        "each(‹name:›'a', ‹callback:›'b', 2, 3);",
        // クロージャは、見れば分かる。
        "each(‹name:›'a', fn (): int => 1);",
        "each(‹name:›'a', function (): void {});",
    ] {
        check(marked);
    }
}

/// 1 つだけの引数は、呼ぶ名前から分かることが多い。数・真偽値・null だけなら、名前を出す。
#[test]
fn a_single_argument_is_named_only_when_it_is_a_bare_value() {
    for marked in [
        "wait(‹seconds:›3); wait(‹seconds:›-1); wait(‹seconds:›null);",
        "wait($x); wait(1 + 2); strlen('a');",
        "setActive(true);",
    ] {
        check(marked);
    }
}

/// 1 文字の名前は、何も伝えない。
#[test]
fn short_names_are_not_shown() {
    check("add(1, 2); function add(int $a, int $b): int {}");
}

#[test]
fn unknown_callees_are_not_guessed() {
    check("gone(1, 2); $x->pair(1, 2); $f(1, 2); Gone::pair(1, 2); new Gone(1, 2);");
}

#[test]
fn types_that_are_not_written_are_shown() {
    for marked in [
        "function f($a)‹: int› { return 1; } function g()‹: void› {}",
        "function f()‹: Generator<int>› { yield 1; }",
        "fn ()‹: int› => 1; function () use ($a)‹: Foo› { return new \\App\\Foo; };",
        "class A { function f()‹: ?string› { return rand() ? null : 'a'; } static function g()‹: A› { return new A; } }",
        "enum S { case A; function f()‹: S› { return S::A; } }",
        "function f()‹: array<string,int|string>› { return ['a' => 1, 'b' => 'c']; }",
    ] {
        check(marked);
    }
}

#[test]
fn types_that_are_written_or_unknown_are_not_shown() {
    for marked in [
        "function f(): int { return 1; } fn (): int => 1; function (): int { return 1; };",
        "/** @return int */ function f() { return 1; }",
        "class A { /** @return $this */ function f() { return $this; } abstract function g(); }",
        // 書けない。
        "class A { function __construct() {} function __destruct() {} }",
        "function f($a) { return $a; } fn ($a) => $a; function g() { return gone(); }",
        // 一部だけが分からないものも。
        "function f($a) { return [$a]; } function g($a) { return $a ? 1 : gone(); }",
        // トレイトは型にならない。
        "trait T { function f() { return $this; } }",
        "abstract class B { abstract function f(); }",
    ] {
        check(marked);
    }
}

#[test]
fn long_types_are_cut_and_kept_whole_beside() {
    let source =
        "<?php function f() { return [[new \\App\\Foo, new \\App\\Other, 1, 'a', 2.0, null]]; }";
    let arena = LocalArena::new();
    let program = Syntax::Php.parse(&arena, source.as_bytes());
    let mut index = Index::default();
    let summary = summarize_source(&arena, source.as_bytes(), Syntax::Php).unwrap();
    index.set("/a.php".into(), summary);
    let found = hints(program, &index, TextRange::at(0, source.len()));
    let [hint] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!(hint.label.chars().count(), ": ".len() + 40);
    assert!(
        hint.label.starts_with(": array<int,array<int,Foo|Other|"),
        "{}",
        hint.label
    );
    assert!(hint.label.ends_with('…'));
    let HintKind::Returned { full: Some(full) } = &hint.kind else {
        panic!("{hint:?}");
    };
    assert!(full.contains("App\\Foo|App\\Other"), "{full}");
}

#[test]
fn only_the_asked_range_is_shown() {
    let source = "<?php\nstr_replace('a', 'b', $s);\nfunction f() {}\nstr_replace('a', 'b', $s);\n";
    let index = Index::with_php(stubs::summary());
    let arena = LocalArena::new();
    let program = Syntax::Php.parse(&arena, source.as_bytes());
    let line = source.find("function").unwrap();
    let found = hints(
        program,
        &index,
        TextRange::at(line, "function f() {}".len()),
    );
    let labels: Vec<_> = found.iter().map(|hint| &*hint.label).collect();
    assert_eq!(labels, [": void"]);
}

#[test]
fn templates_have_hints_for_their_php() {
    let root = laravel();
    let source = "{{ str_replace('a', 'b', $s) }}\n@if(in_array(1, $list)) <x-gone :a=\"1\" :b=\"2\" /> @endif\n@php $f = fn () => 1; @endphp\n";
    let path = root.join("resources/views/tried.blade.php");
    let shown = shown_in(index_directory(&root).unwrap(), &path, source);
    assert_eq!(
        shown,
        "{{ str_replace(‹search:›'a', ‹replace:›'b', ‹subject:›$s) }}\n@if(in_array(‹needle:›1, ‹haystack:›$list)) <x-gone :a=\"1\" :b=\"2\" /> @endif\n@php $f = fn ()‹: int› => 1; @endphp\n"
    );
}
