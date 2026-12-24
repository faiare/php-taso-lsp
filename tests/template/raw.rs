//! `<script>` と `<style>` の中身。

use super::blade;
use php_taso_lsp::formatting::template::format;

use super::{PINT, TABS};

/// 整形した結果と、もう 1 度整形しても変わらないことを確かめる。
#[track_caller]
fn check(source: &str, expected: &str) {
    assert_eq!(blade(source).as_deref(), Some(expected));
    assert_eq!(blade(expected).as_deref(), Some(expected), "2 度目");
}

#[track_caller]
fn unchanged(source: &str) {
    check(source, source);
}

#[test]
fn a_script_moves_as_a_whole() {
    check(
        "<div>\n<script>\n  if (a) {\n     b();\n  }\n\n\n  c();\n</script>\n</div>\n",
        "<div>\n    <script>\n        if (a) {\n           b();\n        }\n\n\n        c();\n    </script>\n</div>\n",
    );
    check("<script>a();</script>", "<script>\n    a();\n</script>\n");
    check(
        "<script>if (a) {\n  b();\n}</script>",
        "<script>\n    if (a) {\n      b();\n    }\n</script>\n",
    );
    unchanged("<script src=\"a.js\"></script>\n");
}

#[test]
fn tabs_follow_the_setting() {
    let printed = format("<script>\n\tif (a) {\n\t\tb();\n\t}\n</script>", true, TABS);
    assert_eq!(
        printed.as_deref(),
        Some("<script>\n\tif (a) {\n\t\tb();\n\t}\n</script>\n")
    );
}

#[test]
fn whitespace_inside_a_template_literal_is_kept() {
    check(
        "<script>\nconst a = `x\n  ${b(`\n y`)}  \nz`;\nc();\n</script>\n",
        "<script>\n    const a = `x\n  ${b(`\n y`)}  \nz`;\n    c();\n</script>\n",
    );
    check(
        "<script>\nconst a = 'x\\\n  y';\n</script>\n",
        "<script>\n    const a = 'x\\\n  y';\n</script>\n",
    );
}

#[test]
fn only_comments_with_stars_move() {
    check(
        "<script>\n/**\n * `a\n */\n/*\n b\n*/\n</script>\n",
        "<script>\n    /**\n     * `a\n     */\n    /*\n b\n*/\n</script>\n",
    );
}

#[test]
fn comments_of_blade_and_html_move() {
    check(
        "<script>\n{{-- a\n  `b\n--}}\nc();\n</script>\n",
        "<script>\n    {{-- a\n      `b\n    --}}\n    c();\n</script>\n",
    );
    check(
        "<script type=\"text/x-template\">\n<!-- a\n  <b\n-->\n</script>\n",
        "<script type=\"text/x-template\">\n    <!-- a\n      <b\n    -->\n</script>\n",
    );
}

#[test]
fn quotes_in_comments_and_regular_expressions_are_not_strings() {
    check(
        "<script>\n// don't `\na = b.replace(/[`/'\"]/g, '') / 2;\nreturn /`/.test(a);\n</script>\n",
        "<script>\n    // don't `\n    a = b.replace(/[`/'\"]/g, '') / 2;\n    return /`/.test(a);\n</script>\n",
    );
}

#[test]
fn a_script_that_cannot_be_read_is_left_alone() {
    for script in [
        "\na = `b;\n",
        "\na = 'b;\n",
        "\n if (a) /`/.test(b);\n",
        "\na = {{ 1;\n",
    ] {
        unchanged(&format!("<script>{script}</script>\n"));
    }
    unchanged("<script type=\"{{ $type }}\">\n# a\n    b\n</script>\n");
    unchanged("<script type=\"text/markdown\">\n# a\n    b\n</script>\n");
}

#[test]
fn php_strings_inside_a_script_are_kept() {
    check(
        "<script>\na = @js([\n  'x' => 'y\n z',\n]);\nb = {{ c(<<<'E'\n  `d\n  E) }};\n</script>\n",
        "<script>\n    a = @js([\n      'x' => 'y\n z',\n    ]);\n    b = {{ c(<<<'E'\n  `d\n  E) }};\n</script>\n",
    );
}

#[test]
fn a_line_joined_by_php_is_not_indented() {
    // `?>` のすぐ後の改行は、PHP が取り除く。
    check(
        "<script>\na = b<?= $c ?>\nd;\n</script>\n",
        "<script>\n    a = b<?= $c ?>\nd;\n</script>\n",
    );
}

#[test]
fn a_template_in_a_script_keeps_what_is_shown_as_written() {
    check(
        "<script type=\"text/x-template\">\n<p title=\"a\n b\" :class=\"{\n  c: `d\n e`\n}\">it's</p>\n<pre>\n f\n</pre>\n</script>\n",
        "<script type=\"text/x-template\">\n    <p title=\"a\n b\" :class=\"{\n      c: `d\n e`\n    }\">it's</p>\n    <pre>\n f\n</pre>\n</script>\n",
    );
}

#[test]
fn php_in_an_attribute_of_a_template_moves() {
    check(
        "<script type=\"text/x-template\">\n<img alt=\"{{ $a\n  ? 1\n  : 2\n}}\n b\">\n</script>\n",
        "<script type=\"text/x-template\">\n    <img alt=\"{{ $a\n      ? 1\n      : 2\n    }}\n b\">\n</script>\n",
    );
}

#[test]
fn declarations_and_rules_take_a_line_each() {
    check(
        "<style>a,b>c{color:red;margin:0 auto}@media print{a:hover{top:0}}\n\n\n.d{}</style>",
        "<style>\n    a,\n    b>c {\n        color: red;\n        margin: 0 auto;\n    }\n    @media print {\n        a:hover {\n            top: 0;\n        }\n    }\n\n    .d {\n    }\n</style>\n",
    );
}

#[test]
fn a_value_on_several_lines_goes_one_deeper() {
    check(
        "<style>\na {\ntransition: top 1s,\nleft 1s;\nbackground: url(\na.png\n);\n}\n</style>\n",
        "<style>\n    a {\n        transition: top 1s,\n            left 1s;\n        background: url(\n        a.png\n        );\n    }\n</style>\n",
    );
}

#[test]
fn css_strings_and_urls_are_not_split() {
    check(
        "<style>a{content:\";}\";background:url(data:a;b,{c})}</style>",
        "<style>\n    a {\n        content: ';}';\n        background: url(data:a;b,{c});\n    }\n</style>\n",
    );
    // 引用符を変えると、別の文字列になるもの。
    for text in ["\"it's\"", "\"\\\"\"", "\"{!! $a !!}\"", "\"@lang($a)\""] {
        unchanged(&format!(
            "<style>\n    a {{\n        content: {text};\n    }}\n</style>\n"
        ));
    }
    unchanged("<style>\n    @charset \"utf-8\";\n</style>\n");
}

#[test]
fn css_comments_stay_where_they_are() {
    check(
        "<style>\n/* a; */\na{top:0; /* b */\n/* c */ left:0 /* d */}\n</style>",
        "<style>\n    /* a; */\n    a {\n        top: 0; /* b */\n        /* c */\n        left: 0 /* d */\n    }\n</style>\n",
    );
}

#[test]
fn blade_blocks_in_css_move_as_a_whole() {
    check(
        "<style>\na{ @if($b) color:red; @else\n  @if($c)\n  top:0;\n  @endif\n@endif\nleft:{{ $d }}}\n{{ $e }}\n</style>",
        "<style>\n    a {\n        @if($b) color:red; @else\n          @if($c)\n          top:0;\n          @endif\n        @endif\n        left: {{ $d }};\n    }\n    {{ $e }}\n</style>\n",
    );
}

#[test]
fn css_that_cannot_be_split_only_moves() {
    for css in [
        "@if($a)\n.b{\n  @endif\ntop:0}",
        "a{top:0}}",
        "--a:{ b:c }",
        "// a\nb{top:0}",
        "<?php if ($a): ?>\nb{top:0}\n<?php endif; ?>",
    ] {
        let moved: String = css.lines().map(|line| format!("    {line}\n")).collect();
        check(
            &format!("<style>\n{css}\n</style>"),
            &format!("<style>\n{moved}</style>\n"),
        );
    }
}

#[test]
fn other_languages_in_a_style_are_left_alone() {
    unchanged("<style lang=\"scss\">\na{b{top:0}}\n</style>\n");
}

#[test]
fn double_braces_outside_blade_are_text() {
    let source = "<style>@media print{a{top:0}}</style><script>\na = '{{';\n</script>";
    let printed = format(source, false, PINT);
    assert_eq!(
        printed.as_deref(),
        Some(
            "<style>\n    @media print {\n        a {\n            top: 0;\n        }\n    }\n</style>\n<script>\n    a = '{{';\n</script>\n"
        )
    );
}

#[test]
fn preformatted_text_does_not_change() {
    for name in ["pre", "textarea"] {
        unchanged(&format!(
            "<{name}>\n  a\n\n\n b  \n   {{{{$c}}}}</{name}>\n"
        ));
    }
}

/// 残した中身の後ろの閉じタグに字下げを足すと、中身が変わったとみなされ、全体が整形されなくなる。
#[test]
fn a_closing_tag_after_kept_contents_is_not_moved() {
    check(
        "<div>\n<script type=\"text/x\">\n  a\n</script>\n<p>{{$a}}</p>\n</div>\n",
        "<div>\n    <script type=\"text/x\">\n  a\n</script>\n    <p>{{ $a }}</p>\n</div>\n",
    );
}

#[test]
fn rules_of_css_are_not_directives() {
    check(
        "<style>\n@media(min-width:{{$a}}px){.b{c:d}}\n</style>\n",
        "<style>\n    @media(min-width:{{$a}}px) {\n        .b {\n            c: d;\n        }\n    }\n</style>\n",
    );
}
