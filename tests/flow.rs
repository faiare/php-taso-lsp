//! 変数の型の流れと、Phpactor から変えた規則のテスト。

use mago_allocator::LocalArena;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, Symbol, analyze};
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
    check("$i = 0; while ($x) { $i++; } show($i);", &["int"]);
    check(
        "for ($i = 0, $s = ''; $i < 3; $i++) { $s .= 'a'; } show($s);",
        &["string"],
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

/// 期待は PHP の決まり。null は `""`、真偽値と小数は整数のキーになる。
#[test]
fn array_keys_become_what_php_stores() {
    check(
        "function f(?string $a, ?int $b, bool $c, float $d) {
            $x = []; $x[$a] = 1; show($x); $x[$c] = 1; show($x);
            show([$b => 1], [$d => 1]); }",
        &[
            "array<string,1>",
            "array<string|int,int>",
            "array<int|string,int>",
            "array<int,int>",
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

const CLASSES: &str = "interface I {} class A { public ?B $b; function ok(): bool {} } class B extends A implements I {} class C {}";

#[track_caller]
fn check_classes(source: &str, expected: &[&str]) {
    check(&format!("{CLASSES} {source}"), expected);
}

#[test]
fn conditions_narrow_both_branches() {
    check_classes(
        "function f(A|C|null $a) {
            if ($a instanceof B) { show($a); } elseif ($a === null) { show($a); } else { show($a); }
            show($a);
        }",
        &["B", "null", "A|C", "A|C|null"],
    );
    check(
        "function f(int|string|null $a, mixed $b) {
            if (is_string($a)) { show($a); } else { show($a); }
            if (!is_array($b)) { return; }
            show($a, $b);
        }",
        &["string", "?int", "int|string|null", "array"],
    );
    check(
        "function f(string|false $a) { if ($a === false) { show($a); return; } show($a); }",
        &["false", "string"],
    );
    check(
        "function f(string|false|null $a) { if ($a == null) { show($a); return; } show($a); }",
        &["string|false|null", "string"],
    );
}

#[test]
fn every_kind_of_condition_narrows() {
    check_classes(
        "function f(?A $a, ?A $b, ?A $c, ?A $d) {
            show($a ? $a : null, $a ?: 1, $a && show($a), $a === null || show($a));
            show(match (true) { $a === null => show($a), default => show($a) });
            while ($a === null) { show($a); $a = new A; }
            assert($b !== null);
            show($b);
            if (!isset($c->b)) { return; }
            show($c);
            if (empty($d)) { return; }
            show($d);
        }",
        &[
            "A",
            "A",
            "?A",
            "A|1",
            "bool",
            "bool",
            "null",
            "A",
            "<missing>",
            "null",
            "A",
            "A",
            "A",
        ],
    );
    check_classes(
        "function f(?A $a, ?A $b) {
            $a !== null || throw new E;
            $b === null and exit;
            show($a, $b);
            if (($c = $a->b) === null) { return; }
            show($c);
        }",
        &["A", "A", "B"],
    );
}

#[test]
fn only_conditions_that_must_hold_are_used() {
    check_classes(
        "function f(A|C $a, bool $x) {
            if ($a instanceof A && $x) { return; }
            show($a);
            if ($a instanceof A || $x) { show($a); }
        }",
        &["C|A", "A|C"],
    );
    // 右辺がオブジェクトや数の範囲なら、等しくなくても型は除けない。
    check_classes(
        "function f(A|C $a, A $b, int $c, string $d) {
            if ($a !== $b) { show($a); }
            if ($a !== new A) { show($a); }
            if ($c !== 1) { show($c); }
            if (!is_numeric($d)) { show($d); }
        }",
        &["A|C", "A|C", "int", "string"],
    );
    // 真とみなされる値でも、`true` とは限らない。
    check_classes(
        "function f(?A $a) { match (true) { $a => 1, default => show($a) }; }",
        &["?A"],
    );
    // 標準の関数と同じ名前の、別の関数。
    check(
        "namespace N; function is_string($a) {} function f(?int $a) { if (is_string($a)) { show($a); } }",
        &["?int"],
    );
}

/// 宣言と食い違う条件の中は、実行されないとは限らない（誤った宣言や、ループの 2 周目）。
#[test]
fn impossible_types_are_not_answered() {
    check_classes(
        "function f(A $a, array $list) {
            if ($a) { show($a); } else { show($a); }
            show($a);
            if (!$a instanceof A) { show($a); }
            if (is_array($a)) { show($a); }
            $last = null;
            foreach ($list as $item) {
                if ($last !== null) { show($last); }
                $last = new C;
            }
            show($last);
        }",
        &[
            "A",
            "<missing>",
            "A",
            "<missing>",
            "array",
            "<missing>",
            "?C",
        ],
    );
    check_classes(
        "function f(A $a) { if ($a instanceof A || $a instanceof C) { show($a); } }",
        &["A"],
    );
}

#[test]
fn leaving_a_loop_keeps_its_variables() {
    check(
        "$a = null; foreach ($x as $y) { if ($y) { $a = 'b'; break; } } show($a);",
        &["?\"b\""],
    );
    check(
        "$a = null; foreach ($x as $y) { switch ($y) { case 1: $a = 1; continue 2; default: $a = 'c'; break 2; } $a = 2; } show($a);",
        &["null|1|\"c\""],
    );
    check(
        "function f($x) { switch ($x) { case 1: $a = 1; break; default: return; } show($a); }",
        &["1"],
    );
}

#[test]
fn narrowed_objects_keep_their_members() {
    check_classes(
        "interface J { function j(): int; }
         function f(A $a, $u) {
             if ($a instanceof J) { show($a, $a->ok(), $a->j()); }
             if (!$a instanceof I) { $a = new B; }
             show($a);
             if ($u instanceof A) {}
             show($u);
         }",
        // `A&I` か `B` のどちらか。`B` は `A&I` でもある。
        &["A&J", "bool", "int", "A&I", "<missing>"],
    );
    check(
        "function make(string $a): Unknown {}
         function f(Other $a) { if (!$a instanceof Unknown) { $a = make($a); } show($a); }",
        &["Unknown"],
    );
}

#[test]
fn narrowed_properties_last_until_other_code_runs() {
    check_classes(
        "class P { private ?A $a; function f() {
            if (!$this->a instanceof B) { return; }
            show($this->a);
            $this->g();
            show($this->a);
            if ($this->a === null) { $this->a = new B; }
            show($this->a);
            if ($this->a === null) { return; }
            show($this->a);
            foreach ([1] as $x) { show($this->a); $this->g(); }
            assert($this->a !== null);
            show($this->a, fn () => show($this->a));
        } function g() {} }",
        // 代入した `B` も覚えるので、null のときに代入した後は `A`。
        &["B", "?A", "A", "A", "?A", "?A", "A", "Closure()"],
    );
}

/// メソッドを指す名前ごとに、宣言したクラス。
struct Methods(Vec<Option<String>>);

impl Observer for Methods {
    fn reference(&mut self, _: TextRange, symbol: Option<&Symbol>) {
        match symbol {
            Some(Symbol::Method { class, .. }) => self.0.push(Some(class.to_string())),
            Some(_) => {}
            None => self.0.push(None),
        }
    }
}

/// 合併型のメンバーは、全員が同じ宣言に行き着くときだけ、指すものを答える。戻り値は、それぞれの
/// `static` にしてから合わせる。
#[test]
fn members_of_a_union_point_to_one_declaration() {
    let answer = |body: &str| {
        let source = format!(
            "class Base {{ function same(): static {{}} function own(): int {{}} }}
             class Left extends Base {{ function own(): string {{}} function only(): int {{}} }}
             class Right extends Base {{}}
             function f(Left|Right $a, Left|Right|null $b, Left|Gone $c, Left|string $d) {{ {body}; }}"
        );
        let arena = LocalArena::new();
        let source = format!("<?php {source}");
        let program = parse(&arena, source.as_bytes());
        let mut index = Index::default();
        index.set("a.php".into(), summarize(program));
        let mut methods = Methods(Vec::new());
        analyze(program, &index, &mut methods);
        methods.0.pop().flatten()
    };
    let base = Some("Base".to_owned());
    assert_eq!(answer("$a->same()"), base);
    assert_eq!(answer("$b->same()"), base);
    assert_eq!(answer("$a->own()"), None);
    assert_eq!(answer("$a->only()"), None);
    assert_eq!(answer("$c->same()"), None);
    assert_eq!(answer("$d->same()"), None);
    check(
        "class Base { function same(): static {} function own(): int {} }
         class Left extends Base { function own(): string {} function only(): int {} }
         class Right extends Base {}
         function f(Left|Right $a, Left|Right|null $b, Left|Gone $c, Left|string $d) {
             show($a->same(), $b->same(), $a->own(), $a->only(), $c->same(), $d->same()); }",
        &[
            "Left|Right",
            "Left|Right",
            "string|int",
            "<missing>",
            "<missing>",
            "<missing>",
        ],
    );
}

#[test]
fn conditions_do_not_narrow_what_changes_elsewhere() {
    check(
        "class A { private ?int $n; private ?int $m; function f(A $other) {
            $this->n = 1; $this->m = 2; show($this->n);
            $other->n = null; show($this->n);
            if ($this->n !== null) { $r = &$this->n; $r = null; show($this->n); }
        } }
        function g(?int $x) { $f = function () use (&$x) { $x = null; };
            if ($x !== null) { $f(); show($x); } }
        final class B { function s($x) { switch ($x) { case 1: return 1; default: return 'a'; } } }
        show((new B)->s(0));",
        &["1", "?int", "?int", "?int", "1|\"a\""],
    );
}

#[test]
fn docblocks_refine_the_declared_types() {
    check(
        "/** @return A[] */ function f(): array {}
        /** @return int */ function wrong(): string {}
        /** @return A */ function lost(): ?A {}
        class A {}
        show(f(), wrong(), lost());",
        &["A[]", "string", "?A"],
    );
    check(
        "class A {
            /** @var array<string, B> */ private array $all;
            /** @var int */ public string $wrong;
            /** @param B[] $list
              * @param B ...$rest */
            function __construct(public array $list, $rest) { show($list, $rest, $this->list, $this->all, $this->wrong); }
        }
        class B {}",
        &["B[]", "B", "B[]", "array<string,B>", "string"],
    );
    check(
        "/** @param int ...$rest */ function f(...$rest) { show($rest); }",
        &["int[]"],
    );
}

/// 静的解析のためのタグは、同じ宣言の普通のタグより詳しい。
#[test]
fn specific_tags_come_first() {
    check(
        "/** @return mixed
          * @phpstan-return int */
        function f() {}
        show(f());",
        &["int"],
    );
}

/// 型宣言は PHP が守らせるので、関係のないクラスを書いた docblock は古いか誤り。
#[test]
fn docblocks_naming_unrelated_classes_are_ignored() {
    let classes = "class A {} class B {} interface I {} class C extends A implements I {}
        class Far extends Gone {}";
    check(
        &format!(
            "{classes}
            class T {{
                /** @var B */ public A $p;
                /** @param B $a
                  * @param B|null $b
                  * @param I $c
                  * @return B */
                function m(A $a, ?A $b, C $c, A $d = null): A {{ show($a, $b, $c, $d); }}
                /** @param B $made */ function __construct(public A $made) {{}}
            }}
            /** @param B $a
              * @return B */
            function f(A $a): A {{ show($a); }}
            show((new T)->p, (new T)->m(), (new T)->made, f());"
        ),
        &["A", "?A", "C", "?A", "A", "A", "A", "A", "A"],
    );
    // 詳しくするものと、継承を確かめられないものは使う。
    check(
        &format!(
            "{classes}
            /** @param C $a
              * @param C $b
              * @param Far $c
              * @param Unknown $d */
            function f(A $a, I $b, A $c, A $d) {{ show($a, $b, $c, $d); }}"
        ),
        &["C", "C", "Far", "Unknown"],
    );
}

#[test]
fn docblocks_are_inherited() {
    check(
        "interface I {
            /** @param B[] $list
              * @return B */
            function run(array $list);
        }
        class A implements I {
            function run(array $list) { show($list); }
        }
        class B {}
        show((new A)->run([]));",
        &["B[]", "B"],
    );
    // 型宣言の方が詳しければ、継承した docblock は使わない。
    check(
        "class P { /** @return P */ function make() {} }
        class C extends P { function make(): C {} }
        show((new C)->make());",
        &["C"],
    );
}

/// 決まらない型引数は分からない。同じ名前のクラスとも、広い型宣言とも答えない。
#[test]
fn template_parameters_are_not_answered() {
    check(
        "class T {} class K {}
        /** @template T */
        class Box {
            /** @var T */ public $value;
            /** @return T|null */ function get(): mixed {}
            /** @return T */ function item(): object {}
            /** @return T[] */ function all(): array {}
            /** @param T $value */
            function set($value, K $key) { show($value, $key); /** @var T $x */ $x = 1; show($x); }
        }
        $box = new Box; show($box->value, $box->get(), $box->item(), $box->all(), new T);",
        &[
            "<missing>",
            "K",
            "<missing>",
            "<missing>",
            "<missing>",
            "<missing>",
            "array",
            "T",
        ],
    );
    check(
        "class T {}
        /** @template T
          * @param T $value
          * @return T */
        function same($value) { show($value); }
        /** @return T */ function other() {}
        show(same(1), same($unknown), other());",
        &["<missing>", "int", "<missing>", "T"],
    );
}

#[test]
fn members_written_in_docblocks_are_known() {
    check(
        "/** @property int $count
          * @property-read B $other
          * @method static self make()
          * @method B[] all(int $limit) */
        class A {}
        class B extends A {}
        $b = new B; show($b->count, $b->other, B::make(), $b->all(1), $b->none);",
        &["int", "B", "A", "B[]", "<missing>"],
    );
}

#[test]
fn mixins_are_searched_last() {
    check(
        "/** @mixin B */ class A { function own(): int {} }
        /** @mixin A */ class B {
            function own(): string {}
            function other(): string {}
            /** @return $this */ function chain() {}
        }
        $a = new A; show($a->own(), $a->other(), $a->chain(), $a->none());",
        &["int", "string", "A", "<missing>"],
    );
}

#[test]
fn inline_var_tags_set_variables() {
    check(
        "class A {}
        /** @var A $a */
        show($a);
        /** @var A[] $b */
        $b = f();
        show($b);
        $b = 1;
        show($b);
        /** @var A */
        $c = f();
        show($c);
        /** @var A $item */
        foreach ($items as $item) { show($item); }
        /** @var A $d */
        $d = show($d);",
        &["A", "A[]", "1", "A", "A", "<missing>"],
    );
    // 中の文の代入には使わない。
    check(
        "class A {}
        /** @var A */
        $f = function () { $f = 1; show($f); };
        show($f);",
        &["1", "A"],
    );
}

#[test]
fn callables_written_in_docblocks_are_known() {
    check(
        "class A {}
        class B {
            /** @var \\Closure(int, self): A */ public $make;
            /** @param Closure(): A[] $all
              * @param callable(int): A $call */
            function run(\\Closure $all, callable $call) { show($all, $all(), $call, $call(1)); }
        }
        show((new B)->make, ((new B)->make)(1));",
        &[
            "Closure(): A[]",
            "A[]",
            "callable(int): A",
            "A",
            "Closure(int,B): A",
            "A",
        ],
    );
}

/// 書かれていない戻り値は、docblock、中身の順に決める。
#[test]
fn inferred_returns_use_docblocks() {
    check(
        "class A {} class T {}
        final class B {
            /** @return A */ function documented() { return 1; }
            /** @return mixed */ function vague() { return new A; }
            /** @param A[] $list */ function parameter($list) { return $list; }
            /** @template T
              * @param T $value */
            function template($value) { return $value; }
        }
        $b = new B;
        show($b->documented(), $b->vague(), $b->parameter([]), $b->template(1));",
        &["A", "A", "A[]", "<missing>"],
    );
}

#[test]
fn parameters_that_default_to_null_accept_null() {
    check(
        "class A {}
        /** @param A $a */ function f($a = null) { show($a); }",
        &["?A"],
    );
}

#[test]
fn trait_rules_apply_to_documented_members() {
    check(
        "class A {} class B {}
        trait One { /** @return A */ function get() {} }
        trait Two { /** @return B */ function get() {} }
        /** @method A second() */
        class C { use One, Two { Two::get insteadof One; One::get as first; Two::get as second; } }
        $c = new C; show($c->get(), $c->first(), $c->second());",
        &["B", "A", "A"],
    );
}

#[test]
fn functions_that_check_a_value_narrow_it() {
    check_classes(
        "function f(A|C|string|null $a, string $b, ?string $c, $u) {
            if (is_a($a, A::class)) { show($a); } else { show($a); }
            if (is_subclass_of($a, 'A')) { show($a); } else { show($a); }
            if (is_a($a, A::class, true)) { show($a); }
            if (is_subclass_of($b, A::class)) { show($b, new $b); }
            if (class_exists($b)) { show($b); }
            if ($a !== null && method_exists($a, 'ok')) { show($a); }
            if (is_a($u, $b)) { show($u); }
            if (is_callable($u)) { show($u); } else { show($u); }
        }",
        &[
            "A",
            "C|string|null",
            // `A` そのものでは偽になる。
            "A|class-string<A>",
            "A|C|string|null",
            "A|class-string<A>",
            "class-string<A>",
            "A",
            "class-string",
            "A|C|class-string",
            "<missing>",
            "callable",
            "<missing>",
        ],
    );
    // 閉じたものと列挙型もオブジェクト。
    check(
        "enum E { case X; } $f = fn () => 1; $e = E::X;
         if (is_object($f)) { show($f); } if (is_callable($f)) { show($f); }
         if (is_object($e)) { show($e); }",
        &["Closure(): int", "Closure(): int", "enum(E::X)"],
    );
}

#[test]
fn in_array_narrows_to_the_elements() {
    check(
        "enum S: string { case A = 'a'; case B = 'b'; }
         class T { const ALL = ['a', 'b']; }
         function f(int|string|null $a, S $s, ?S $n, string $t, array $list, $u) {
            if (in_array($a, ['a', 1], true)) { show($a); } else { show($a); }
            if (in_array($t, T::ALL)) { show($t); }
            if (in_array($s, [S::A, S::B], true)) { show($s); }
            if (!in_array($n, [null], true)) { show($n); }
            if (in_array($t, $list, true)) { show($t); }
            if (in_array($u, ['a'], true)) { show($u); } else { show($u); }
        }",
        &[
            "1|\"a\"",
            "int|string|null",
            "\"a\"|\"b\"",
            "enum(S::A)|enum(S::B)",
            "S",
            "string",
            "\"a\"",
            "<missing>",
        ],
    );
    // `==` では、数として読める文字列と真偽値が、ほかの値とも等しい。
    check(
        "function f(string $a, $u) {
            if (in_array($a, ['1'])) { show($a); } if (in_array($u, ['a'])) { show($u); }
         }",
        &["string", "<missing>"],
    );
    // 配列が書かれたとおりとは限らなければ、含まれないものを除かない。
    check(
        "$a = $x ? 'a' : 'b'; $list = []; if ($y) { $list[] = 'a'; }
         if (!in_array($a, $list, true)) { show($a); }
         if (!in_array($a, ['a'], true)) { show($a); }",
        &["\"a\"|\"b\"", "\"b\""],
    );
    // ループの前の回に足した要素もある。
    check(
        "function f(array $all) { $seen = ['a']; foreach ($all as $v) {
            if (in_array($v, $seen, true)) { show($v); } $seen[] = $v; } }",
        &["string"],
    );
}

#[test]
fn switch_and_match_narrow_their_subject() {
    check(
        "enum E { case X; case Y; }
         function f(int|string|null $a, E $e, $u) {
            switch ($a) {
                case 'a': show($a); break;
                case null: show($a); break;
                case 1: show($a);
                case 'b': show($a); break;
                default: show($a);
            }
            show($a);
            switch ($e) { case E::X: show($e); break; case E::Y: show($e); }
            match ($a) { 'a', 'b' => show($a), null => show($a), default => show($a) };
            match ($e) { E::X => show($e), E::Y => show($e) };
            switch ($u) { case 'a': show($u); break; default: show($u); }
         }",
        &[
            "\"a\"",
            // `null == 0` と `null == ''` は成り立つ。
            "int|string|null",
            "int|string",
            "int|string",
            "int|string",
            "int|string|null",
            "enum(E::X)",
            "enum(E::Y)",
            "\"a\"|\"b\"",
            "null",
            "int|string",
            "enum(E::X)",
            "enum(E::Y)",
            "<missing>",
            "<missing>",
        ],
    );
    check_classes(
        "function f(A|C|null $a) {
            switch (true) {
                case $a instanceof A: show($a); break;
                case $a === null: show($a); return;
                default: show($a);
            }
            show($a);
        }",
        &["A", "null", "C", "A|C"],
    );
}

#[test]
fn documented_assertions_narrow_the_arguments() {
    check_classes(
        "class Check {
            /** @phpstan-assert A $value */
            static function a($label, $value) {}
            /** @psalm-assert !null $value */
            function notNull($value) {}
            /** @phpstan-assert-if-true A $value */
            static function isA($value): bool {}
            /** @phpstan-assert-if-false !null $value */
            static function isNull($value): bool {}
            /** @phpstan-assert-if-true =A $value */
            static function isGoodA($value): bool {}
            /** @phpstan-assert-if-true non-empty-string $value */
            static function isFilled($value): bool {}
            /** @phpstan-assert-if-true T $value
              * @template T */
            static function isT($value): bool {}
        }
        /** @phpstan-assert string $value */
        function text($value) {}
        function f(A|C|null $a, ?A $b, A|C $c, ?A $d, A|C $e, string|int $g, string|int $h, object $o) {
            Check::a(value: $a, label: 1); show($a);
            (new Check)->notNull($b); show($b);
            if (Check::isA($c)) { show($c); } else { show($c); }
            if (!Check::isNull($d)) { show($d); } else { show($d); }
            if (Check::isGoodA($e)) { show($e); } else { show($e); }
            if (Check::isFilled($g)) { show($g); } else { show($g); }
            text($h); show($h);
            if (Check::isT($o)) { show($o); }
            if (Check::isGoodA($unknown)) {} show($unknown);
        }",
        &[
            "A",
            "A",
            "A",
            "C",
            "A",
            "null",
            "A",
            "A|C",
            "string",
            // `non-empty-string` でなくても、文字列のことがある。
            "string|int",
            "string",
            "object",
            "<missing>",
        ],
    );
}

#[test]
fn documented_assertions_narrow_the_object() {
    check_classes(
        "class P { public ?A $a; public ?A $b;
            /** @phpstan-assert-if-true !null $this->a */
            function has(): bool {}
            /** @phpstan-assert-if-true Q $this */
            function isQ(): bool {}
            /** @phpstan-assert-if-true !null $this->get() */
            function hasGet(): bool {}
            /** @phpstan-assert !null $value */
            static function notNull($value) {}
            function f(P $other) {
                self::notNull($this->b); show($this->b);
                if ($this->has()) { show($this->a, $this->b); }
                if ($other->has()) { show($this->a); }
                if ($other->isQ()) { show($other); }
                if ($this->hasGet()) { show($this); }
                if ($other?->isQ()) { show($other); }
            }
        } class Q extends P {}",
        &["A", "A", "?A", "?A", "Q", "P", "P"],
    );
}

/// Phpactor のテストの期待が、PHP を動かした結果と違うもの。
#[test]
fn upstream_expectations_that_differ_from_php() {
    // function/in_array: `in_array(true, ['foo'])` は真。
    check(
        "if (in_array($foo, ['foo'])) { show($foo); }",
        &["<missing>"],
    );
    // function/array_reduce: 要素があれば、初期値の型でなくコールバックの戻り値になる。
    check(
        "show(array_reduce(['a'], function (int $c, string $v): int {}, ''));",
        &["int"],
    );
    // function/assert・assert_not_string: 空の文字列と `\"0\"` も偽。
    check(
        "function f(?string $a) { assert(!$a); show($a); assert(!is_null($a)); show($a); }",
        &["?string", "string"],
    );
    // function/array_shift: 取り出した後の配列に、取り出した要素は残らない（`tests/functions.rs`）。
    // if-statement/if_or: `|| true` があれば、いつも成り立つ。
    check(
        "if ($foo instanceof Foo || true) { show($foo); }",
        &["<missing>"],
    );
    // if-statement/variable_introduced_in_branch: `Foo` のままなら `Bar` でもある。
    check(
        "function make(): Bar {}
         function f(Foo $a) { if (!$a instanceof Bar) { $a = make(); } show($a); }",
        &["Bar"],
    );
}

/// 総称型のテストで使うクラス。
const COLLECTIONS: &str = "
    interface Iterator extends Traversable {} interface IteratorAggregate extends Traversable {}
    class Model { function save(): bool {} } class Book extends Model { public string $title; }
    /** @template K of array-key
      * @template V
      * @implements IteratorAggregate<K, V> */
    class Items implements IteratorAggregate {
        /** @var array<K, V> */ protected $items;
        /** @param iterable<K, V>|null $items */
        function __construct($items = []) {}
        /** @return array<K, V> */ function all() {}
        /** @template D
          * @param (callable(V, K): bool)|null $test
          * @param D|(\\Closure(): D) $default
          * @return V|D */
        function first(?callable $test = null, $default = null) {}
        /** @param (callable(V, K): bool)|null $test
          * @return static */
        function filter(?callable $test = null) {}
        /** @template U
          * @param callable(V, K): U $callback
          * @return static<K, U> */
        function map(callable $callback) {}
        /** @template NK of array-key
          * @template NV
          * @param callable(V, K): array<NK, NV> $callback
          * @return static<NK, NV> */
        function keyed(callable $callback) {}
        /** @template I
          * @template R
          * @param callable(I|R, V): R $callback
          * @param I $initial
          * @return I|R */
        function reduce(callable $callback, $initial = null) {}
    }
    /** @template K of array-key
      * @template M of Model
      * @extends Items<K, M> */
    class Models extends Items {}
    /** @extends Models<int, Book> */
    class Books extends Models {}";

#[track_caller]
fn check_collections(source: &str, expected: &[&str]) {
    assert_eq!(
        shown(&format!("{COLLECTIONS} {source}")),
        expected,
        "{source}"
    );
}

#[test]
fn class_templates_come_from_the_type_that_is_used() {
    check_collections(
        "/** @var Models<string, Book> $models */
        /** @var Books $books */
        /** @var Items<Book> $only */
        show($models->all(), $models->filter(), $models->first(), $books->all(), $books->filter());
        show($only->all());
        foreach ($models as $key => $book) { show($key, $book); }
        foreach ($books as $key => $book) { show($key, $book->title); }",
        &[
            "array<string,Book>",
            "Models<string,Book>",
            "?Book",
            "array<int,Book>",
            "Books",
            // 1 つだけ書いた型引数は、値の型。
            "Book[]",
            "string",
            "Book",
            "int",
            "string",
        ],
    );
}

/// 上限がクラスなら、決まらなくても、そのクラスのものとは分かる。`array-key` や、上限のないものは答えない。
#[test]
fn unknown_templates_are_answered_only_by_a_class_they_must_be() {
    check_collections(
        "function f(Models $models, Items $items) {
            show($models->first(), $items->first());
            foreach ($models as $key => $model) { show($key, $model, $model->save()); }
            foreach ($items as $item) { show($item); }
        }",
        &[
            "?Model",
            "<missing>",
            "<missing>",
            "Model",
            "bool",
            "<missing>",
        ],
    );
    check(
        "class Foo {}
        /** @template T of Foo
          * @template U of T */
        class A {
            /** @param T $a
              * @param U $b
              * @param array<U> $c */
            function f($a, $b, array $c) { show($a, $b, $c); /** @var T $x */ show($x); }
        }",
        &["Foo", "Foo", "Foo[]", "Foo"],
    );
}

#[test]
fn closures_receive_the_types_of_the_callable_they_are_passed_to() {
    check_collections(
        "/** @var Models<int, Book> $books */
        $books->filter(fn ($book, $key) => show($book, $key, $book->title));
        $books->filter(function (Model $book) { show($book); });
        $books->filter(fn (string $book, $key, $more) => show($book, $more));
        $books->filter(test: fn ($book) => show($book));
        show($books->map(fn ($book) => $book->title), $books->map(strlen(...)));
        show($books->map(fn ($book) => $book->title)->first());
        show($books->keyed(fn ($book) => [$book->title => $book]));
        show($books->map(fn ($book) => $book->title)->map(fn ($title) => show($title)));",
        &[
            "Book",
            "int",
            "string",
            "Book",
            // 書かれた型と合わなければ、書かれた方。
            "string",
            "<missing>",
            "Book",
            "Models<int,string>",
            "Models<int,<missing>>",
            "?string",
            "Models<string,Book>",
            "string",
            "Models<int,<missing>>",
        ],
    );
}

/// 後の引数で決まる型も、前のクロージャに伝わる。
#[test]
fn closures_wait_for_the_arguments_after_them() {
    check_collections(
        "/** @template T
          * @template R
          * @param callable(T): R $callback
          * @param T[] $list
          * @return R[] */
        function each(callable $callback, array $list) {}
        show(each(fn ($n) => show($n), [1, 2]), each(fn ($n) => [$n], ['a']));
        /** @var Items<int, Book> $books */
        show($books->reduce(fn ($all, $book) => show($all, $book) ?? 1.5, 0));",
        &[
            "int",
            "array",
            "array<int,string>[]",
            "<missing>",
            "Book",
            "<missing>",
        ],
    );
}

/// 型引数を固定した子クラスの `map()` は、子クラスの要素の型のままではない。
#[test]
fn static_with_arguments_keeps_a_class_that_has_them() {
    check_collections(
        "/** @var Books $books */
        $titles = $books->map(fn ($book) => $book->title);
        show($titles, $titles->first());",
        &["Items<int,string>", "?string"],
    );
}

#[test]
fn constructors_decide_the_templates_of_their_class() {
    check_collections(
        "show(new Items([1, 2]), new Items(['a' => new Book]), new Items, new Items([]), new Items($x));
        show(new Models([new Book]), (new Models([new Book]))->first()->title);
        /** @var Items<string, Book> $books */
        show(new Items($books), new Books([1]));
        /** @template T */
        class Lazy {
            /** @param callable(): T $make */ function __construct(callable $make) {}
            /** @return T */ function get() {}
        }
        show((new Lazy(fn () => new Book))->get(), (new Lazy('missing'))->get());",
        &[
            "Items<int,int>",
            "Items<string,Book>",
            "Items",
            "Items",
            "Items",
            "Models<int,Book>",
            "string",
            "Items<string,Book>",
            "Books",
            "Book",
            "<missing>",
        ],
    );
}

#[test]
fn arguments_decide_the_templates_of_a_function() {
    check_collections(
        "/** @template T of object
          * @param class-string<T> $class
          * @return T|null */
        function make(string $class): ?object {}
        /** @template T
          * @param T|null $value
          * @param T ...$others
          * @return T */
        function some($value, ...$others) {}
        /** @template T
          * @param Items<int, T> $items
          * @return T */
        function firstOf(Items $items): mixed {}
        function f(string $name, ?Book $book) {
            show(make(Book::class), make('Book'), make('book title'), make($name), make($name)?->title);
            show(some($book), some(null, 1, 'a'), some(...$rest), some(1, $unknown));
            show(firstOf(new Books), firstOf(new Items([1.5])), firstOf(1));
        }",
        &[
            "?Book",
            "?Book",
            "<missing>",
            "<missing>",
            "<missing>",
            "Book",
            "int|string",
            "<missing>",
            "<missing>",
            "Book",
            "float",
            "<missing>",
        ],
    );
}

/// 型宣言は PHP が守らせるので、型引数が決まらないときと、合わないときは、型宣言で答える。
#[test]
fn templates_only_refine_the_declared_types() {
    check_collections(
        "class A {
            /** @template T of Model
              * @param class-string<T> $class
              * @return T */
            function find(string $class): Model {}
            /** @template T
              * @param T $value
              * @return T */
            function same($value): Model {}
        }
        show((new A)->find($x), (new A)->find(Book::class), (new A)->same(1), (new A)->same($x));",
        &["Model", "Book", "Model", "Model"],
    );
}

/// 枝が型宣言のすべての場合を書いていれば、決まった枝だけを答える。書き落としがあれば、型宣言を残す。
#[test]
fn decided_conditions_narrow_a_declared_union() {
    check_collections(
        "/** @return ($value is null ? Model : string) */
        function whole($value = null): Model|string {}
        /** @return ($value is null ? Model : string) */
        function partial($value = null): Model|string|null {}
        /** @return ($value is null ? Model : int) */
        function other($value = null): Model|string {}
        show(whole(), whole(1), whole($unknown));
        show(partial(), other(1));",
        &[
            "Model",
            "string",
            "Model|string",
            "Model|string|null",
            "Model|string",
        ],
    );
}

/// Phpactor は、確かめられない条件を偽とする。どちらかに決まらなければ、両方を答える。
#[test]
fn conditional_types_follow_the_arguments() {
    check_collections(
        "/** @template T
          * @param T $value
          * @return ($value is string ? int : ($value is not null ? T : false)) */
        function f($value = null) {}
        /** @return (T is Model ? int : string)
          * @template T
          * @param T $value */
        function g($value) {}
        /** @param int|list<int> $value
          * @return ($value is array<int> ? 'list' : 'one') */
        function h($value) {}
        function run(?string $maybe, Book|int $either, Model $model) {
            show(f('a'), f(1), f(), f($maybe), f($unknown));
            show(g(new Book), g(1), g($either), g($unknown));
            show(h([1]), h(1), h(['a']), h([]));
            show(i($model));
        }
        /** @return ($model is Book ? 1 : 2) */
        function i($model) {}",
        &[
            "int",
            "int",
            "false",
            "false|int",
            "<missing>",
            "int",
            "string",
            "int|string",
            "int|string",
            "\"list\"",
            "\"one\"",
            "\"one\"",
            "\"list\"|\"one\"",
            "1|2",
        ],
    );
}

#[test]
fn loops_use_the_methods_that_php_calls() {
    check_collections(
        "class Rows implements Iterator { function current(): Book {} function key(): int {} }
        class Table implements IteratorAggregate { function getIterator(): Rows {} }
        class Loop implements IteratorAggregate { function getIterator(): Loop {} }
        class Plain { function current(): Book {} }
        function f(Table $table, Table|array|null $either, Loop $loop, Plain $plain) {
            foreach ($table as $key => $row) { show($key, $row); }
            foreach ($either as $row) { show($row); }
            foreach ($loop as $row) { show($row); }
            foreach ($plain as $row) { show($row); }
        }
        /** @param iterable<string, Book> $all
          * @param iterable<Book>|null $some */
        function g(iterable $all, ?iterable $some) {
            foreach ($all as $key => $book) { show($key, $book); }
            foreach ($some as $book) { show($book); }
            if (is_array($all)) { show($all); }
        }",
        &[
            "int",
            "Book",
            "<missing>",
            "<missing>",
            "<missing>",
            "string",
            "Book",
            "Book",
            "array",
        ],
    );
}

/// メソッドの型引数は、クラスの同じ名前のものとも、親のものとも別。
#[test]
fn templates_with_the_same_name_are_not_confused() {
    check_collections(
        "/** @template T */
        interface Source {
            /** @return T */ function get();
            /** @template U
              * @param U $value
              * @return array{T, U} */
            function pair($value);
        }
        /** @template U
          * @implements Source<U> */
        class Box implements Source {
            /** @template U
              * @param U $value
              * @return U */
            function same($value) {}
            function get() {}
            function pair($value) {}
        }
        /** @var Box<Book> $box */
        show($box->get(), $box->same(1), $box->pair(1));",
        &["Book", "int", "array{<missing>,int}"],
    );
}

/// トレイトと `@mixin` の型引数は、使うクラスに書いたもので決まる。
#[test]
fn traits_and_mixins_take_arguments() {
    check_collections(
        "/** @template T */ trait Finds { /** @return T */ function find() {} }
        class Shelf { /** @use Finds<Book> */ use Finds; }
        /** @template T of Model */ class Query {
            /** @return T */ function get() {}
            /** @return $this */ function where() {}
        }
        /** @template T of Model
          * @mixin Query<T> */
        class Relation {}
        /** @var Relation<Book> $relation */
        show((new Shelf)->find(), $relation->get(), $relation->where());",
        &["Book", "Book", "Relation<Book>"],
    );
}

#[test]
fn members_of_a_union_keep_their_own_templates() {
    check_collections(
        "/** @var Items<int, Book>|Items<int, Model> $items */
        show($items->all(), $items->first());
        $items->filter(fn ($item) => show($item));
        /** @var Items<int, Book>|null $maybe */
        show($maybe?->first());",
        &[
            "array<int,Book>|array<int,Model>",
            "<missing>",
            "<missing>",
            "?Book",
        ],
    );
}

#[test]
fn type_aliases_are_known_where_they_are_imported() {
    check(
        "class Book {}
        /** @phpstan-type Row array{id: int, book: Book}
          * @phpstan-type Rows Row[]
          * @phpstan-import-type Again from User */
        class Table {
            /** @return Rows */ function rows() {}
            /** @return Again */ function again() {}
        }
        /** @phpstan-import-type Rows from Table
          * @phpstan-import-type Row from Table as Line
          * @phpstan-import-type Gone from Table
          * @phpstan-import-type Again from Table */
        class User {
            /** @param Line $line
              * @param Gone $gone */
            function run(array $line, $gone) { show($line, $gone); /** @var Rows $rows */ show($rows); }
            /** @return Rows */ function rows() {}
        }
        show((new Table)->rows(), (new User)->rows(), (new Table)->again());",
        &[
            "array{id:int,book:Book}",
            "<missing>",
            "array{id:int,book:Book}[]",
            "array{id:int,book:Book}[]",
            "array{id:int,book:Book}[]",
            "<missing>",
        ],
    );
}

/// `assertInstanceOf()` や `assertSame()` の書き方。
#[test]
fn documented_assertions_use_the_templates_of_the_call() {
    check_classes(
        "class Check {
            /** @template T of object
              * @param class-string<T> $class
              * @phpstan-assert =T $value */
            static function instance(string $class, mixed $value): void {}
            /** @template T
              * @param T $expected
              * @phpstan-assert =T $actual */
            static function same(mixed $expected, mixed $actual): void {}
         }
         function f($a, $b, $c, $d, string $name) {
            Check::instance(A::class, $a); show($a);
            Check::instance($name, $b); show($b);
            Check::same('x', $c); show($c);
            Check::same($unknown, $d); show($d);
         }",
        &["A", "<missing>", "string", "<missing>"],
    );
}

#[test]
fn many_values_are_widened() {
    let cases =
        |count: usize| -> String { (0..count).map(|at| format!("case 'k{at}': ")).collect() };
    let after = |count: usize| {
        let cases = cases(count);
        let source = format!("function f(string $a) {{ switch ($a) {{ {cases} show($a); }} }}");
        shown(&source).remove(0)
    };
    assert_eq!(after(3), "\"k2\"|\"k1\"|\"k0\"");
    assert_eq!(after(40), "string");
    // 組をすべて比べていると、終わらない。
    assert_eq!(after(20_000), "string");
}

/// 書き誤った型引数より、`foreach` の呼ぶ `current` の戻り値の型を信じる。
#[test]
fn elements_are_what_current_returns() {
    check(
        "interface Iterator {} class Node {} class Wrapper {} class Leaf extends Node {}
        /** @template-implements Iterator<int, Node> */
        abstract class All implements Iterator { abstract public function current(); }
        class Wrappers extends All { public function current(): Wrapper {} }
        class Nodes extends All { public function current(): object {} }
        class Leaves extends All { public function current(): Leaf {} }
        function f(Wrappers $a, Nodes $b, Leaves $c) {
            foreach ($a as $k => $v) { show($k, $v); }
            foreach ($b as $v) { show($v); }
            foreach ($c as $v) { show($v); }
        }",
        &["int", "Wrapper", "Node", "Node"],
    );
}

/// 知らせてきた名前と、その指すもの。
struct Referred<'a> {
    source: &'a str,
    found: Vec<String>,
}

impl Observer for Referred<'_> {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        let name = &self.source[range.start as usize..range.end as usize];
        let symbol = symbol.map_or_else(|| "?".to_owned(), ToString::to_string);
        self.found.push(format!("{name}={symbol}"));
    }
}

/// `source` の名前のうち、`name` が指すもの。
fn referred(source: &str, name: &str) -> Vec<String> {
    let arena = LocalArena::new();
    let source = format!("<?php {source}");
    let program = parse(&arena, source.as_bytes());
    let mut index = Index::default();
    index.set("a.php".into(), summarize(program));
    let mut referred = Referred {
        source: &source,
        found: Vec::new(),
    };
    analyze(program, &index, &mut referred);
    let found = referred.found.into_iter();
    found
        .filter_map(|found| Some(found.strip_prefix(name)?.strip_prefix('=')?.to_owned()))
        .collect()
}

#[test]
fn attributes_are_evaluated_wherever_they_are_written() {
    for place in [
        "#[A(K::X)] class T {}",
        "#[A(K::X)] interface T {}",
        "#[A(K::X)] trait T {}",
        "#[A(K::X)] enum T {}",
        "#[A(K::X)] function f() {}",
        "#[A(K::X)] const T = 1;",
        "class T { #[A(K::X)] function f() {} }",
        "abstract class T { #[A(K::X)] abstract function f(); }",
        "class T { #[A(K::X)] public $p; }",
        "class T { #[A(K::X)] public $p { get => 1; } }",
        "class T { public $p { #[A(K::X)] get => 1; } }",
        "interface T { public $p { #[A(K::X)] get; } }",
        "class T { public $p { set(#[A(K::X)] $v) {} } }",
        "class T { #[A(K::X)] const C = 1; }",
        "enum T { #[A(K::X)] case C; }",
        "function f(#[A(K::X)] $p) {}",
        "class T { function __construct(#[A(K::X)] public $p) {} }",
        "$f = #[A(K::X)] function () {};",
        "$f = #[A(K::X)] fn () => 1;",
        "$f = fn (#[A(K::X)] $p) => 1;",
        "new #[A(K::X)] class {};",
        "#[A, A(1, n: ['k' => K::X . 'a'])] #[A] class T {}",
        "#[A(new A(n: K::X))] class T {}",
    ] {
        let source = format!("class K {{ const X = 1; }} class A {{}} {place}");
        assert_eq!(referred(&source, "X"), ["K::X"], "{place}");
    }
}

#[test]
fn names_in_attributes_follow_the_scope_of_php() {
    let declared = "class A {} class K { const X = 1; }";
    let source = format!("{declared} #[A(self::X)] class T {{ const X = 1; }}");
    assert_eq!(referred(&source, "X"), ["T::X"]);
    let source = format!(
        "{declared} class T extends K {{ const X = 1; #[A(self::X, parent::X)] function f() {{}} }}"
    );
    assert_eq!(referred(&source, "X"), ["T::X", "K::X"]);
    // 無名クラスに付けた属性の `self` は、外側のクラスではない。
    let source = format!(
        "{declared} class T {{ const X = 1; function f() {{ new #[A(self::X)] class {{}}; }} }}"
    );
    assert_eq!(referred(&source, "X"), ["?"]);
    let source = format!("{declared} #[A(K::class, new K())] class T {{}}");
    assert_eq!(referred(&source, "K"), ["K", "K"]);
    // 変数は見えないので、知らせるのは宣言だけ。
    let source = "class A {} class T { function f($a, #[A($a, $this)] $b) { $c = 1; #[A($c)] fn () => 1; } }";
    assert_eq!(referred(source, "$a").len(), 1);
    assert_eq!(referred(source, "$c").len(), 1);
}

#[test]
fn docblocks_tell_the_types_of_globals() {
    check(
        "class Db {} class Log {}
        /**
         * @global Db $db The database.
         * @global int[] $ids
         */
        function f() { global $db, $ids, $other; show($db, $ids, $other); return $db; }
        class A {
            /** @global Db $db */
            static function m() { global $db; show($db); $f = function () { global $db; show($db); }; }
            function n() { /** @global Log $db */ global $db; show($db); }
        }
        show(f());",
        &["Db", "int[]", "<missing>", "Db", "<missing>", "Log", "Db"],
    );
}
