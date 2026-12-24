//! 属性の値。

use std::borrow::Cow;

use super::code::{self, Item, Line, Place};
use crate::formatting::template::kind::{Kind, Language, kind};
use crate::formatting::template::layout::Layout;
use crate::formatting::template::print::{block, php};
use crate::formatting::template::tree::{Part, Tag, Value};

/// 字下げの段で表す深さの上限。残りは空白で表す。
const MAX_LEVELS: usize = 20;

/// 引用符も含めた値。
pub fn value<'a>(layout: &mut Layout<'a>, tag: &Tag<'a>, name: &str, value: &Value<'a>) {
    let quote = quote(value);
    layout.text(quote);
    match kind(tag, name, value) {
        // 引用符がなければ、空白を足せない。
        _ if quote.is_empty() => literal(layout, &value.parts),
        Kind::Text => literal(layout, &value.parts),
        Kind::Names => names(layout, &value.parts),
        // 1 行の式。`"` を含まない値は、整形しても `"` を含まない。
        Kind::Code(Language::Php)
            if let [Part::Text(text)] = value.parts[..]
                && quote == "\""
                && !text.trim().is_empty()
                && !text.trim().contains('\n') =>
        {
            layout.text(php::expression(text.trim(), layout.style()));
        }
        Kind::Code(language) => {
            if !is_changeable(&value.parts, language) {
                literal(layout, &value.parts);
            } else if let Some(lines) = code::lines(&value.parts, language, layout.tab_width()) {
                place(layout, &lines);
            } else {
                literal(layout, &value.parts);
            }
        }
    }
    layout.text(quote);
}

/// 改行を含めて並べることになるか。
pub fn is_tall(tag: &Tag, name: &str, value: &Value) -> bool {
    let kind = kind(tag, name, value);
    let is_line = |text: &str| text.contains('\n');
    let is_tall = value.parts.iter().any(|part| match part {
        Part::Text(text) => kind != Kind::Names && is_line(text),
        Part::Echo(echo) => is_line(echo.body.trim()),
        Part::Directive(directive) => directive
            .arguments
            .is_some_and(|arguments| is_line(arguments.trim())),
        Part::Other(text) => is_line(text),
    });
    // コードでは、空白だけの値は空になる。
    let is_empty = |part: &Part| matches!(part, Part::Text(text) if text.trim().is_empty());
    is_tall && !(matches!(kind, Kind::Code(_)) && value.parts.iter().all(is_empty))
}

/// 囲む引用符。`"` に揃える。
fn quote(value: &Value) -> &'static str {
    // PHP の出力には、`"` があるかもしれない。
    let is_fixed = value.parts.iter().any(|part| match part {
        Part::Text(text) => text.contains('"'),
        _ => true,
    });
    match value.quote {
        Some('\'') if is_fixed => "'",
        None if is_fixed => "",
        _ => "\"",
    }
}

/// 書かれたとおりの値。中の `{{ … }}` とディレクティブだけを揃える。
fn literal<'a>(layout: &mut Layout<'a>, parts: &[Part<'a>]) {
    for item in parts {
        part(layout, *item);
    }
}

fn part<'a>(layout: &mut Layout<'a>, part: Part<'a>) {
    match part {
        Part::Text(text) | Part::Other(text) => layout.literal(text),
        Part::Echo(echo) => php::echo(layout, echo),
        Part::Directive(directive) => block::directive(layout, directive),
    }
}

/// 空白で区切った名前を、1 つずつの空白で並べる。
fn names<'a>(layout: &mut Layout<'a>, parts: &[Part<'a>]) {
    let last = parts.len().saturating_sub(1);
    for (at, item) in parts.iter().enumerate() {
        let Part::Text(text) = item else {
            part(layout, *item);
            continue;
        };
        let text = if at == 0 {
            text.trim_ascii_start()
        } else {
            text
        };
        let text = if at == last {
            text.trim_ascii_end()
        } else {
            text
        };
        layout.text(single_spaced(text));
    }
}

/// 続いた空白を、1 つの空白にする。
fn single_spaced(text: &str) -> Cow<'_, str> {
    let is_spaced = |pair: &[u8]| pair[0].is_ascii_whitespace() && pair[1].is_ascii_whitespace();
    let has_other = |byte: u8| byte.is_ascii_whitespace() && byte != b' ';
    if !text.bytes().any(has_other) && !text.as_bytes().windows(2).any(is_spaced) {
        return Cow::Borrowed(text);
    }
    let mut spaced = String::with_capacity(text.len());
    for next in text.chars() {
        if !next.is_ascii_whitespace() {
            spaced.push(next);
        } else if !spaced.ends_with(' ') {
            spaced.push(' ');
        }
    }
    Cow::Owned(spaced)
}

/// 行に分けて読む必要があるか。
fn is_changeable(parts: &[Part], language: Language) -> bool {
    let has = |written: char| {
        let mut parts = parts.iter();
        parts.any(|part| matches!(part, Part::Text(text) if text.contains(written)))
    };
    let is_space = |text: &str| text.trim().len() < text.len();
    let has_edge = [parts.first(), parts.last()]
        .into_iter()
        .flatten()
        .any(|part| matches!(part, Part::Text(text) if is_space(text)));
    has_edge || has('\n') || language == Language::Script && has('!')
}

/// 行を並べる。
///
/// ```text
/// x-data="{            @click="
///     open: false,         save()
/// }"                       close()
///                      "
/// ```
fn place<'a>(layout: &mut Layout<'a>, lines: &[Line<'a>]) {
    let is_written = |line: &Line| !line.is_blank();
    let Some(first) = lines.iter().position(is_written) else {
        return;
    };
    let last = lines.iter().rposition(is_written).unwrap_or(first);
    let is_apart = first > 0;
    let base = |place: Place| {
        let same = lines[1..].iter().filter(|line| line.place == place);
        let written = same.filter(|line| !line.is_blank());
        written.map(|line| line.columns).min().unwrap_or(0)
    };
    let (outer, inner) = (base(Place::Outer), base(Place::Inner));
    let mut follows_blank = false;
    for (at, line) in lines.iter().enumerate().take(last + 1).skip(first) {
        if line.is_blank() {
            follows_blank = true;
            continue;
        }
        if at == 0 {
            items(layout, line);
            continue;
        }
        let (level, columns) = match line.place {
            Place::Outer => (0, line.columns - outer),
            Place::Inner => (1, line.columns - inner),
            Place::Fixed => {
                layout.literal("\n");
                items(layout, line);
                continue;
            }
        };
        let deeper = (columns / layout.tab_width().max(1)).min(MAX_LEVELS);
        let rest = columns - deeper * layout.tab_width();
        indented(layout, level + deeper, &mut |layout| {
            if follows_blank {
                layout.blank_line();
            } else {
                layout.hard_line();
            }
            layout.text(" ".repeat(rest));
            items(layout, line);
        });
        follows_blank = false;
    }
    if is_apart || last + 1 < lines.len() {
        layout.hard_line();
    }
}

fn indented<'a>(layout: &mut Layout<'a>, levels: usize, inside: &mut dyn FnMut(&mut Layout<'a>)) {
    if levels == 0 {
        inside(layout);
    } else {
        layout.indent(|layout| indented(layout, levels - 1, inside));
    }
}

fn items<'a>(layout: &mut Layout<'a>, line: &Line<'a>) {
    for item in &line.items {
        match item {
            Item::Text(text) => layout.text(*text),
            Item::Part(written) => part(layout, *written),
            Item::Space => layout.text(" "),
        }
    }
}
