//! 変数の型の流れと、Phpactor から変えた規則のテスト。

use mago_allocator::LocalArena;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, analyze};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::types::Type;

struct Shown(Vec<String>);

impl Observer for Shown {
    fn call(&mut self, _: TextRange, name: &str, arguments: &[Type]) {
        if name == "show" {
            self.0.extend(arguments.iter().map(ToString::to_string));
        }
    }
}

/// `show(...)` に渡した値の型。
fn shown(source: &str) -> Vec<String> {
    let arena = LocalArena::new();
    let source = format!("<?php {source}");
    let program = parse(&arena, source.as_bytes());
    let mut index = Index::default();
    index.set("a.php".into(), summarize(program));
    let mut shown = Shown(Vec::new());
    analyze(program, &index, &mut shown);
    shown.0
}

#[track_caller]
fn check(source: &str, expected: &[&str]) {
    assert_eq!(shown(source), expected, "{source}");
}

/// Phpactor は、クロージャの中を調べた結果をメソッド全体に使い回し、外の変数を見失う。
#[test]
fn closures_do_not_affect_the_variables_around_them() {
    check(
        "class A { function run(A $outer) {
            show($outer);
            array_map(function (int $inner) use ($outer) { show($inner, $outer, $this, $gone); $outer = 1; }, []);
            show($outer, $inner);
        } }",
        &["A", "int", "A", "A", "<missing>", "A", "<missing>"],
    );
    check(
        "$a = 1; $f = fn (string $b) => show($a, $b); show($b);",
        &["1", "string", "<missing>"],
    );
}

#[test]
fn operators_follow_php() {
    check(
        "show(1 + 1.5, 1 / 2, 5 % -3, 'a' . 1);",
        &["2.5", "0.5", "2", "\"a1\""],
    );
    check(
        "$a = 1; $a += 2; show($a); $a ??= 'x'; show($a);",
        &["3", "3"],
    );
    check(
        "function f(int $a, float $b) { show($a + $b, $a . $b, $a <=> $b); }",
        &["float", "string", "int"],
    );
    check("show([] ?: 1, null ?? 2, '0' ?: 3);", &["1", "2", "3"]);
}

#[test]
fn branches_are_joined() {
    check("$a = 1; if ($x) { $a = 'b'; } show($a);", &["1|\"b\""]);
    check(
        "$a = 1; if ($x) { $a = 'b'; } else { $a = null; } show($a);",
        &["?\"b\""],
    );
    check(
        "function f(?int $a) { if ($x) { $a = 'b'; return; } show($a); }",
        &["?int"],
    );
    check(
        "$a = 1; try { $a = 'b'; } catch (E $e) { show($a, $e); $a = null; } show($a);",
        &["1|\"b\"", "E", "?\"b\""],
    );
    check(
        "switch ($x) { case 1: $a = 1; break; default: $a = 'b'; } show($a);",
        &["1|\"b\""],
    );
}

#[test]
fn values_changed_in_loops_are_not_literals() {
    check("$i = 0; while ($x) { $i++; } show($i);", &["0|int"]);
    check(
        "for ($i = 0, $s = ''; $i < 3; $i++) { $s .= 'a'; } show($s);",
        &["\"\"|string"],
    );
}

#[test]
fn arrays_keep_only_what_is_known() {
    check(
        "$a = ['x' => 1]; $a['y'] = 'b'; $a[] = null; show($a);",
        &["array{x:1,y:\"b\",0:null}"],
    );
    check(
        "['k' => $v] = ['k' => 'found', 0 => 'wrong']; show($v);",
        &["\"found\""],
    );
    check(
        "$a = ['x' => 1, 'y' => 2]; unset($a['x']); show($a);",
        &["array{y:2}"],
    );
    check(
        "show(['x' => 1, $unknown => 2]);",
        &["array<<missing>,int>"],
    );
    check(
        "show(['1' => 'a', '01' => 'b']);",
        &["array{1:\"a\",01:\"b\"}"],
    );
}

#[test]
fn names_follow_the_imports_of_their_namespace() {
    check(
        "namespace A { use X\\Y; use X\\{Z as W, function make}; show(new Y, new W\\V, new T, new \\T); }
         namespace B { show(new Y, Y::class); }",
        &["X\\Y", "X\\Z\\V", "A\\T", "T", "B\\Y", "class-string<B\\Y>"],
    );
}

#[test]
fn unfinished_code_keeps_what_comes_before_and_after() {
    check(
        "class A { function a(int $a) { show($a); if ($a) { $a-> }
         public function b(string $b) { show($b, $this); } }",
        &["int", "string", "A"],
    );
}

#[test]
fn members_are_found_through_inheritance() {
    check(
        "trait T { public int $count; function me(): static {} function user(): self {} }
         abstract class P { public ?P $next; static function make(): static {} function up(): int {} }
         class C extends P { use T; function up(): string {}
             function run() { show($this->count, $this->me(), $this->user(), parent::up(), self::make()); } }
         class D extends C {}
         show(D::make(), (new D)->user(), (new D)->next, (new D)->next?->up(), (new D)->next->next);
         show((new D)->nothing(), (new D)->nothing, $unknown->up());",
        &[
            "int", "C", "C", "int", "C", "D", "C", "?P", "?int", "?P", "<missing>", "<missing>",
            "<missing>",
        ],
    );
    check(
        "enum E: string { case A = 'a'; const B = 1; function next(): self { show($this, self::A); } }
         show(E::A, E::A->next(), E::Z, E::class);",
        &[
            "E",
            "enum(E::A)",
            "enum(E::A)",
            "E",
            "<missing>",
            "class-string<E>",
        ],
    );
}

/// Phpactor は、分からない値の計算も `int` とする。
#[test]
fn arithmetic_on_unknown_values_is_not_an_integer() {
    check(
        "function f(int $a, float $b, string $s, $x) {
            show($a * 2, $a / 2, $a ** $a, $a % 3, $b % 3, $x * 2, $x + 1, $x + $x, $s + 1); }",
        &[
            "int",
            "int|float",
            "int|float",
            "int",
            "int",
            "<missing>",
            "<missing>",
            "<missing>",
            "int|float",
        ],
    );
}

#[test]
fn constants_have_the_type_of_their_value() {
    check(
        "namespace App;
         const HOUR = 60 * 60; const LIST_ = [HOUR, 'x' => Status::Open];
         define('App\\DEBUG', false);
         if (X) { define('ROOT', 'a'); } else { define('ROOT', 1); }
         enum Status: int { case Open = 1; const DEFAULT = self::Open; }
         class A { const B = self::C . '!'; const C = 'c'; const LOOP = self::LOOP; const float F = 1;
             const int|string TYPED = 5;
             function f() { show(static::C, static::TYPED, self::TYPED, $this::C); } }
         class D extends A { const C = 2; }
         show(HOUR, LIST_, DEBUG, \\ROOT, Status::DEFAULT, A::B, D::B, D::C, A::LOOP, A::F, hour);",
        &[
            // 子クラスで別の値にできる。
            "<missing>",
            "int|string",
            "5",
            "<missing>",
            "3600",
            "array{0:3600,x:enum(App\\Status::Open)}",
            "false",
            "string|int",
            "enum(App\\Status::Open)",
            "\"c!\"",
            "\"c!\"",
            "2",
            "<missing>",
            "float",
            "<missing>",
        ],
    );
}

/// Phpactor は `value` をいつも `int|string` とする。
#[test]
fn enum_members_follow_the_backing_type() {
    check(
        "enum S: string { case A = 'a'; case B = 'b';
             static function pick(): self {} function label(): string { return $this->value; }
             function run() { show($this->value, $this->name); } }
         enum U { case A; }
         $any = $x ? S::A : S::B;
         show(S::A->value, S::A->name, U::A->value, U::A->name, S::from('a'), S::tryFrom('a'), U::from('a'));
         show(S::cases(), $any, $any->label(), $any->value, S::cases()[0]);",
        &[
            "string",
            "string",
            "string",
            "string",
            "<missing>",
            "string",
            "S",
            "?S",
            "<missing>",
            "S[]",
            "enum(S::A)|enum(S::B)",
            "string",
            "string",
            "S",
        ],
    );
}

#[test]
fn callable_values_can_be_called() {
    check(
        "class A { function __invoke(): int {} function m(self $a, int ...$n): static {} static function s(): self {} }
         class B extends A {}
         function f(?string $s = null, A $a = null): bool {}
         $b = new B;
         show($b->m(...), B::s(...), f(...), gone(...), $b->m(...)(), f(1, ?));
         show($b(), ('f')(), 'f'(), [$b, 'm'](), ['B', 's'](), 'B::s'(), [$b, 'gone'](), $gone());
         $either = $x ? fn () => 1 : fn (): string => 'a';
         show($either(), 'a' |> f(...), $b |> (fn (B $b) => $b->m()));",
        &[
            "Closure(A,int): B",
            "Closure(): A",
            "Closure(?string,?A): bool",
            "Closure",
            "B",
            "Closure",
            "int",
            "bool",
            "bool",
            "B",
            "A",
            "A",
            "<missing>",
            "<missing>",
            "int|string",
            "bool",
            "B",
        ],
    );
}

#[test]
fn closures_return_what_their_body_returns() {
    check(
        "class A { function f() {
             show(function ($a) { if ($a) { return 1; } return 'x'; }, function () { if ($x) { return 1; } });
             show(function () {}, function () { yield 1; }, function () { throw new E; });
             show(function (): Generator { yield 1; }, function () { return $gone; }, fn () => $this);
             show(static fn () => $this, static function () { return $this; });
         } }",
        &[
            "Closure(<missing>): int|string",
            "Closure(): ?int",
            "Closure(): void",
            "Closure(): Generator<1>",
            "Closure(): never",
            "Closure(): Generator<1>",
            "Closure()",
            "Closure(): A",
            "Closure()",
            "Closure()",
        ],
    );
}

/// 参照で受け取った変数は、クロージャがいつ呼ばれるかで値が変わる。Phpactor は変わらないとする。
#[test]
fn references_make_values_change_elsewhere() {
    check(
        "$found = null; $kept = 1;
         $f = function () use (&$found, &$kept, &$new) { show($found); $found = 'a'; show($found, $kept); $new = 1; };
         show($found, $kept, $new);
         $found = 1.5; show($found);",
        &["<missing>", "\"a\"", "<missing>", "?string", "1", "?int", "1.5|string"],
    );
    check(
        "$a = 1; $b = &$a; $b = 'x'; show($a, $b); $c = ['k' => 1]; $d = &$c['k']; show($c);",
        &["<missing>", "<missing>", "<missing>"],
    );
    check(
        "$items = [1, 2]; foreach ($items as &$item) { $item = 'x'; } show($items);",
        &["array<int,int|string>"],
    );
}

#[test]
fn arguments_passed_by_reference_are_assigned() {
    check(
        "function f(int $a, ?string &$out, &...$rest): void {}
         class A { static function s(array &$x) {} public ?int $p; }
         f(1, $a, $b, $c); show($a, $b);
         $c = 1; f(1, 'x', $a, $c); show($c);
         $d = ['k' => 1]; f(out: $d['k'], a: 1); show($d);
         $e = 1; A::s($e); show($e); $g = 1; f(...$g); show($g);",
        &[
            "?string",
            "<missing>",
            "<missing>",
            "array{k:?string}",
            "array",
            "1",
        ],
    );
}

#[test]
fn generators_give_what_they_yield() {
    check(
        "function plain() { yield 1; yield 'a'; }
         function keyed(): Generator { yield 'k' => 1; yield 2.5; return 'done'; }
         function outer() { yield from keyed(); yield from [true]; }
         function unknown() { yield $gone; }
         foreach (plain() as $k => $v) { show($k, $v); }
         foreach (keyed() as $k => $v) { show($k, $v); }
         function total() { $sum = yield from keyed(); show($sum); }
         show(keyed(), outer(), unknown());",
        &[
            "<missing>",
            "1|\"a\"",
            "\"k\"|int",
            "1|2.5",
            "\"done\"",
            "Generator<\"k\"|int,1|2.5,mixed,\"done\">",
            "Generator<\"k\"|int|0,1|2.5|true>",
            "Generator",
        ],
    );
}

#[test]
fn undeclared_returns_are_inferred_only_when_they_cannot_be_overridden() {
    check(
        "namespace N; use Lib\\Dep;
         function a() { return new Dep; } function b() { return a(); }
         function none() {} function loop() { return loop(); } function fail() { throw new E; }
         function wait() { while (true) { if ($x) { return 1; } } }
         class A { private function p() { return $this->q(); } private function q() { return 1; }
             function open() { return 1; } final function fixed() { return $this; }
             function run() { show($this->p(), $this->open(), $this->fixed()); } }
         final class F { static function make() { return new static; } }
         trait T { private function t() { return 1; } function u() { show($this->t()); } }
         show(b(), none(), loop(), wait(), F::make());
         function g($x) { if ($x) { $a = 1; } else { $a = 2; fail(); } show($a); }",
        &[
            "1",
            "<missing>",
            "N\\A",
            "<missing>",
            "Lib\\Dep",
            "<missing>",
            "<missing>",
            "<missing>",
            "N\\F",
            "1",
        ],
    );
}

#[test]
fn assigned_properties_keep_their_type_until_other_code_runs() {
    check(
        "class B extends A {} class A { public A|null $a; public float $f; private $u; public string $h { set => strtolower($value); }
             public array $list;
             function f() {
                 $this->a = new B; show($this->a); g(); show($this->a);
                 $this->f = 1; show($this->f);
                 $this->u = 1; show($this->u); $this->h = 'A'; show($this->h); $this->dynamic = 1; show($this->dynamic);
                 $this->u = 1; if ($x) { $this->u = 'a'; } show($this->u);
                 $this->g(); if ($x) { $this->u = 'a'; } show($this->u);
                 $this->list = []; $this->list['k'] = 1; show($this->list);
                 $this->u = 1; $f = fn () => show($this->u); show($this->u);
             } }",
        &[
            "B", "?A", "float", "1", "string", "<missing>", "1|\"a\"", "<missing>",
            "array{k:1}", "<missing>", "1",
        ],
    );
}

#[test]
fn nested_lists_and_unknown_elements() {
    check(
        "[[$a, 'k' => [, $b]], $c] = [['x', 'k' => [1, 2]], null]; list('p' => list($d)) = ['p' => [3]]; show($a, $b, $c, $d);
         foreach ([[1, ['a']], [2, ['b']]] as [$n, [$s]]) { show($n, $s); }
         foreach ([1, $gone] as $v) { show($v); }
         function f(array $a) { $a[] = 1; show($a); }",
        &[
            "\"x\"", "2", "null", "3", "1|2", "\"a\"|\"b\"", "<missing>", "array",
        ],
    );
}

#[test]
fn members_of_unions_must_agree() {
    check(
        "interface I { function id(): int; } class A implements I { function id(): int {} function s(): string {} }
         class B implements I { function id(): int {} function s(): ?int {} } class C {}
         function f(A|B|null $ab, A|C $ac, A|Gone $ag, A&I $both, A $c) {
             show($ab->id(), $ab->s(), $ac->id(), $ag->id(), $both->id(), clone $c); }
         class L implements ArrayAccess { function offsetGet(mixed $o): A {} }
         show((new L)['x'], new class extends A {}, __LINE__, $_GET);",
        &[
            "int",
            "string|null|int",
            "<missing>",
            "<missing>",
            "int",
            "A",
            "A",
            "object",
            "int",
            "array",
        ],
    );
}

/// Phpactor は、`??` の左の型が分からないときも、右の型だけとする。
#[test]
fn coalescing_unknown_values_is_unknown() {
    check(
        "function f(?int $n, $p, mixed $m) {
             show($undefined ?? 1, $p ?? 1, gone() ?? 1, $n ?? 'a', $n ?? gone(), $m ?? 1);
             $new ??= 1; $p ??= 1; show($new, $p);
             while ($n) { show($later ?? 1); $later = 'a'; }
             extract($p); show($title ?? 1);
         }",
        &[
            "1",
            "<missing>",
            "<missing>",
            "int|\"a\"",
            "<missing>",
            "mixed",
            "1",
            "<missing>",
            "<missing>",
            "<missing>",
        ],
    );
}

#[test]
fn array_keys_that_are_not_literals_keep_their_type() {
    check(
        "function f(string $k, int $i) { $a = []; $a[$k] = 1; show($a); $a[$i] = 'x'; show($a); $b = [1]; $b[] = $i; show($b); }",
        &[
            "array<string,1>",
            "array<string|int,int|string>",
            "array<int,int>",
        ],
    );
}

/// 片方の経路で分からない値を、もう片方の型だけとしない。
#[test]
fn joining_an_unknown_value_is_unknown() {
    check(
        "function f($p) { $a = 0; if ($p) { $a = $p; } show($a);
             $b = 0; foreach ($p as $v) { $b += $v; } show($b); }",
        &["<missing>", "<missing>"],
    );
}
