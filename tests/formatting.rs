//! 整形。前半はライブラリ、後半は実行ファイルと話して確かめる。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mago_allocator::LocalArena;
use php_taso_lsp::formatting::{Edit, Options, Style, apply, format, format_blade};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::php_files;
use rayon::prelude::*;
use serde_json::{Value, json};
use taso_lsp_testing::client::{place, uri};

use client::{Client, project};

#[allow(dead_code, reason = "一部の項目だけを使う")]
mod client;

const PER: Options = Options {
    style: Style::Per,
    tab_width: 4,
    uses_tabs: false,
};

const PINT: Options = Options {
    style: Style::Pint,
    tab_width: 4,
    uses_tabs: false,
};

/// 2 つのメソッドが、どちらも崩れているクラス。
const CLASS: &str = "<?php

class A
{
public function f()
{
return   1;
}

public function g()
{
return   2;
}
}
";

/// [`CLASS`] の `g` だけを整えたもの。
const ONLY_G: &str = "<?php

class A
{
public function f()
{
return   1;
}

    public function g()
    {
        return 2;
    }
}
";

/// 整形した結果。編集が前から順で重ならないことも確かめる。
fn formatted(source: &str, options: Options) -> String {
    let edits = format(source, None, options).unwrap_or_else(|| panic!("{source}"));
    assert_ordered(source, &edits);
    apply(source, &edits)
}

fn assert_ordered(source: &str, edits: &[Edit]) {
    let mut end = 0;
    for edit in edits {
        let range = edit.range;
        assert!(end <= range.start && range.start <= range.end, "{edits:?}");
        assert!(range.end as usize <= source.len(), "{edits:?}");
        end = range.end;
    }
}

/// `from` の先頭から、その後の最初の `to` の終わりまで。
fn span(source: &str, from: &str, to: &str) -> TextRange {
    let start = source.find(from).unwrap_or_else(|| panic!("{from}"));
    let end = start + source[start..].find(to).unwrap_or_else(|| panic!("{to}")) + to.len();
    range(start, end)
}

fn range(start: usize, end: usize) -> TextRange {
    TextRange {
        start: u32::try_from(start).unwrap(),
        end: u32::try_from(end).unwrap(),
    }
}

/// 範囲を整形した結果。範囲の外が変わらず、編集が範囲に収まることも確かめる。
fn formatted_in(source: &str, selected: TextRange, options: Options) -> String {
    let edits = format(source, Some(selected), options).unwrap_or_else(|| panic!("{source}"));
    assert_ordered(source, &edits);
    for edit in &edits {
        assert!(
            selected.start <= edit.range.start && edit.range.end <= selected.end,
            "範囲 {selected:?} を超える編集 {edit:?}\n{source}"
        );
    }
    let result = apply(source, &edits);
    let (start, end) = (selected.start as usize, selected.end as usize);
    assert!(result.starts_with(&source[..start]), "{result}");
    assert!(result.ends_with(&source[end..]), "{result}");
    result
}

#[test]
fn a_formatted_file_needs_no_edits() {
    let source = "<?php\n\nfunction f($a)\n{\n    return $a;\n}\n";
    for options in [PER, PINT] {
        assert_eq!(format(source, None, options), Some(vec![]));
    }
}

#[test]
fn separate_places_become_separate_edits() {
    let source = "<?php\n\n$a=1;\n$b = 2;\n$c=3;\n";
    let edits = format(source, None, PER).unwrap();
    assert_ordered(source, &edits);
    assert_eq!(edits.len(), 2, "{edits:?}");
    let kept = span(source, "$b = 2;", ";");
    for edit in &edits {
        assert!(
            edit.range.end <= kept.start || kept.end <= edit.range.start,
            "{edits:?}"
        );
    }
    assert_eq!(
        apply(source, &edits),
        "<?php\n\n$a = 1;\n$b = 2;\n$c = 3;\n"
    );
}

#[test]
fn broken_syntax_and_lone_carriage_returns_are_refused() {
    for source in [
        "<?php\n\nfunction f( {\n",
        "<?php\n\n$a = ;\n",
        "<?php\r\r$a=1;\r",
    ] {
        assert_eq!(format(source, None, PER), None, "{source:?}");
        let whole = range(0, source.len());
        assert_eq!(format(source, Some(whole), PER), None, "{source:?}");
    }
}

#[test]
fn line_endings_are_kept() {
    let source = "<?php\n\nfunction f(){return 1;}\n";
    let expected = "<?php\n\nfunction f()\n{\n    return 1;\n}\n";
    assert_eq!(formatted(source, PER), expected);
    let windows = |text: &str| text.replace('\n', "\r\n");
    assert_eq!(formatted(&windows(source), PER), windows(expected));
}

#[test]
fn lines_differing_only_in_their_ending_are_not_changed() {
    let source = "<?php\r\n\n$a = 1;\r\n$b = 2;\n";
    assert_eq!(format(source, None, PER), Some(vec![]));
}

#[test]
fn each_style_has_its_own_spelling() {
    // 入力、PER-CS、Pint。
    let cases = [
        ("$x = $a.$b;", "$x = $a . $b;", "$x = $a.$b;"),
        ("$x = $a . $b;", "$x = $a . $b;", "$x = $a.$b;"),
        ("$x = ! $a;", "$x = !$a;", "$x = ! $a;"),
        ("$x = new A;", "$x = new A();", "$x = new A;"),
        ("$x = new A();", "$x = new A();", "$x = new A;"),
        ("$x = \"a\";", "$x = 'a';", "$x = 'a';"),
        (
            "$x = (new A)->b();",
            "$x = (new A())->b();",
            "$x = (new A)->b();",
        ),
    ];
    for (input, per, pint) in cases {
        let file = |line: &str| format!("<?php\n\n{line}\n");
        assert_eq!(formatted(&file(input), PER), file(per), "{input}");
        assert_eq!(formatted(&file(input), PINT), file(pint), "{input}");
    }
}

#[test]
fn imports_are_sorted() {
    let source = "<?php\n\nuse B\\Two;\nuse A\\One;\n\nnew One(new Two());\n";
    for options in [PER, PINT] {
        let result = formatted(source, options);
        assert!(result.contains("use A\\One;\nuse B\\Two;\n"), "{result}");
    }
}

#[test]
fn long_lines_are_wrapped_at_the_width_of_the_style() {
    // 1 行が `width` 桁の呼び出し。
    let call = |width: usize| {
        let argument = "a".repeat((width - "call($, $b);".len()) / 2);
        let rest = "b".repeat(width - "call($, $);".len() - argument.len());
        format!("<?php\n\ncall(${argument}, ${rest});\n")
    };
    let is_kept = |width, options| formatted(&call(width), options) == call(width);
    assert!(is_kept(120, PER));
    assert!(!is_kept(121, PER));
    assert!(is_kept(160, PINT));
    assert!(!is_kept(161, PINT));
}

#[test]
fn indentation_follows_the_editor() {
    let source = "<?php\n\nfunction f()\n{\nreturn 1;\n}\n";
    for (tab_width, uses_tabs, indent) in [
        (2, false, "  ".to_owned()),
        (4, false, "    ".to_owned()),
        (8, false, " ".repeat(8)),
        (4, true, "\t".to_owned()),
        // 1〜16 に丸める。
        (0, false, " ".to_owned()),
        (1000, false, " ".repeat(16)),
        (usize::MAX, false, " ".repeat(16)),
    ] {
        let options = Options {
            tab_width,
            uses_tabs,
            ..PER
        };
        let expected = format!("<?php\n\nfunction f()\n{{\n{indent}return 1;\n}}\n");
        assert_eq!(
            formatted(source, options),
            expected,
            "{tab_width} {uses_tabs}"
        );
    }
}

/// HTML に PHP を書いた `source` を整形した結果。もう 1 度整形しても変わらないことも確かめる。
fn markup(source: &str, options: Options) -> String {
    let once = formatted(source, options);
    assert_eq!(formatted(&once, options), once, "{source}");
    once
}

#[test]
fn html_with_php_is_laid_out_as_html() {
    let source = "<div>\n<?php if($a){ ?>\n<p><?=$a.'b'?></p>\n<?php } ?>\n</div>\n";
    let laid = |echo: &str| {
        format!(
            "<div>\n    <?php if ($a) {{ ?>\n        <p><?= {echo} ?></p>\n    <?php }} ?>\n</div>\n"
        )
    };
    assert_eq!(markup(source, PER), laid("$a . 'b'"));
    // Pint の例は、出力する式の `.` の空白を書かれたままにする。
    assert_eq!(markup(source, PINT), laid("$a.'b'"));
}

#[test]
fn only_html_is_laid_out_as_html() {
    // 平文・XML と、関数やクラスの中の HTML は、書かれたまま残す。
    for text in [
        "Hello   <?= $a ?>,\n\n    bye\n",
        "<?= '<?xml version=\"1.0\"?>' ?>\n<a>\n<title>b</title>\n</a>\n",
    ] {
        assert!(
            markup(text, PER).ends_with(text.split_once("?>").unwrap().1),
            "{text}"
        );
    }
    let html = "?>\n<div>\n<p>  a  </p>\n</div>\n";
    for text in [
        format!("<?php\n\nfunction a()\n{{\n    {html}<?php\n}}\n"),
        format!("<?php\n\n$a = function () {{\n    {html}<?php\n}};\n"),
    ] {
        assert!(markup(&text, PER).contains(html), "{text}");
    }
}

/// `?>` のすぐ後の改行は PHP が消すので、字下げがなくなると、出力の空白も消える。
#[test]
fn spaces_after_echo_tags_stay_in_the_output() {
    for (source, expected) in [
        (
            "<?= $a ?>\n<?= $b ?>\n<p>c</p>\n",
            "<?= $a ?>\n<?= $b ?>\n<p>c</p>\n",
        ),
        (
            "<?= $a ?>\n  <?= $b ?>\n<p>c</p>\n",
            "<?= $a ?> <?= $b ?>\n<p>c</p>\n",
        ),
        ("  <a>\n    <?= $a ?>\n  </a>\n", "<a> <?= $a ?> </a>\n"),
    ] {
        assert_eq!(markup(source, PER), expected);
    }
}

#[test]
fn php_comments_in_html_are_kept() {
    let source = "<div>\n    <?php // it isn't ?>\n    <p>a</p>\n</div>\n";
    assert_eq!(markup(source, PER), source);
}

/// 実際のテンプレートのどの行を選んでも、選んだ行の外は変わらず、全体の整形と食い違わない。
#[test]
fn only_the_selected_lines_of_templates_change() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut files = Vec::new();
    for directory in [
        "pint",
        "symfony/vendor/symfony/error-handler/Resources/views",
    ] {
        let found = php_files(&fixtures.join(directory)).expect("先に composer install を実行する");
        assert!(!found.is_empty(), "{directory}");
        files.extend(found);
    }
    let changed: usize = files
        .par_iter()
        .map(|path| {
            let Ok(source) = fs::read_to_string(path) else {
                return 0;
            };
            let is_blade = path.to_string_lossy().ends_with(".blade.php");
            let ask = |source: &str, range| {
                if is_blade {
                    format_blade(source, range, PINT)
                } else {
                    format(source, range, PINT)
                }
            };
            if ask(&source, None).is_none() {
                return 0;
            }
            let mut starts = vec![0];
            starts.extend(source.match_indices('\n').map(|(at, _)| at + 1));
            let mut changed = 0;
            for (at, &start) in starts.iter().enumerate().step_by(3) {
                for length in [1, 4, 15] {
                    let end = *starts.get(at + length).unwrap_or(&source.len());
                    let range = TextRange::at(start, end - start);
                    let Some(edits) = ask(&source, Some(range)) else {
                        continue;
                    };
                    assert_ordered(&source, &edits);
                    for edit in &edits {
                        assert!(
                            range.start <= edit.range.start && edit.range.end <= range.end,
                            "{path:?} {range:?} {edits:?}"
                        );
                    }
                    if !edits.is_empty() {
                        changed += 1;
                        let edited = apply(&source, &edits);
                        assert!(ask(&edited, None).is_some(), "{path:?} {range:?}");
                    }
                }
            }
            changed
        })
        .sum();
    assert!(changed > 1000, "{changed}");
}

#[test]
fn contents_of_strings_comments_and_plain_text_are_kept() {
    let text = "?>\n  a   b:\n      c  d\n";
    let kept = ["'  keep   this  '", "// a  =  b", "/* c  =  d */"];
    let [string, line, block] = kept;
    let heredoc = "<<<TXT\n  x   =   y\n    \"q\"\nTXT";
    let source = format!(
        "  before   it\n<?php\n\n$a={string};\n$b={heredoc};\n{line}\n{block}\n$c=1;\n{text}"
    );
    for options in [PER, PINT] {
        let result = formatted(&source, options);
        for part in kept {
            assert!(result.contains(part), "{part}\n{result}");
        }
        // ヒアドキュメントは、終わりの字下げの分を除けば同じ。
        let body = &result[result.find("<<<TXT\n").unwrap() + 7..];
        let lines: Vec<&str> = body.split('\n').take(3).collect();
        let indent = &lines[2][..lines[2].find("TXT").unwrap()];
        let value = |line: &str| line.strip_prefix(indent).unwrap().to_owned();
        assert_eq!(value(lines[0]), "  x   =   y", "{result}");
        assert_eq!(value(lines[1]), "    \"q\"", "{result}");
        assert!(result.starts_with("  before   it\n"), "{result}");
        assert!(result.ends_with(text), "{result}");
        assert!(result.contains("$c = 1;"), "{result}");
    }
}

#[test]
fn the_lines_of_a_block_comment_are_kept() {
    let source = "<?php\n\n/* c  =  d\n     e */\n$c=1;\n";
    for options in [PER, PINT] {
        let result = formatted(source, options);
        assert!(result.contains("/* c  =  d\n     e */"), "{result}");
    }
}

#[test]
fn only_the_members_inside_the_range_are_formatted() {
    let selected = span(CLASS, "public function g", "2;\n}");
    assert_eq!(formatted_in(CLASS, selected, PER), ONLY_G);
}

#[test]
fn only_the_statements_inside_the_range_are_formatted() {
    let source = "<?php\n\nfunction f()\n{\n$a=1;\n$b=2;\n$c=3;\n}\n";
    let selected = span(source, "$b", ";");
    // 行の先頭からの選択なので、字下げも整える。
    let expected = "<?php\n\nfunction f()\n{\n$a=1;\n    $b = 2;\n$c=3;\n}\n";
    assert_eq!(formatted_in(source, selected, PER), expected);
}

#[test]
fn a_selection_after_the_indentation_keeps_it() {
    let source = "<?php\n\nfunction f()\n{\n  $a=1;\n}\n";
    let selected = span(source, "$a", ";");
    let expected = "<?php\n\nfunction f()\n{\n  $a = 1;\n}\n";
    assert_eq!(formatted_in(source, selected, PER), expected);
}

#[test]
fn comments_inside_the_range_move_with_their_statement() {
    let source = "<?php\n\nfunction f()\n{\n// note\n$a=1;\n$b=2;\n}\n";
    let selected = span(source, "// note", "$a=1;");
    let expected = "<?php\n\nfunction f()\n{\n    // note\n    $a = 1;\n$b=2;\n}\n";
    assert_eq!(formatted_in(source, selected, PER), expected);
}

#[test]
fn a_range_holding_no_whole_statement_changes_nothing() {
    for (from, to) in [
        ("return", "return "),
        ("1;", "1"),
        ("ublic function f", "{"),
    ] {
        let selected = span(CLASS, from, to);
        assert_eq!(format(CLASS, Some(selected), PER), Some(vec![]), "{from}");
    }
    let empty = range(10, 10);
    assert_eq!(format(CLASS, Some(empty), PER), Some(vec![]));
}

#[test]
fn imports_are_sorted_only_when_all_of_them_are_selected() {
    let source = "<?php\n\nuse B\\Two;\nuse A\\One;\n\n$x=new One(new Two());\n";
    for (from, to) in [("use B", "Two;"), ("use A", "One;")] {
        let selected = span(source, from, to);
        assert_eq!(format(source, Some(selected), PER), Some(vec![]), "{from}");
    }
    // 一部の `use` と、後の文。
    let result = formatted_in(source, span(source, "use A", "());"), PER);
    assert_eq!(result, source.replace("$x=new", "$x = new"));
    let result = formatted_in(source, span(source, "use B", "One;"), PER);
    assert_eq!(
        result,
        source.replace("B\\Two;\nuse A\\One", "A\\One;\nuse B\\Two")
    );
}

#[test]
fn a_range_covering_the_file_equals_formatting_the_file() {
    let source =
        "<?php\nuse B\\Two;\nuse A\\One;\nclass A{function f(){return new One(new Two);}}\n";
    for options in [PER, PINT] {
        let whole = range(0, source.len());
        assert_eq!(
            formatted_in(source, whole, options),
            formatted(source, options)
        );
    }
}

#[test]
fn a_member_whose_comments_would_be_broken_is_left_as_is() {
    let source = "<?php

class A
{
    public function __construct(
        private B $b,
    ) //  def
    //      decl
    {}

    public function f()
    {
return   1;
    }
}
";
    let expected = source.replace("return   1;", "        return 1;");
    for options in [PER, PINT] {
        let result = formatted(source, options);
        assert_eq!(result, expected);
        assert_eq!(format(&result, None, options), Some(vec![]));
    }
}

#[test]
fn comments_without_leading_asterisks_keep_their_lines() {
    let body = "\nif ($a) {\n      b();\n}\n*/";
    let source = format!("<?php\n\nfunction f()\n{{\n/*{body}\n$c=1;\n}}\n");
    let windows = |text: &str| text.replace('\n', "\r\n");
    for options in [PER, PINT] {
        let result = formatted(&source, options);
        assert!(result.contains(body), "{result}");
        assert!(result.contains("\n    $c = 1;\n"), "{result}");
        let result = formatted(&windows(&source), options);
        assert!(result.contains(&windows(body)), "{result:?}");
        assert!(result.contains("\r\n    $c = 1;\r\n"), "{result:?}");
        assert_eq!(result.matches('\n').count(), result.matches("\r\n").count());
    }
}

#[test]
fn docblocks_are_indented() {
    let source = "<?php\n\nclass A\n{\n/**\n* Doc.\n*/\npublic function f() {}\n}\n";
    for options in [PER, PINT] {
        let result = formatted(source, options);
        assert!(
            result.contains("\n    /**\n     * Doc.\n     */\n    public function f"),
            "{result}"
        );
    }
}

#[test]
fn sources_over_512_kilobytes_are_refused() {
    let sized = |size: usize| {
        let (head, tail) = ("<?php\n\n// ", "\n$a=1;\n");
        let source = [head, &"a".repeat(size - head.len() - tail.len()), tail].concat();
        assert_eq!(source.len(), size);
        source
    };
    let limit = 512 * 1024;
    assert!(format(&sized(limit), None, PER).is_some());
    let over = sized(limit + 1);
    assert_eq!(format(&over, None, PER), None);
    assert_eq!(format(&over, Some(range(0, over.len())), PER), None);
}

#[test]
fn nesting_that_would_take_exponential_time_is_refused() {
    for (opening, innermost, closing) in [
        ("f([", "", "], 1)"),
        ("f(function () { return ", "1", "; }, 1)"),
        ("#[A(", "1", ")] fn() => 1"),
    ] {
        let nested = |depth: usize| {
            let (opening, closing) = (opening.repeat(depth), closing.repeat(depth));
            format!("<?php\n\n$x = {opening}{innermost}{closing};\n")
        };
        for options in [PER, PINT] {
            assert!(!has_errors(&nested(50)), "{opening}");
            assert!(format(&nested(3), None, options).is_some(), "{opening}");
            let started = Instant::now();
            assert_eq!(format(&nested(50), None, options), None, "{opening}");
            assert!(started.elapsed() < Duration::from_secs(5), "{opening}");
        }
    }
}

/// 種の決まった乱数（xorshift）。
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % limit as u64).unwrap()
    }
}

fn has_errors(source: &str) -> bool {
    let arena = LocalArena::new();
    parse(&arena, source.as_bytes()).has_errors()
}

/// 1 つのファイルで、性質が崩れていれば、その説明。
fn check_real_file(path: &Path, source: &str, seed: u64) -> Result<(), String> {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let options = if seed.is_multiple_of(2) { PER } else { PINT };
    let fail = |what: String| Err(format!("{} {:?}: {what}", path.display(), options.style));

    let Some(edits) = format(source, None, options) else {
        return fail("全体の整形が None".to_owned());
    };
    let once = apply(source, &edits);
    if has_errors(&once) {
        return fail("整形すると構文の誤りになる".to_owned());
    }
    match format(&once, None, options) {
        Some(again) if again.is_empty() => {}
        again => {
            let first = again.and_then(|edits| edits.into_iter().next());
            let before = first
                .as_ref()
                .map(|edit| &once[edit.range.start as usize..edit.range.end as usize]);
            return fail(format!("2 度目で変わる: {before:?} -> {first:?}"));
        }
    }

    // 行の区切り。
    let lines: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    for _ in 0..3 {
        let first = random.below(lines.len());
        let last = (first + 1 + random.below(40)).min(lines.len() - 1);
        let selected = range(lines[first], lines[last].max(lines[first]));
        let Some(edits) = format(source, Some(selected), options) else {
            return fail(format!("{selected:?} の整形が None"));
        };
        let is_inside = edits
            .iter()
            .all(|edit| selected.start <= edit.range.start && edit.range.end <= selected.end);
        if !is_inside {
            return fail(format!("{selected:?} を超える編集: {edits:?}"));
        }
        let result = apply(source, &edits);
        let (start, end) = (selected.start as usize, selected.end as usize);
        if !result.starts_with(&source[..start]) || !result.ends_with(&source[end..]) {
            return fail(format!("{selected:?} の外が変わる"));
        }
        if has_errors(&result) {
            return fail(format!("{selected:?} の整形で構文の誤りになる"));
        }
    }
    Ok(())
}

#[test]
fn real_code_is_formatted_stably_and_only_inside_ranges() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let illuminate = "laravel/vendor/laravel/framework/src/Illuminate";
    let mut files = Vec::new();
    for directory in [
        "laravel/app".to_owned(),
        "symfony/src".to_owned(),
        format!("{illuminate}/Support"),
        format!("{illuminate}/Http"),
        format!("{illuminate}/Routing"),
    ] {
        let found = php_files(&fixtures.join(directory))
            .expect("先に各フィクスチャで composer install を実行する");
        assert!(!found.is_empty());
        files.extend(found);
    }
    let failures: Vec<String> = files
        .par_iter()
        .enumerate()
        .filter_map(|(at, path)| {
            if path.to_string_lossy().ends_with(".blade.php") {
                return None;
            }
            let source = fs::read_to_string(path).ok()?;
            check_real_file(path, &source, at as u64).err()
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} 件\n{}",
        failures.len(),
        failures[..failures.len().min(10)].join("\n")
    );
}

/// 整形の要求。`selected` があれば範囲だけ。
fn ask(client: &mut Client, path: &Path, selected: Option<Value>) -> Value {
    let mut params = json!({
        "textDocument": {"uri": uri(path)},
        "options": {"tabSize": 4, "insertSpaces": true},
    });
    let method = match selected {
        Some(selected) => {
            params["range"] = selected;
            "textDocument/rangeFormatting"
        }
        None => "textDocument/formatting",
    };
    client.request(method, &params)
}

/// TextEdit を当てる。列は `is_utf8` でなければ UTF-16。
fn applied(text: &str, edits: &Value, is_utf8: bool) -> String {
    let offset = |position: &Value| {
        let line = position["line"].as_u64().unwrap();
        let column = position["character"].as_u64().unwrap();
        let mut start = 0;
        for _ in 0..line {
            start += text[start..].find('\n').unwrap() + 1;
        }
        let mut units = 0;
        for (at, character) in text[start..].char_indices() {
            if units >= column {
                return start + at;
            }
            units += if is_utf8 {
                character.len_utf8()
            } else {
                character.len_utf16()
            } as u64;
        }
        text.len()
    };
    let edits = edits.as_array().unwrap_or_else(|| panic!("{edits}"));
    let mut result = text.to_owned();
    for edit in edits.iter().rev() {
        let range = &edit["range"];
        result.replace_range(
            offset(&range["start"])..offset(&range["end"]),
            edit["newText"].as_str().unwrap(),
        );
    }
    result
}

/// ASCII だけの行の、`from` から `to` の終わりまで。
fn selection(text: &str, from: &str, to: &str) -> Value {
    let found = span(text, from, to);
    let end = &text[..found.end as usize];
    let (line, column) = place(text, from);
    json!({
        "start": {"line": line, "character": column},
        "end": {
            "line": end.matches('\n').count(),
            "character": end.len() - end.rfind('\n').map_or(0, |at| at + 1),
        },
    })
}

#[test]
fn the_server_formats_the_unsaved_content() {
    let root = project("formatting_unsaved", &[("a.php", "<?php\n\n$disk=1;\n")]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    // 開いていなければ、ディスクの内容。
    let edits = ask(&mut client, &path, None);
    assert_eq!(
        applied("<?php\n\n$disk=1;\n", &edits, false),
        "<?php\n\n$disk = 1;\n"
    );
    let text = "<?php\n\n$edited=2;\n";
    client.did_open(&path, text);
    let edits = ask(&mut client, &path, None);
    assert_eq!(applied(text, &edits, false), "<?php\n\n$edited = 2;\n");
}

#[test]
fn the_server_formats_a_range() {
    let root = project("formatting_range", &[("a.php", CLASS)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, CLASS);
    let selected = selection(CLASS, "public function g", "2;\n}");
    let edits = ask(&mut client, &path, Some(selected));
    assert_eq!(applied(CLASS, &edits, false), ONLY_G);
}

#[test]
fn the_server_answers_no_edits_or_null() {
    let root = project("formatting_null", &[]);
    let mut client = Client::open(&root, &json!({}));
    for (name, text, expected) in [
        ("tidy.php", "<?php\n\n$a = 1;\n", json!([])),
        ("broken.php", "<?php\n\n$a = ;\n", Value::Null),
        ("view.blade.php", "<div>{{ $a }}</div>\n", json!([])),
        ("broken.blade.php", "<div>{{ $a </div>\n", Value::Null),
        ("Envoy.blade.php", "@task('a')\nls\n@endtask\n", Value::Null),
    ] {
        let path = root.join(name);
        client.did_open(&path, text);
        assert_eq!(ask(&mut client, &path, None), expected, "{name}");
    }
    let missing = root.join("missing.php");
    assert_eq!(ask(&mut client, &missing, None), Value::Null);
}

#[test]
fn the_server_formats_blade() {
    let root = project("formatting_blade", &[]);
    let mut client = Client::open(&root, &json!({}));
    let path = root.join("view.blade.php");
    let text = "<ul>\r\n@foreach($a as $b)\r\n<li>{{$b}}</li>\r\n@endforeach\r\n</ul>\r\n";
    client.did_open(&path, text);
    let edits = ask(&mut client, &path, None);
    assert_eq!(
        applied(text, &edits, false),
        "<ul>\r\n    @foreach ($a as $b)\r\n        <li>{{ $b }}</li>\r\n    @endforeach\r\n</ul>\r\n"
    );
    let selected = selection(text, "<li>", "</li>");
    let edits = ask(&mut client, &path, Some(selected));
    assert_eq!(
        applied(text, &edits, false),
        text.replace("<li>{{$b}}", "        <li>{{ $b }}")
    );
}

#[test]
fn the_server_formats_html_with_php() {
    let root = project("formatting_markup", &[]);
    let mut client = Client::open(&root, &json!({}));
    let path = root.join("view.php");
    let text =
        "<ul>\n<?php foreach($a as $b): ?>\n<li><?=$b.'c'?></li>\n<?php endforeach ?>\n</ul>\n";
    client.did_open(&path, text);
    let edits = ask(&mut client, &path, None);
    assert_eq!(
        applied(text, &edits, false),
        "<ul>\n    <?php foreach ($a as $b): ?>\n        <li><?= $b . 'c' ?></li>\n    <?php endforeach ?>\n</ul>\n"
    );
}

#[test]
fn the_server_counts_columns_in_the_negotiated_encoding() {
    let root = project("formatting_encoding", &[]);
    for is_utf8 in [false, true] {
        let encoding = if is_utf8 { "utf-8" } else { "utf-16" };
        let capabilities = json!({"general": {"positionEncodings": [encoding]}});
        let mut client = Client::open(&root, &capabilities);
        let width = |text: &str| {
            if is_utf8 {
                text.len()
            } else {
                text.encode_utf16().count()
            }
        };

        // 改行のない最後の行。
        let path = root.join("whole.php");
        let text = "<?php\n\n$a='日本語😀';";
        client.did_open(&path, text);
        let edits = ask(&mut client, &path, None);
        assert_eq!(
            applied(text, &edits, is_utf8),
            "<?php\n\n$a = '日本語😀';\n",
            "{encoding}"
        );

        // 1 つ目の文の終わりまでの範囲。
        let path = root.join("part.php");
        let first = "/* 日本語😀 */ $a='絵文字😀';";
        let text = format!("<?php\n\n{first}\n$b=2;\n");
        client.did_open(&path, &text);
        let selected = json!({
            "start": {"line": 2, "character": 0},
            "end": {"line": 2, "character": width(first)},
        });
        let edits = ask(&mut client, &path, Some(selected));
        let result = applied(&text, &edits, is_utf8);
        assert!(result.contains("$a = '絵文字😀';"), "{encoding}: {result}");
        assert!(result.ends_with("\n$b=2;\n"), "{encoding}: {result}");
    }
}

const APPLICATION: &str = "<?php\n\nnamespace Illuminate\\Foundation;\n\nclass Application {}\n";
const APPLICATION_PATH: &str = "vendor/laravel/framework/src/Illuminate/Foundation/Application.php";
const JOINED: &str = "<?php\n\n$x = $a . $b;\n";

/// 開いて整形した結果が Pint なら `true`、PER-CS なら `false`。
fn is_pint(client: &mut Client, path: &Path) -> bool {
    // どちらの書き方とも違う内容。
    let text = "<?php\n\n$x = $a  .  $b;\n";
    client.did_open(path, text);
    let edits = ask(client, path, None);
    match applied(text, &edits, false).as_str() {
        "<?php\n\n$x = $a.$b;\n" => true,
        JOINED => false,
        other => panic!("{other}"),
    }
}

#[test]
fn each_application_gets_its_own_style() {
    let application = format!("framework/{APPLICATION_PATH}");
    let root = project(
        "formatting_apps",
        &[
            ("boot/bootstrap/app.php", "<?php\n\nreturn 1;\n"),
            (&application, APPLICATION),
        ],
    );
    let mut client = Client::open(&root, &json!({}));
    for (name, expected) in [
        ("boot/a.php", true),
        ("boot/src/deep/a.php", true),
        ("framework/a.php", true),
        ("framework/src/a.php", true),
        ("plain/a.php", false),
        ("a.php", false),
    ] {
        assert_eq!(is_pint(&mut client, &root.join(name)), expected, "{name}");
    }
}

#[test]
fn workspace_folders_do_not_share_a_style() {
    let laravel = project(
        "formatting_folder_laravel",
        &[(APPLICATION_PATH, APPLICATION)],
    );
    let plain = project("formatting_folder_plain", &[]);
    for folders in [[&laravel, &plain], [&plain, &laravel]] {
        let mut client = Client::start();
        let listed: Vec<Value> = folders
            .iter()
            .map(|folder| json!({"uri": uri(folder), "name": "a"}))
            .collect();
        client.request(
            "initialize",
            &json!({
                "processId": null,
                "rootUri": uri(folders[0]),
                "workspaceFolders": listed,
                "capabilities": {},
            }),
        );
        client.notify("initialized", &json!({}));
        assert!(is_pint(&mut client, &laravel.join("a.php")));
        assert!(!is_pint(&mut client, &plain.join("a.php")));
    }
}

#[test]
fn unsaved_documents_use_pint_only_when_laravel_is_indexed() {
    let laravel: PathBuf = project(
        "formatting_untitled_laravel",
        &[(APPLICATION_PATH, APPLICATION)],
    );
    let plain = project("formatting_untitled_plain", &[]);
    for (root, expected) in [(laravel, true), (plain, false)] {
        let mut client = Client::open(&root, &json!({}));
        let path = Path::new("untitled:Untitled-1");
        assert_eq!(is_pint(&mut client, path), expected, "{}", root.display());
    }
}
