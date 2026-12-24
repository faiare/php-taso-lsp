//! 属性の並べ方と、値の中。

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use php_taso_lsp::formatting::template::format;

/// `source` が `expected` になり、もう 1 度整形しても変わらないこと。
#[track_caller]
fn check(source: &str, expected: &str) {
    let once = format(source, true, 4, false);
    assert_eq!(once.as_deref(), Some(expected));
    let twice = format(expected, true, 4, false);
    assert_eq!(twice.as_deref(), Some(expected), "もう 1 度変わる");
}

/// 整形しても変わらないこと。
#[track_caller]
fn stays(source: &str) {
    check(source, source);
}

#[test]
fn echoes_in_values_have_one_space_inside() {
    check(
        "<a href=\"{{route('a')}}\" id=\"a-{{   $b   }}-{!!$c!!}\"></a>\n",
        "<a href=\"{{ route('a') }}\" id=\"a-{{ $b }}-{!! $c !!}\"></a>\n",
    );
    // Vue の `{{ … }}` は、書かれたとおりに出力される。
    stays("<a b=\"@{{c}}\" d=\"{{--e--}}\"></a>\n");
}

#[test]
fn only_php_is_read_outside_blade() {
    let source = "<a b=\"{{c}}\" d=\"@if($e)\"></a>\n";
    assert_eq!(format(source, false, 4, false).as_deref(), Some(source));
    let formatted = format("<a b=\"<?=$c?>\"></a>\n", false, 4, false);
    assert_eq!(formatted.as_deref(), Some("<a b=\"<?= $c ?>\"></a>\n"));
}

#[test]
fn names_in_a_class_are_separated_by_one_space() {
    check(
        "<p class=\"  a   b\n    {{$c}}  @if($d)  e @endif \"></p>\n",
        "<p class=\"a b {{ $c }} @if ($d) e @endif\"></p>\n",
    );
    // つながった名前を分けない。
    stays("<p class=\"a-{{ $b }}c {{ $d }}{{ $e }}\"></p>\n");
    // ほかの属性の空白は、表示されることがある。
    stays("<p title=\"a   b\" data-c=\" d \"></p>\n");
}

#[test]
fn a_newline_that_php_removes_does_not_become_a_space() {
    // `a` と `b` は、つながって出力される。
    stays("<p\n    class=\"@if ($c) a @endif\nb\"\n></p>\n");
}

#[test]
fn quotes_change_only_when_the_value_has_no_php() {
    check("<a b='c' d=e></a>\n", "<a b=\"c\" d=\"e\"></a>\n");
    // PHP の出力には、`"` があるかもしれない。
    stays("<a b='@json($c)' d='{!! $e !!}' f='\"' g={{ $h }}></a>\n");
}

#[test]
fn a_name_made_of_two_echoes_is_not_split() {
    stays("<a {{ $b }}{{ $c }}=\"d\"></a>\n");
}

#[test]
fn a_block_of_attributes_breaks_as_a_whole() {
    check(
        "<a @if($b)c=\"d\"@else e @endif></a>\n",
        "<a @if ($b) c=\"d\" @else e @endif></a>\n",
    );
    let long = "x".repeat(60);
    check(
        &format!(
            "<a id=\"b\" @if ($c) @checked($d) e=\"{long}\" @if ($f) g @endif @else h=\"{long}\" @endif></a>\n"
        ),
        &format!(
            "<a
    id=\"b\"
    @if ($c)
        @checked($d)
        e=\"{long}\"
        @if ($f) g @endif
    @else
        h=\"{long}\"
    @endif
></a>\n"
        ),
    );
    // 対のないものは、1 つの属性として並べる。
    stays("<a @if ($b) c></a>\n");
}

#[test]
fn a_space_follows_a_negation() {
    check(
        "<a x-show=\"!a &&  !  b\" :c=\"d != !e\" @f=\"!!g !== '!h'\"></a>\n",
        "<a x-show=\"! a &&  ! b\" :c=\"d != ! e\" @f=\"!!g !== '!h'\"></a>\n",
    );
    check(
        "<a x-if=\"!{{ $b }}\" x-c=\"!d\"></a>\n",
        "<a x-if=\"! {{ $b }}\" x-c=\"!d\"></a>\n",
    );
    // 文字列、正規表現、コメントの中。
    stays("<a x-text=\"`!a ${! b} !c` + /[/!d]!e/.test(f) /* !g */\"></a>\n");
    // 読み違えるおそれがあるもの。
    stays("<a x-text=\"&quot;!a&quot;\" x-html=\"(b) /!c/ d\" x-data=\"@e('!f')\"></a>\n");
    // コンポーネントの `:name` は PHP の式、`::name` は JavaScript。
    check(
        "<x-a ::b=\"!c\" @d=\"!e\" />\n",
        "<x-a ::b=\"! c\" @d=\"! e\" />\n",
    );
}

#[test]
fn lines_of_code_are_indented_from_the_attribute() {
    check(
        "<div x-data=\"{
  a: 1,
      b() {
        c()   \n      },


  }\" id=\"d\"></div>\n",
        "<div
    x-data=\"{
        a: 1,
            b() {
              c()
            },

    }\"
    id=\"d\"
></div>\n",
    );
    check(
        "<div @click=\"\n a()\n b()\"></div>\n",
        "<div\n    @click=\"\n        a()\n        b()\n    \"\n></div>\n",
    );
    check(
        "<div x-init=\"if (a) {\n  b()\n} else {\n  c()\n}\nd()\"></div>\n",
        "<div
    x-init=\"if (a) {
        b()
    } else {
        c()
    }
    d()\"
></div>\n",
    );
    check(
        "<div :class=\"a\n? b\n: c\"></div>\n",
        "<div\n    :class=\"a\n        ? b\n        : c\"\n></div>\n",
    );
    check(
        "<x-a :b=\"[\n'c' => 'd\n  e',\n]\" />\n",
        "<x-a\n    :b=\"[\n        'c' => 'd\n  e',\n    ]\"\n/>\n",
    );
}

#[test]
fn lines_inside_a_string_keep_their_spaces() {
    stays("<div\n    x-data=\"{\n        a: `b\n  c  \n{{ $d }}\n\n    `,\n    }\"\n></div>\n");
    stays("<div\n    title=\"a\n{{ $b }}\n  c\"\n></div>\n");
}

#[test]
fn tabs_are_used_in_values_too() {
    let formatted = format(
        "<a @b=\"\n    c({\n        d\n    })\n\"></a>\n",
        true,
        4,
        true,
    );
    let expected = "<a\n\t@b=\"\n\t\tc({\n\t\t\td\n\t\t})\n\t\"\n></a>\n";
    assert_eq!(formatted.as_deref(), Some(expected));
    let again = format(expected, true, 4, true);
    assert_eq!(again.as_deref(), Some(expected));
}

#[test]
fn long_tags_do_not_take_long() {
    let repeat = |part: &str| part.repeat(200_000 / part.len());
    let mut sources = Vec::new();
    for part in [
        "@if(1) ",
        "@if(1) b @endif ",
        "@else ",
        "@endif ",
        "@x(1) ",
        "{{ $a }}",
        "b=\"\" ",
    ] {
        sources.push(format!("<a {}></a>", repeat(part)));
    }
    let nested = 200_000 / 14;
    let mut blocks = String::from("<a ");
    write!(
        blocks,
        "{}{}",
        "@if(1) ".repeat(nested),
        "@endif ".repeat(nested)
    )
    .unwrap();
    sources.push(blocks + "></a>");
    for name in ["class", "x-data", "style", "title"] {
        for part in [
            "a ",
            "\n",
            "a\n",
            "{\n",
            "}\n",
            "!",
            "! ",
            "@",
            "/",
            "`",
            "${",
            "'a'",
            "/*",
            "@if(1) ",
            "@endif\n",
            "{{ $a }}",
            "{{ $a }}\n",
            "                    a\n",
        ] {
            sources.push(format!("<a {name}=\"{}\"></a>", repeat(part)));
        }
    }
    for source in sources {
        let began = Instant::now();
        // 答えは問わない。
        let _ = format(&source, true, 4, false);
        let elapsed = began.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "{}: {elapsed:?}",
            &source[..40]
        );
    }
}
