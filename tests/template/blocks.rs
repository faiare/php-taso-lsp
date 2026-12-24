//! ブロック・ディレクティブ・コメントの並べ方。

use php_taso_lsp::formatting::template::format;

use super::{PINT, TABS};

/// `source` が `expected` になり、もう 1 度整形しても変わらない。
#[track_caller]
fn check(source: &str, expected: &str) {
    let blade = |source: &str| format(source, true, PINT);
    assert_eq!(blade(source).as_deref(), Some(expected));
    assert_eq!(
        blade(expected).as_deref(),
        Some(expected),
        "もう 1 度変わる"
    );
}

#[test]
fn a_block_in_a_text_stays_in_the_line() {
    check(
        "<p>Hello @if($a) A @else B @endif world</p>",
        "<p>Hello @if ($a) A @else B @endif world</p>\n",
    );
    check(
        "<p>{{ $a }} @if($b)<b>*</b>@endif</p>",
        "<p>{{ $a }} @if ($b) <b>*</b> @endif</p>\n",
    );
    check(
        "<a href=\"#\"> @if($a) a @endif text</a>",
        "<a href=\"#\"> @if ($a) a @endif text</a>\n",
    );
}

#[test]
fn a_block_without_text_around_it_takes_its_own_line() {
    check(
        "<p>@if($a) A @endif @if($b) B @endif</p>",
        "<p>\n    @if ($a) A @endif\n    @if ($b) B @endif\n</p>\n",
    );
    check(
        "@if($a) <b>A</b> @endif",
        "@if ($a)\n    <b>A</b>\n@endif\n",
    );
}

#[test]
fn no_space_is_added_around_a_block() {
    // 条件が偽のときや、次の回との間に、空白が増えてはならない。
    for kept in [
        "<small><b>x</b>@if ($i),@endif</small>\n",
        "<span>@if ($a){{ $a }}@endif</span>\n",
        "@foreach ($a as $b)<b>{{ $b }}</b>@endforeach\n",
        "<i>x</i>@if ($a)\n    <b>y</b>\n@endif<u>z</u>\n",
        "<span>{{-- c --}}text</span>a{{-- b --}}c\n",
    ] {
        check(kept, kept);
    }
}

#[test]
fn a_block_goes_to_its_own_line_where_there_is_already_a_space() {
    check(
        "<label>x</label>@if($a)\n<b>y</b>\n@endif\n<b>z</b>",
        "<label>x</label>\n@if ($a)\n    <b>y</b>\n@endif\n<b>z</b>\n",
    );
    check(
        "<b>x</b>{{-- c --}}\n<b>y</b>",
        "<b>x</b>\n{{-- c --}}\n<b>y</b>\n",
    );
}

#[test]
fn a_block_too_long_for_a_line_is_split_with_what_is_around_it() {
    let long = "word ".repeat(15);
    let long = long.trim_end();
    check(
        &format!("<p>x @if($a) {long} @else {long} @endif y</p>"),
        &format!(
            "<p>\n    x\n    @if ($a)\n        {long}\n    @else\n        {long}\n    @endif\n    y\n</p>\n"
        ),
    );
    check(
        &format!("@if($a) {long} @else {long} @endif"),
        &format!("@if ($a)\n    {long}\n@else\n    {long}\n@endif\n"),
    );
}

#[test]
fn a_parenthesis_after_a_directive_does_not_become_its_argument() {
    check("@csrf\n(a) b", "@csrf\n(a) b\n");
}

#[test]
fn php_blocks_are_paired_through_comments() {
    check(
        "<?php if ($a) { // if: ?>\n<p>a</p>\n<?php } else { /* b */ ?>\n<p>b</p>\n<?php } # end ?>",
        "<?php if ($a) { // if: ?>\n    <p>a</p>\n<?php } else { /* b */ ?>\n    <p>b</p>\n<?php } # end ?>\n",
    );
    check(
        "<?php /* a */ foreach ($a as $b): ?>\n<p>a</p>\n<?php endforeach; // end ?>",
        "<?php /* a */ foreach ($a as $b): ?>\n    <p>a</p>\n<?php endforeach; // end ?>\n",
    );
}

#[test]
fn nothing_comes_between_a_php_switch_and_its_first_case() {
    // 空白でも、PHP の構文の誤りになる。
    check(
        "<div>\n<?php switch ($a): ?>\n<?php case 1: ?>\n<p>a</p>\n<?php break; ?>\n<?php default: ?>\n<p>b</p>\n<?php endswitch; ?>\n</div>",
        "<div>\n    <?php switch ($a): ?><?php case 1: ?>\n            <p>a</p>\n            <?php break; ?>\n        <?php default: ?>\n            <p>b</p>\n    <?php endswitch; ?>\n</div>\n",
    );
    check(
        "<?php switch ($a) { ?>\n<?php case 1: ?>\n<p>a</p>\n<?php } ?>",
        "<?php switch ($a) { ?><?php case 1: ?>\n        <p>a</p>\n<?php } ?>\n",
    );
}

#[test]
fn a_comment_moves_as_a_whole() {
    check(
        "<div>\n<div>\n{{--\nfirst\n\n  second\n--}}\n<!--\n\ta\n\t\tb\n-->\n</div>\n</div>",
        "<div>\n    <div>\n        {{--\n        first\n\n          second\n        --}}\n        <!--\n            a\n                b\n        -->\n    </div>\n</div>\n",
    );
    // 終わりの記号の前に文があれば、始まりの行に対する字下げを保つ。
    check(
        "<div>\n{{-- <p>\n         a\n     </p> --}}\n</div>",
        "<div>\n    {{-- <p>\n             a\n         </p> --}}\n</div>\n",
    );
}

#[test]
fn a_comment_is_indented_with_tabs() {
    let source = "<div>\n    <!--\n        a\n          b\n    -->\n</div>";
    let expected = "<div>\n\t<!--\n\t\ta\n\t\t  b\n\t-->\n</div>\n";
    let tabs = |source| format(source, true, TABS);
    assert_eq!(tabs(source).as_deref(), Some(expected));
    assert_eq!(tabs(expected).as_deref(), Some(expected));
}

#[test]
fn a_conditional_comment_with_one_line_fits_in_a_line() {
    check(
        "<!--[if IE]>\n  <link href=\"a.css\">\n<![endif]-->",
        "<!--[if IE]> <link href=\"a.css\"> <![endif]-->\n",
    );
    let two = "<!--[if IE]>\n    <script src=\"a.js\"></script>\n    <script src=\"b.js\"></script>\n<![endif]-->\n";
    check(two, two);
}
