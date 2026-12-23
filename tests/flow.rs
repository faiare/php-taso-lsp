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
        &["E", "E", "E", "E", "<missing>", "class-string<E>"],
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
        &["B", "?A", "?A", "A", "?A", "?A", "A", "Closure"],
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

/// 型引数は、置き換えるまで分からない。同じ名前のクラスとも、広い型宣言とも答えない。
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
        show(same(1), other());",
        &["<missing>", "<missing>", "T"],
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
