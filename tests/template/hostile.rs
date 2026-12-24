//! 書かれ方の悪いテンプレート。
//!
//! `hostile.txt` の断片（`%%` で区切る）を、いろいろな所に置く。Pint の例も、字下げや改行を崩して確かめる。どれも
//! 整形でき、もう 1 度整形しても変わらず、画面に出る空白が同じでなければならない。

use std::fs;

use php_taso_lsp::formatting::template::format;
use php_taso_lsp::formatting::{Options, Style};
use rayon::prelude::*;

use super::{PINT, TABS, examples, rendered, root};

/// `%` に断片を置く。
const PLACES: [&str; 20] = [
    "%",
    "<div>\n%\n</div>",
    "<div>%</div>",
    "<p>text % more</p>",
    "@if($a)\n%\n@else\n%\n@endif",
    "<ul><li>%</li><li>\n%</li></ul>",
    "<x-a>\n<x-slot:b>\n%\n</x-slot>\n</x-a>",
    "<span>a</span>%<b>c</b>",
    "<table><tr><td>%</td></tr></table>",
    "<?php if ($a): ?>\n%\n<?php endif ?>",
    "@foreach($a as $b) % @endforeach",
    "<head>\n%\n</head>",
    "a % b",
    "a\n%\nb",
    "a%b",
    "<b>\n%\n</b>",
    "<b>c</b> %\n<i>d</i>",
    "{{ $z }}\n\n%\n\n{{ $y }}",
    "<button>%</button>%",
    "<?php $this->start('a'); ?>\n%\n<?php $this->end() ?>",
];

const PER: Options = Options {
    style: Style::Per,
    ..PINT
};

/// 守られていないこと。
fn problem(source: &str, is_blade: bool, options: Options) -> Option<String> {
    let Some(once) = format(source, is_blade, options) else {
        return Some("整形しない".to_owned());
    };
    if let Some(difference) = rendered::difference(&source.replace("\r\n", "\n"), &once) {
        return Some(format!("画面の空白: {difference}"));
    }
    match format(&once, is_blade, options) {
        Some(twice) if twice == once => None,
        Some(twice) => Some(format!("もう 1 度変わる:\n{once}\n---\n{twice}")),
        None => Some(format!("2 度目に整形しない:\n{once}")),
    }
}

fn expect_none(problems: &[String]) {
    let shown: Vec<_> = problems.iter().take(5).map(String::as_str).collect();
    assert!(
        problems.is_empty(),
        "{} 件:\n{}",
        problems.len(),
        shown.join("\n\n")
    );
}

#[test]
fn hostile_parts_are_formatted_anywhere() {
    let parts: Vec<_> = include_str!("hostile.txt")
        .split("\n%%\n")
        .map(|part| part.trim_matches('\n'))
        .collect();
    let problems = parts.par_iter().flat_map_iter(|part| {
        PLACES.into_iter().flat_map(move |place| {
            let source = place.replace('%', part) + "\n";
            let sources = [
                (source.replace('\n', "\r\n"), PER),
                (source.replace('\n', "\n   "), TABS),
                (source, PINT),
            ];
            sources.into_iter().filter_map(move |(source, options)| {
                let found = problem(&source, true, options)?;
                Some(format!("{part:?} を {place:?} に: {found}"))
            })
        })
    });
    expect_none(&problems.collect::<Vec<_>>());
}

#[test]
fn examples_are_formatted_however_they_are_written() {
    let lines = |source: &str, change: fn(usize, &str) -> String| -> String {
        let lines = source.lines().enumerate();
        lines.map(|(at, line)| change(at, line) + "\n").collect()
    };
    let paths = examples(&root().join("tests/fixtures/pint/blade"));
    let problems = paths.par_iter().flat_map_iter(|path| {
        let source = fs::read_to_string(path).unwrap();
        let written = [
            (
                "字下げなし",
                lines(&source, |_, line| line.trim_start().to_owned()),
            ),
            (
                "字下げがばらばら",
                lines(&source, |at, line| " ".repeat(at % 7) + line.trim_start()),
            ),
            ("空行を挟む", source.replace('\n', "\n\n\n")),
            ("要素を詰める", packed(&source)),
            ("CRLF", source.replace('\n', "\r\n")),
            ("両端の空白なし", source.trim().to_owned()),
            ("そのまま", source),
        ];
        written.into_iter().filter_map(move |(name, source)| {
            let found = problem(&source, true, PINT)?;
            Some(format!("{} ({name}): {found}", path.display()))
        })
    });
    expect_none(&problems.collect::<Vec<_>>());
}

/// タグとタグの間の空白を除いたもの。
fn packed(source: &str) -> String {
    let mut packed = String::new();
    let mut rest = source;
    while let Some(at) = rest.find('>') {
        packed.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        let next = rest.trim_start();
        if next.starts_with('<') && !packed.ends_with("?>") && !packed.ends_with("->") {
            rest = next;
        }
    }
    packed + rest
}
