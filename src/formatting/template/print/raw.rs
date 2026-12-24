//! 中身を HTML として読まない要素。
//!
//! `<script>` と `<style>` の中身は、タグの 1 段内側に並べる。空白に意味があるかもしれない所
//! （[`scan`]）と、読めないものは、書かれたまま残す。

mod scan;
mod script;
mod style;

use std::ops::Range;

use super::element;
use crate::formatting::template::display;
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Attribute, Part, Raw, Tag};
use scan::Scanner;
pub use style::is_plain;

pub fn raw<'a>(layout: &mut Layout<'a>, tag: &Tag<'a>, raw: Raw<'a>) {
    element::opening(layout, tag);
    if display::is_preformatted(tag.name) {
        layout.verbatim(raw.text);
    } else if !raw.text.trim().is_empty() {
        inside(layout, tag, raw);
    }
    element::closing(layout, display::fixed(tag.name));
}

fn inside<'a>(layout: &mut Layout<'a>, tag: &Tag<'a>, raw: Raw<'a>) {
    if language(tag) == Some(Language::Style)
        && let Some(sheet) = style::read(raw)
    {
        layout.indent(|layout| sheet.print(layout));
        layout.hard_line();
        return;
    }
    let Some(lines) = lines(tag, raw) else {
        layout.verbatim(raw.text);
        return;
    };
    // タグと同じ行から始まるものは、字下げが分からない。
    let is_after_tag = !raw.text[..raw.text.len() - raw.text.trim_start().len()].contains('\n');
    let known = &lines[usize::from(is_after_tag)..];
    let common = scan::common_indent(known.iter().copied());
    layout.indent(|layout| {
        for (at, line) in lines.iter().enumerate() {
            layout.hard_line();
            let is_known = at > 0 || !is_after_tag;
            layout.verbatim(if is_known {
                scan::without(line, common)
            } else {
                scan::trim(line)
            });
        }
    });
    layout.hard_line();
}

/// 字下げを変えてよい行ごとに分けた中身。前後の空行は除く。中身が読めなければ `None`。
pub fn lines<'a>(tag: &Tag, raw: Raw<'a>) -> Option<Vec<&'a str>> {
    let mut scanner = Scanner::new(raw);
    match language(tag)? {
        Language::Script => script::code(&mut scanner)?,
        Language::Markup => script::markup(&mut scanner)?,
        Language::Style => {
            style::strings(&mut scanner)?;
        }
    }
    let mut lines = scanner.finish().lines(0..raw.text.len());
    let is_blank = |line: &&str| scan::trim(line).is_empty();
    lines.truncate(lines.len() - lines.iter().rev().take_while(|line| is_blank(line)).count());
    lines.drain(..lines.iter().take_while(|line| is_blank(line)).count());
    Some(lines)
}

/// CSS の中の文字列の範囲。読めなければ `None`。
pub fn strings(raw: Raw) -> Option<Vec<Range<usize>>> {
    style::strings(&mut Scanner::new(raw))
}

pub fn is_style(tag: &Tag) -> bool {
    display::fixed(tag.name).eq_ignore_ascii_case("style")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    /// JavaScript と JSON。
    Script,
    /// `text/x-template` などの HTML。
    Markup,
    Style,
}

/// 中身の言語。空白の意味が分からないもの（Markdown など）は `None`。
fn language(tag: &Tag) -> Option<Language> {
    let mut written = None;
    for attribute in &tag.attributes {
        if let Attribute::Plain { name, value } = attribute {
            if name.eq_ignore_ascii_case("type") {
                written = match value.as_ref().map(|value| value.parts.as_slice()) {
                    None | Some([]) => None,
                    Some([Part::Text(text)]) => Some(text.trim().to_ascii_lowercase()),
                    Some(_) => return None,
                };
            } else if name.eq_ignore_ascii_case("lang") {
                return None;
            }
        }
    }
    let written = written.unwrap_or_default();
    if is_style(tag) {
        return ["", "text/css", "text/tailwindcss"]
            .contains(&written.as_str())
            .then_some(Language::Style);
    }
    let is_script = ["", "module", "importmap", "speculationrules", "text/babel"]
        .contains(&written.as_str())
        || ["javascript", "ecmascript", "json"]
            .iter()
            .any(|end| written.ends_with(end));
    let is_markup = ["template", "html", "handlebars", "mustache"]
        .iter()
        .any(|part| written.contains(part));
    if is_script {
        Some(Language::Script)
    } else {
        is_markup.then_some(Language::Markup)
    }
}
