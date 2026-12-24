//! PHP の断片。

use super::blade;

/// それぞれ、整形前と整形後。整形後は、もう 1 度整形しても変わらない。
fn assert_formats(cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        let expected = format!("{expected}\n");
        assert_eq!(blade(source).as_ref(), Some(&expected), "{source}");
        assert_eq!(blade(&expected).as_ref(), Some(&expected), "{expected}");
    }
}

#[test]
fn a_line_stays_a_line() {
    let long = "$user->profile->settings->filter(fn ($a) => $a->b)->map(fn ($a) => $a->c)->unique()->sort()->join(', ')";
    assert_formats(&[
        ("{{$a}}", "{{ $a }}"),
        ("{{ !$a&&$b }}", "{{ !$a && $b }}"),
        ("{{ ! $a . 'b' }}", "{{ ! $a . 'b' }}"),
        ("@a(!$a . 'b')", "@a(! $a.'b')"),
        ("{{ \"a\" }}", "{{ 'a' }}"),
        ("{{ [1,2,] }}", "{{ [1, 2] }}"),
        ("{{ f([], [$a, ]) }}", "{{ f([], [$a]) }}"),
        ("<x-a :b=\"!$a&&f( 1 )\"/>", "<x-a :b=\"! $a && f(1)\" />"),
        ("<x-a :b='[\"a\",1]'/>", "<x-a :b='[\"a\",1]' />"),
        ("{{ (int)$a }}", "{{ (int) $a }}"),
        ("{{ new A() }}", "{{ new A }}"),
        (&format!("{{{{ {long} }}}}"), &format!("{{{{ {long} }}}}")),
        (
            "@foreach($a   as $b=>$c) x @endforeach",
            "@foreach ($a as $b => $c) x @endforeach",
        ),
        (
            "@for($i=0;$i<3;$i++) x @endfor",
            "@for ($i = 0; $i < 3; $i++) x @endfor",
        ),
        ("<?php   $a=1  ?>", "<?php $a = 1 ?>"),
        (
            "<?php if($a): ?> x <?php endif; ?>",
            "<?php if ($a): ?> x <?php endif; ?>",
        ),
        ("@php $a=1; @endphp", "@php $a = 1; @endphp"),
    ]);
}

#[test]
fn written_breaks_stay_and_brackets_decide_the_indent() {
    assert_formats(&[
        (
            "@include('a', [\n'b'=>[\n1,\n        2\n],\n        'c' => f(\n3\n)])",
            "@include('a', [\n    'b' => [\n        1,\n        2,\n    ],\n    'c' => f(\n        3\n    )])",
        ),
        ("{{ $a\n  ? 1\n  : 2 }}", "{{\n    $a\n    ? 1\n    : 2\n}}"),
        (
            "{{\n$a\n->b()\n->c()\n}}",
            "{{\n    $a\n        ->b()\n        ->c()\n}}",
        ),
        (
            "@if(\n $a ||\n    $b\n)\n x\n@endif",
            "@if (\n    $a ||\n        $b\n)\n    x\n@endif",
        ),
    ]);
}

#[test]
fn what_formatting_would_change_stays_as_written() {
    assert_formats(&[
        ("{{ ($a) . (1 - 2) }}", "{{ ($a) . (1 - 2) }}"),
        ("{{ $a.$b . $c }}", "{{ $a.$b . $c }}"),
        ("{{ $a // b\n}}", "{{ $a // b\n}}"),
        ("{{ $a $b }}", "{{ $a $b }}"),
        ("{{ 'a\n   b' }}", "{{ 'a\n   b' }}"),
        (
            "@php\n$a = <<<A\n  $b\n    c\n  A;\n@endphp",
            "@php\n    $a = <<<A\n  $b\n    c\n  A;\n@endphp",
        ),
        (
            "@php\n$a = ($b ?? 1) ? (2) : ($c - 1);\n@endphp",
            "@php\n    $a = ($b ?? 1) ? (2) : ($c - 1);\n@endphp",
        ),
        ("@php\n$a = 1\n@endphp", "@php\n    $a = 1\n@endphp"),
        ("@php\n$a = ;\n@endphp", "@php\n$a = ;\n@endphp"),
    ]);
}

#[test]
fn statements_are_arranged_like_a_file() {
    assert_formats(&[
        (
            "<?php\nuse \\B;\nuse A;\n$a=1;\n?>",
            "<?php\n\nuse A;\nuse B;\n\n$a = 1;\n?>",
        ),
        (
            "<?php\nnew class extends A {\npublic $a;\n}; ?>",
            "<?php\n\nnew class extends A\n{\n    public $a;\n}; ?>",
        ),
        (
            "@php\n$a = <<<A\n    b\n    A;\n@endphp",
            "@php\n    $a = <<<'A'\n    b\n    A;\n@endphp",
        ),
    ]);
}

/// 代入は何も出力しないので、書かれた字下げの空白を残すために行をつなげない。
#[test]
fn assignments_stay_on_their_lines() {
    assert_formats(&[
        (
            "<?php $a = A::b(); ?>\n    <?php $c=d(1); ?>\n    <?php $e = f(); ?>\n    <div>g</div>",
            "<?php $a = A::b(); ?>\n<?php $c = d(1); ?>\n<?php $e = f(); ?>\n<div>g</div>",
        ),
        // 出力するかもしれない呼び出しの後の空白は残す。
        ("<?php a(); ?>\n    b", "<?php a(); ?> b"),
    ]);
}
