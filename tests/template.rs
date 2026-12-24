//! HTML に PHP か Blade を書いたものの整形。
//!
//! Pint の例のうち、通るものを `template/<分類>.txt` に並べてあり、後退すると失敗する。`UPDATE_PASSING=1` で
//! 書き直す。違いは、`SHOW_FAILURES=<名前の一部>` と `-- --nocapture` で見る。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs};

use php_taso_lsp::formatting::template::{format, is_left_alone};
use php_taso_lsp::formatting::{Options, Style};
use rayon::prelude::*;

#[path = "template/php.rs"]
mod php;

#[path = "template/attributes.rs"]
mod attributes;
#[path = "template/blocks.rs"]
mod blocks;
#[path = "template/inline.rs"]
mod inline;
#[path = "template/raw.rs"]
mod raw;
#[path = "template/rendered.rs"]
mod rendered;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn entries(directory: &Path) -> Vec<PathBuf> {
    let read = fs::read_dir(directory).unwrap_or_else(|error| panic!("{directory:?}: {error}"));
    let mut entries: Vec<_> = read.map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    entries
}

/// `directory` の下の、整形前の例。
fn examples(directory: &Path) -> Vec<PathBuf> {
    let found = entries(directory).into_iter().flat_map(|path| {
        if path.is_dir() {
            return examples(&path);
        }
        let is_example = path.extension().is_some_and(|extension| extension == "php");
        is_example.then_some(path).into_iter().collect()
    });
    found.collect()
}

const PINT: Options = Options {
    style: Style::Pint,
    tab_width: 4,
    uses_tabs: false,
};

const TABS: Options = Options {
    uses_tabs: true,
    ..PINT
};

fn blade(source: &str) -> Option<String> {
    format(source, true, PINT)
}

/// 違う行だけを、`-`（期待）と `+`（結果）で並べる。
fn differences(expected: &str, actual: &str) -> String {
    let (expected, actual): (Vec<_>, Vec<_>) =
        (expected.lines().collect(), actual.lines().collect());
    let same = expected
        .iter()
        .zip(&actual)
        .take_while(|(a, b)| a == b)
        .count();
    let mut text = String::new();
    for line in expected.iter().skip(same).take(12) {
        writeln!(text, "- {line}").unwrap();
    }
    for line in actual.iter().skip(same).take(12) {
        writeln!(text, "+ {line}").unwrap();
    }
    text
}

#[test]
fn the_examples_of_pint_that_passed_still_pass() {
    let shown = env::var("SHOW_FAILURES").ok();
    let (mut passed, mut total) = (0, 0);
    let mut regressions = Vec::new();
    for group in entries(&root().join("tests/fixtures/pint/blade")) {
        let name = group.file_name().unwrap().to_str().unwrap().to_owned();
        let mut passing = String::new();
        let list = root().join(format!("tests/template/{name}.txt"));
        let before = fs::read_to_string(&list).unwrap_or_default();
        let (mut group_passed, mut group_total) = (0, 0);
        for path in examples(&group) {
            let example = path.strip_prefix(&group).unwrap().to_str().unwrap();
            let example = example.strip_suffix(".blade.php").unwrap();
            group_total += 1;
            let source = fs::read_to_string(&path).unwrap();
            let expected = fs::read_to_string(path.with_extension("php.expected")).unwrap();
            let actual = if is_left_alone(&path) {
                Some(source)
            } else {
                blade(&source)
            };
            if actual.as_ref() == Some(&expected) {
                group_passed += 1;
                writeln!(passing, "{example}").unwrap();
                continue;
            }
            let full = format!("{name}/{example}");
            if shown.as_ref().is_some_and(|shown| full.contains(shown)) {
                let actual = actual.as_deref().unwrap_or("（整形しない）");
                println!("== {full}\n{}", differences(&expected, actual));
            }
            if before.lines().any(|line| line == example) {
                regressions.push(full);
            }
        }
        println!("{name}: {group_passed}/{group_total}");
        passed += group_passed;
        total += group_total;
        if env::var_os("UPDATE_PASSING").is_some() {
            fs::write(&list, passing).unwrap();
        }
    }
    println!("合計: {passed}/{total}");
    if env::var_os("UPDATE_PASSING").is_none() {
        assert!(regressions.is_empty(), "通らなくなった: {regressions:?}");
    }
}

#[test]
fn formatted_examples_do_not_change_again() {
    let mut changed = Vec::new();
    for path in examples(&root().join("tests/fixtures/pint/blade")) {
        let once = blade(&fs::read_to_string(&path).unwrap());
        if once
            .as_ref()
            .is_some_and(|once| blade(once).as_ref() != Some(once))
        {
            changed.push(path);
        }
    }
    assert!(changed.is_empty(), "{changed:#?}");
}

#[test]
fn formatted_examples_show_the_same_spaces() {
    for path in examples(&root().join("tests/fixtures/pint/blade")) {
        let source = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        if let Some(formatted) = blade(&source) {
            assert_eq!(rendered::difference(&source, &formatted), None, "{path:?}");
        }
    }
}

/// 1 か所の読み違いで、ファイルの全体が整形されなくなる。字下げのないものでも確かめる。
#[test]
fn every_example_is_formatted() {
    for path in examples(&root().join("tests/fixtures/pint/blade")) {
        let source = fs::read_to_string(&path).unwrap();
        let flat: String = source
            .lines()
            .map(|line| line.trim_start().to_owned() + "\n")
            .collect();
        for source in [source, flat] {
            let once = blade(&source).unwrap_or_else(|| panic!("{}", path.display()));
            assert_eq!(blade(&once), Some(once), "{}", path.display());
        }
    }
}

#[test]
fn repeated_unfinished_parts_do_not_take_long() {
    let parts = [
        "<",
        "</",
        "<a ",
        "<li>",
        "<div>",
        "</div>",
        "{{",
        "{{ $a }}",
        "@x(",
        "@x(1",
        "@if(1) ",
        "@if(1) @endif",
        "@section('a') ",
        "@else ",
        "@endx ",
        "<?php ",
        "<?php if (1) { ?>",
        "<?= 1",
        "<a @x( ",
        "<a {{ $a }}",
        "<a b='",
        "<script>",
        "<{{ $a }} ",
        "@@",
        "@{{",
        "<!--",
        "a ",
        "\n",
        "@php ",
        "@switch(1) @case(1) ",
        "<b>a</b>",
        "<p @x ",
        "{{ !$a }}",
        "{{ [",
        "{{ $a\n->b }}",
        "@if(!$a",
        "@php $a=1; @endphp",
        "@php\n$a=1;\n@endphp",
        "<?php $a=1; ?>",
        "<div></a>",
        "<li><p>",
        "<tr><td>",
        "a@if(1)b@endif",
        "a{{--a--}}",
        "@if(1)@if(1)",
        "@if(1)x@endif",
        "@foreach(1){{----}}@endforeach",
        "a@if(1)<b>@if(1) @endif</b>@endif",
        "{{--\n--}}",
        "<!--[if a]> b <![endif]-->",
        "<?php switch (1) { ?><?php case 1: ?><?php } ?>",
        "<?php if (1) { // ( ?>",
    ];
    parts.par_iter().for_each(|part| {
        does_not_take_long(part, &part.repeat(200_000 / part.len()));
    });
}

#[test]
fn repeated_parts_in_scripts_and_styles_do_not_take_long() {
    let parts = [
        "`",
        "`${",
        "${`",
        "'",
        "\"a\" ",
        "/",
        ")/",
        ")/[",
        ")/\\/",
        "/*",
        "/* a\n*/",
        "//",
        "//\n",
        "{",
        "}",
        "{{",
        "{{ $a }}",
        "{{ 'a\n' }}\n",
        "@if(1) ",
        "@if(1) @endif ",
        "@endif ",
        "@x(",
        "@php ",
        "@verbatim ",
        "<?= 1 ?>\n",
        "<?php ",
        "a{",
        "a{}",
        "a:b;",
        "a:b\n",
        "a,",
        "a,\n",
        "a{b:url(",
        "url(a)",
        "(",
        "\\\n",
        "<a ",
        "<a b='",
        "<a :b='`\n`'>",
        "<pre>",
        "<pre></pre>",
        "<!--",
        "\n",
        " ",
        " a\n",
        "@media{",
        "é",
    ];
    for open in [
        "<script>",
        "<script type='text/x-template'>",
        "<style>",
        "<style>a{",
    ] {
        let close = if open.starts_with("<style") {
            "</style>"
        } else {
            "</script>"
        };
        parts.par_iter().for_each(|part| {
            let inside = part.repeat(50_000 / part.len());
            does_not_take_long(&format!("{open}{part}"), &format!("{open}{inside}{close}"));
        });
    }
}

fn does_not_take_long(name: &str, source: &str) {
    let began = Instant::now();
    for is_blade in [true, false] {
        // 答えは問わない。
        let _ = format(source, is_blade, PINT);
    }
    let elapsed = began.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{name}: {elapsed:?}");
}
