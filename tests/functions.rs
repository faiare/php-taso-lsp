//! 標準の関数の、引数から決まる型のテスト。期待する型は、PHP で動かした値が収まることを確かめてある。

use mago_allocator::LocalArena;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, analyze};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::stubs;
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
    let mut index = Index::with_php(stubs::summary());
    index.set("a.php".into(), summarize(program));
    let mut shown = Shown(Vec::new());
    analyze(program, &index, &mut shown);
    shown.0
}

#[track_caller]
fn check(source: &str, expected: &[&str]) {
    assert_eq!(shown(source), expected, "{source}");
}

/// 引数 `$m`・`$l`・`$x`・`$u` を使う式の型。
#[track_caller]
fn check_expressions(cases: &[(&str, &str)]) {
    for (expression, expected) in cases {
        let source = format!(
            "enum S: string {{ case A = 'a'; }}
             /** @param array<string,int> $m
               * @param string[] $l
               * @param (int|string|null|false)[] $x */
             function f(array $m, array $l, array $x, array $u, ?array $n, string $s, int $i, $any) {{
                 show({expression});
             }}"
        );
        assert_eq!(shown(&source), [*expected], "{expression}");
    }
}

#[test]
fn elements_come_from_the_given_arrays() {
    check_expressions(&[
        ("array_filter($x)", "(int|string)[]"),
        (
            "array_filter($x, fn ($v) => true)",
            "(int|string|null|false)[]",
        ),
        ("array_merge($m, $x)", "(int|string|null|false)[]"),
        ("array_merge($m, ['k' => 1.5])", "array<string,int|float>"),
        // 1 つでも分からなければ、分からない。
        ("array_merge($m, $u)", "array"),
        ("array_merge($m, ...$l)", "array"),
        ("array_replace($m, ['k' => null])", "array<string,?int>"),
        ("array_values($m)", "array<int,int>"),
        ("array_keys($m)", "array<int,string>"),
        ("array_keys($u)", "array<int,int|string>"),
        ("array_slice($m, 1)", "array<string,int>"),
        ("array_reverse($l)", "string[]"),
        ("array_unique($l)", "string[]"),
        ("array_combine($l, $m)", "array<string,int>"),
        ("array_flip($m)", "array<int,string>"),
        ("array_fill(3, 2, 'a')", "array<int,string>"),
        ("array_fill_keys($l, 1)", "array<string,int>"),
        ("array_count_values($l)", "array<string,int>"),
        ("array_chunk($m, 2)", "array<int,array<int,int>>"),
        ("array_chunk($m, 2, true)", "array<int,array<string,int>>"),
        ("range(1, $i)", "array<int,int>"),
        ("range(1, 2, 0.5)", "array"),
        ("iterator_to_array($m)", "array<string,int>"),
        ("compact('m', ['s'])", "array{m:array<string,int>,s:string}"),
        ("compact($s)", "array"),
    ]);
}

#[test]
fn array_column_reads_rows_and_enums() {
    check_expressions(&[
        (
            "array_column([['id' => 1, 'n' => 'x']], 'n', 'id')",
            "array<int,string>",
        ),
        ("array_column([$m], 'k')", "array<int,int>"),
        ("array_column(S::cases(), 'value')", "array<int,string>"),
        ("array_column(S::cases(), null, 'value')", "array<string,S>"),
        // 見えないプロパティは除かれるので、オブジェクトの中は答えない。
        ("array_column([new Gone], 'n')", "array"),
    ]);
}

#[test]
fn callbacks_decide_the_result() {
    check_expressions(&[
        ("array_map(fn ($v) => 'x', $m)", "array<string,string>"),
        ("array_map('strtoupper', $l)", "string[]"),
        ("array_map(strlen(...), $l)", "int[]"),
        ("array_map(function ($v) {}, $m)", "array<string,null>"),
        ("array_map(null, $m)", "array<string,int>"),
        // 2 つ以上の配列では、キーが捨てられる。
        ("array_map(fn ($a, $b) => 1, $m, $l)", "int[]"),
        ("array_map($any, $m)", "array"),
        ("array_reduce($m, fn ($c, $v): string => 'x')", "?string"),
        (
            "array_reduce($m, fn ($c, $v): string => 'x', 0)",
            "int|string",
        ),
        ("array_reduce([1], fn ($c, $v): string => 'x', 0)", "string"),
        ("call_user_func(fn () => 1)", "int"),
        ("call_user_func_array('strlen', [$s])", "int"),
    ]);
}

#[test]
fn values_taken_from_an_array_that_may_be_empty() {
    check_expressions(&[
        ("reset($m)", "int|false"),
        ("end($l)", "string|false"),
        ("current($m)", "int|false"),
        ("next($m)", "int|false"),
        ("array_pop($m)", "?int"),
        ("array_shift($m)", "?int"),
        ("array_first($m)", "?int"),
        ("array_find($m, $any)", "?int"),
        ("key($m)", "?string"),
        ("array_key_last($m)", "?string"),
        ("array_search(1, $m, true)", "string|false"),
        ("array_rand($m)", "string"),
        // 配列でなければ例外になるので、null は渡らない。
        ("array_pop($n)", "mixed"),
        ("array_pop($any)", "mixed"),
    ]);
    // どちらの経路を通ったかは、型には残らない。
    check(
        "$a = ['x', 'y']; show(array_pop($a), $a, array_pop($a));
         $b = []; if ($u) { $b[] = 'y'; } show(array_pop($b));
         $c = $u ? ['q'] : []; show(reset($c), array_sum($c));
         $d = []; show(reset($d), array_pop($d));
         $e = ['k' => 1, 'j' => 'z']; show(reset($e));",
        &[
            "\"y\"",
            "array{\"x\"}",
            "?string",
            "?string",
            "string|false",
            "int|float",
            "false",
            "null",
            "int|string|false",
        ],
    );
    // 前の回に取り出している。
    check(
        "$a = ['x']; while ($u) { show(array_pop($a), $a); }",
        &["?string", "array<int,string>"],
    );
    // 前の回に足している。
    check(
        "$a = []; foreach ($u as $v) { show(array_pop($a), $a, array_key_last($a)); $a[] = 'x'; }
         $b = array_fill(0, 2, []); show($b[0]);
         $c = []; foreach ($u as $v) { $c += $v; } show(array_unique($c));
         $d = []; foreach ($u as $v) { $d += ['a']; } show(array_unique($d));
         $e = []; $f = function ($v) use (&$e) { $e[] = $v; }; $f(1); show(array_unique($e));",
        &[
            "mixed",
            "array",
            "string|int|null",
            "array",
            "array",
            "array",
            "array",
        ],
    );
}

#[test]
fn numbers_are_calculated_only_when_all_are_known() {
    check_expressions(&[
        ("array_sum([1, 2.5])", "3.5"),
        ("array_sum(['2', true, null])", "3"),
        ("array_sum($m)", "int"),
        ("array_sum($l)", "int|float"),
        ("array_product([])", "1"),
        ("max($i, 0)", "int"),
        ("max(1, 2.5)", "int|float"),
        ("min($m)", "int"),
        ("max($any, 1)", "mixed"),
        ("abs($i)", "int"),
        ("is_int(1)", "true"),
        ("is_string(null)", "false"),
        ("is_numeric('a')", "bool"),
        ("is_callable('strlen')", "bool"),
        ("is_int($i)", "bool"),
    ]);
}

#[test]
fn literal_arguments_choose_the_result() {
    check_expressions(&[
        ("str_replace('a', 'b', $s)", "string"),
        ("str_replace('a', 'b', $m)", "array<string,string>"),
        ("str_replace('a', 'b', $any)", "string[]|string"),
        ("preg_replace('/a/', 'b', $s)", "?string"),
        ("preg_split('/a/', $s)", "string[]|false"),
        (
            "preg_split('/a/', $s, flags: PREG_SPLIT_OFFSET_CAPTURE)",
            "array<int,array{string,int}>|false",
        ),
        ("preg_split('/a/', $s, -1, $i)", "array|false"),
        ("parse_url($s, PHP_URL_HOST)", "string|null|false"),
        ("parse_url($s, \\PHP_URL_PORT)", "int|null|false"),
        ("pathinfo($s, PATHINFO_EXTENSION)", "string"),
        ("microtime(true)", "float"),
        ("microtime()", "string"),
        ("var_export($s, true)", "string"),
        ("getenv('A')", "string|false"),
        ("getenv()", "array<string,string>"),
        // 値の範囲を答えると、`$data['k']` を文字列とみなしてしまう。
        ("json_decode($s, true)", "mixed"),
        ("json_decode($s, true)['k']", "<missing>"),
    ]);
    // 名前空間の中の、同じ名前の関数。
    check(
        "namespace N; function array_sum(array $a): string {} show(array_sum([1]), \\array_sum([1]));",
        &["string", "1"],
    );
}

#[test]
fn flags_change_what_a_pattern_captures() {
    let captured = |call: &str| {
        let source = format!("function f(string $s, int $i, array $a) {{ {call}; show($m); }}");
        shown(&source).remove(0)
    };
    for (call, expected) in [
        ("preg_match('/a/', $s, $m)", "string[]"),
        (
            "preg_match('/a/', $s, $m, PREG_OFFSET_CAPTURE)",
            "array{string,int}[]",
        ),
        (
            "preg_match('/a/', $s, $m, PREG_UNMATCHED_AS_NULL)",
            "(?string)[]",
        ),
        (
            "preg_match('/a/', $s, $m, PREG_UNMATCHED_AS_NULL | \\PREG_OFFSET_CAPTURE)",
            "array{?string,int}[]",
        ),
        (
            "preg_match(pattern: '/a/', subject: $s, flags: PREG_OFFSET_CAPTURE, matches: $m)",
            "array{string,int}[]",
        ),
        ("preg_match('/a/', $s, $m, $i)", "array"),
        ("preg_match_all('/a/', $s, $m)", "array<int,string>[]"),
        (
            "preg_match_all('/a/', $s, $m, PREG_SET_ORDER)",
            "array<int,string[]>",
        ),
        (
            "preg_match_all('/a/', $s, $m, PREG_SET_ORDER | PREG_OFFSET_CAPTURE)",
            "array<int,array{string,int}[]>",
        ),
        ("preg_match_all('/a/', $s, $m, $i)", "array"),
    ] {
        assert_eq!(captured(call), expected, "{call}");
    }
}

#[test]
fn arrays_passed_by_reference_keep_what_is_known() {
    check(
        "$a = ['k' => 1, 'j' => 'z']; ksort($a); show($a); sort($a); show($a);
         $b = ['c', 'b']; asort($b); show($b, reset($b)); next($b); show($b);
         $c = ['c']; array_push($c, 3, null); show($c); array_unshift($c, 1.5); show($c);
         $d = ['c']; array_splice($d, 0, 1, [1]); show($d);
         $e = ['a' => 1]; array_walk($e, function (&$v) { $v = 's'; }); show($e);",
        &[
            "array{k:1,j:\"z\"}",
            "array<int,int|string>",
            "array<int,string>",
            "string|false",
            "array<int,string>",
            "array{\"c\",3,null}",
            "array<int,string|int|null|float>",
            "array<int,string|int>",
            "array",
        ],
    );
}

/// 標準の宣言があっても、名前空間の外の関数を、上書きされたものとみなさない。
#[test]
fn conditions_use_the_functions_of_php() {
    check(
        "function f(int|string $a) { if (is_int($a)) { show($a); } else { show($a); } }",
        &["int", "string"],
    );
    check(
        "/** @param string[] $list */
         function f(array $list, $x) {
             assert(is_countable($x)); show($x);
             if (is_callable($list)) { show($list); }
         }",
        &["array|Countable", "string[]"],
    );
}

#[test]
fn closures_receive_the_elements() {
    check(
        "class Book { public string $title; }
         /** @param array<string, Book> $books */
         function f(array $books, array $u) {
            show(array_map(fn ($b) => $b->title, $books));
            array_filter($books, function ($b) { show($b); return true; });
            array_filter($books, function ($k) { show($k); return true; }, ARRAY_FILTER_USE_KEY);
            array_filter($books, function ($b, $k) { show($b, $k); return true; }, ARRAY_FILTER_USE_BOTH);
            array_map(function ($b, $n) { show($b, $n); }, $books, [1]);
            array_reduce($books, function ($all, $b) { show($b); return 1; }, 0);
            usort($books, function ($a, $b) { show($a, $b); return 0; });
            array_walk($books, function ($b, $k) { show($b, $k); });
            show($books);
            preg_replace_callback('/a/', function ($m) { show($m); return ''; }, 'a');
            array_map(function ($x) { show($x); }, $u);
            array_map(function (int $x) { show($x); }, $u);
         }",
        &[
            "array<string,string>",
            "Book",
            "string",
            "Book",
            "string",
            // 短い配列の足りない分は null になる。
            "?Book",
            "?int",
            "Book",
            "Book",
            "Book",
            // `usort` でキーは付け直される。
            "Book",
            "int",
            // コールバックが、参照で受け取って変えることがある。
            "array",
            "string[]",
            "<missing>",
            "int",
        ],
    );
}
