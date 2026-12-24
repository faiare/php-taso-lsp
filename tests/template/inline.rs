//! 行の中に並ぶ要素と地の文。空白を足さず、消さずに折る。

use super::{blade, rendered};

/// `source` を整形すると `expected` になり、画面に出る空白も、2 度目の結果も変わらない。
#[track_caller]
fn check(source: &str, expected: &str) {
    let formatted = blade(source).expect("整形できる");
    assert_eq!(formatted, expected);
    assert_eq!(rendered::difference(source, &formatted), None);
    assert_eq!(blade(&formatted).as_deref(), Some(expected));
}

#[test]
fn a_tag_that_follows_without_a_space_is_indented_from_its_line() {
    check(
        r#"<div><label class="block text-sm font-medium text-gray-700" for="email">Email address</label><input type="email" name="email" id="email" class="mt-1 block"></div>"#,
        r#"<div>
    <label class="block text-sm font-medium text-gray-700" for="email">Email address</label><input
        type="email"
        name="email"
        id="email"
        class="mt-1 block"
    />
</div>
"#,
    );
}

#[test]
fn what_follows_an_element_of_many_lines_starts_a_line() {
    check(
        r#"<div><a href="https://example.com/documentation/visual-theme-system" target="_blank" rel="noopener noreferrer" class="link">Theme</a> - overrides views.</div>"#,
        r#"<div>
    <a
        href="https://example.com/documentation/visual-theme-system"
        target="_blank"
        rel="noopener noreferrer"
        class="link"
    >Theme</a>
    - overrides views.
</div>
"#,
    );
}

#[test]
fn a_short_text_after_one_long_attribute_is_not_broken() {
    let long = "x".repeat(110);
    check(
        &format!(r#"<p><a href="{long}">the terms of service</a>, which you accept.</p>"#),
        &format!(
            r#"<p>
    <a href="{long}">the terms of service</a>,
    which you accept.
</p>
"#
        ),
    );
    // 折れば収まるなら、折る。
    let text = "word ".repeat(30);
    let formatted = blade(&format!("<b class=\"a\">{}</b>", text.trim())).unwrap();
    assert!(
        formatted.lines().all(|line| line.len() <= 120),
        "{formatted}"
    );
}

#[test]
fn wide_characters_take_two_columns() {
    let (first, second) = ("漢".repeat(29), "漢".repeat(28));
    // 字下げを入れて、119 桁と 121 桁。
    check(
        &format!("<p>{first} {second}</p>"),
        &format!("<p>\n    {first} {second}\n</p>\n"),
    );
    check(
        &format!("<p>{first} {second}字</p>"),
        &format!("<p>\n    {first}\n    {second}字\n</p>\n"),
    );
}

#[test]
fn a_block_that_touches_text_stays_there() {
    check(
        "<p>Total: {{ $n }}@if($n > 1)s@endif.</p>",
        "<p>Total: {{ $n }}@if ($n > 1)s@endif.</p>\n",
    );
    check(
        "<p>{{ $a }}@if($b)<sup>1</sup> <i>x</i>@endif c</p>",
        "<p>{{ $a }}@if ($b)<sup>1</sup> <i>x</i> @endif c</p>\n",
    );
    // 繰り返しの中身どうしの間にも、空白を足さない。
    check(
        "<p>Tags: @foreach($tags as $tag)<b>{{ $tag }}</b>@endforeach</p>",
        "<p>Tags: @foreach ($tags as $tag)<b>{{ $tag }}</b>@endforeach</p>\n",
    );
    check(
        "<div>@foreach($all as $one)<p>{{ $one }}</p>@endforeach</div>",
        "<div>\n    @foreach ($all as $one)\n        <p>{{ $one }}</p>\n    @endforeach\n</div>\n",
    );
    check("<p>a{{-- b --}}c</p>", "<p>\n    a{{-- b --}}c\n</p>\n");
    check(
        "a<script src=\"x\"></script>b <i>c</i><script src=\"y\"></script>\n<p>d</p>",
        "a<script src=\"x\"></script>b <i>c</i>\n<script src=\"y\"></script>\n<p>d</p>\n",
    );
}

#[test]
fn a_space_after_an_inline_element_is_not_moved_into_it() {
    check(
        "@foreach($a as $b)\n<i>{{ $b }}@if($c),@endif</i>\n@endforeach",
        "@foreach ($a as $b)\n    <i>{{ $b }}@if ($c),@endif</i>\n@endforeach\n",
    );
}

#[test]
fn an_omitted_closing_tag_ends_at_the_next_one() {
    check(
        "<ul><li>One<li>Two <b>bold</b><li>Three<ul><li>Nested<li>More</ul></ul>",
        "<ul>
    <li>One
    <li>Two <b>bold</b>
    <li>
        Three
        <ul>
            <li>Nested
            <li>More
        </ul>
</ul>
",
    );
    check(
        "<table><tr><td>1<td>2<tr><td>3<td>4</table>",
        "<table>
    <tr>
        <td>1
        <td>2
    <tr>
        <td>3
        <td>4
</table>
",
    );
    check(
        "@foreach($a as $b)<p>{{ $b }}<p>x @endforeach",
        "@foreach ($a as $b)\n    <p>{{ $b }}\n    <p>x\n@endforeach\n",
    );
    // 書いてある閉じタグは、書かれたとおりに対にする。
    check("<p>a<div>b</div></p>", "<p>a<div>b</div></p>\n");
    check(
        "@foreach($a as $b)<li>{{ $b }} @endforeach",
        "@foreach ($a as $b)\n    <li>{{ $b }}\n@endforeach\n",
    );
    // 開始タグだけを選ぶ書き方では、中身を持たない。
    check(
        "@if($a) <li class=\"a\"> @else <li> @endif b</li>",
        "@if ($a)\n    <li class=\"a\">\n@else\n    <li>\n@endif\nb\n</li>\n",
    );
    check("<ul><li><li></ul>", "<ul>\n    <li>\n    <li>\n</ul>\n");
}

#[test]
fn tags_without_a_partner_do_not_count_as_nesting() {
    let formatted = blade(&"<div>".repeat(1_000));
    assert_eq!(formatted, Some("<div>\n".repeat(1_000)));
    assert!(blade(&"<p>a".repeat(1_000)).is_some());
    let nested = |depth: usize| "<div>".repeat(depth) + &"</div>".repeat(depth);
    assert!(blade(&nested(200)).is_some());
    assert_eq!(blade(&nested(300)), None);
}

#[test]
fn the_end_of_preformatted_text_does_not_move() {
    check(
        "<div><pre>a\n  b\n</pre></div>",
        "<div>\n    <pre>a\n  b\n</pre>\n</div>\n",
    );
}

#[test]
fn the_comparison_finds_moved_spaces() {
    let differs = |one, other| rendered::difference(one, other).is_some();
    assert!(differs("<b>a</b><i>b</i>", "<b>a</b> <i>b</i>"));
    assert!(differs("<b>a</b> c", "<b>a </b>c"));
    assert!(differs("a@if(1)b@endif", "a\n@if (1)\n b\n@endif"));
    assert!(differs("<pre>a  b</pre>", "<pre>a b</pre>"));
    assert!(!differs("<p> a\n b </p>", "<p>a b</p>"));
    assert!(!differs("<p><b>a</b>\n</p>", "<p>\n<b>a</b></p>"));
    // 外側と内側で、違う番号の枝を通すときだけ現れる。
    assert!(differs(
        "@if(1) @if(2) x @else a <b>c</b> @endif @endif",
        "@if(1) @if(2) x @else a<b>c</b> @endif @endif"
    ));
}

/// 前のものが折り返した行から数えると、続くたびに深くなり、結果が長さの 2 乗で増える。
#[test]
fn elements_that_follow_each_other_are_indented_alike() {
    let element = "<b>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa bbbbbbbbbbbbbbbbbbbb ccc</b>";
    let formatted = blade(&element.repeat(50)).unwrap();
    let mut lines = formatted.lines();
    assert!(lines.next().unwrap().starts_with("<b>"));
    let depth = |line: &str| line.len() - line.trim_start().len();
    assert!(lines.all(|line| depth(line) == 4), "{formatted}");
}
