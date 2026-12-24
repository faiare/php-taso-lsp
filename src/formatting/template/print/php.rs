//! PHP の断片。
//!
//! 式（`{{ … }}` とディレクティブの引数）は、書かれた改行を残して、行の中だけを整える（[`expression`]）。
//! 演算子の書き方は PHP のファイルと同じで、Pint では、`{{ … }}` の `.` と `!` の空白だけは書かれたままにする。
//! 文（`@php` と `<?php … ?>`）は、PHP のファイルと同じに並べる（[`statements`]）。整形すると字句が変わるものと
//! 読めないものは、書かれたまま残す。

mod expression;
mod settled;
mod statements;

use std::borrow::Cow;

use mago_syntax::token::TokenKind as T;

use crate::formatting::Style;
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tokens::scripting;
use crate::formatting::template::tree::{Echo, Island};
use expression::Place;

/// 属性の値の `code` を整形した式。1 行に書いたものは、長くても 1 行のまま。複数行なら、2 行目からの字下げは、最初の行から
/// 数えて 4 桁ずつ。引用符の種類が変わることがある。
pub fn expression(code: &str, style: Style) -> Cow<'_, str> {
    if ends_in_comment(code) {
        return Cow::Borrowed(code);
    }
    let code = code.trim();
    let Some(lines) = expression::format(code, Place::Attribute, style) else {
        return Cow::Borrowed(code);
    };
    let mut text = String::new();
    for (at, line) in lines.iter().enumerate() {
        if at > 0 {
            text.push('\n');
            text.extend(std::iter::repeat_n(' ', line.level * 4));
        }
        text.push_str(&line.text);
    }
    Cow::Owned(text)
}

pub fn echo<'a>(layout: &mut Layout<'a>, echo: Echo<'a>) {
    layout.text(echo.open);
    if ends_in_comment(echo.body) {
        layout.verbatim(echo.body);
        layout.text(echo.close);
        return;
    }
    let body = echo.body.trim();
    let lines = expression::format(echo.body, Place::Echo, layout.style());
    match lines {
        Some(lines) if lines.len() > 1 => {
            layout.indent(|layout| {
                layout.hard_line();
                layout.lines(lines);
            });
            layout.hard_line();
        }
        Some(lines) => {
            layout.text(" ");
            if lines[0].text.contains('\n') {
                layout.break_open();
            }
            layout.lines(lines);
            // `<?= $a // 説明 ?>` の後ろには、空白があってもよい。
            layout.text(" ");
        }
        None if body.is_empty() => {}
        None => {
            layout.text(" ");
            layout.verbatim(body);
            layout.text(" ");
        }
    }
    layout.text(echo.close);
}

/// 行末のコメントの後ろの改行で終わるか。改行を消すと、後ろまでコメントになる。
fn ends_in_comment(code: &str) -> bool {
    let body = code.trim_end();
    code[body.len()..].contains('\n')
        && body
            .rsplit('\n')
            .next()
            .is_some_and(|line| line.contains("//") || line.contains('#'))
        && scripting(body).is_none_or(|tokens| {
            tokens
                .last()
                .is_some_and(|last| matches!(last.kind, T::SingleLineComment | T::HashComment))
        })
}

/// ディレクティブの引数。括弧は含まない。
pub fn arguments<'a>(layout: &mut Layout<'a>, arguments: &'a str) {
    match expression::format(arguments, Place::Arguments, layout.style()) {
        Some(lines) => layout.lines(lines),
        // 行末のコメントの後ろの改行を消すと、`)` までコメントになる。
        None if arguments.contains('\n') => layout.hugged(arguments),
        None => layout.hugged(arguments.trim()),
    }
}

/// `<?php … ?>`。
pub fn island<'a>(layout: &mut Layout<'a>, island: Island<'a>) {
    layout.text("<?php");
    let body = island.body.trim();
    let start = island.body.len() - island.body.trim_start().len();
    let is_line = !body.contains('\n') && !island.body[..start].contains('\n');
    if is_line && island.is_closed {
        if !body.is_empty() {
            layout.text(" ");
            match expression::format(body, Place::Statement, layout.style()) {
                Some(lines) => layout.lines(lines),
                None => layout.text(body),
            }
        }
        layout.text(" ?>");
        return;
    }
    let Some(lines) = statements::format(body, layout.style()) else {
        // 最初の行の改行も含めて、書かれたまま残す。
        if island.is_closed {
            layout.verbatim(island.body);
            layout.text("?>");
        } else {
            layout.verbatim(island.body.trim_end());
        }
        return;
    };
    layout.blank_line();
    layout.lines(lines);
    if !island.is_closed {
        return;
    }
    let end = &island.body[start + body.len()..];
    match end.matches('\n').count() {
        0 => layout.text(" "),
        1 => layout.hard_line(),
        _ => layout.blank_line(),
    }
    layout.text("?>");
}

/// `@php … @endphp`。
pub fn block<'a>(layout: &mut Layout<'a>, body: &'a str) {
    layout.text("@php");
    let code = body.trim();
    if code.is_empty() {
        layout.text(" ");
    } else if !body.contains('\n')
        && let Some(lines) = expression::format(code, Place::Statement, layout.style())
    {
        layout.text(" ");
        layout.lines(lines);
        layout.text(" ");
    } else if body.contains('\n')
        && let Some(lines) = statements::format(code, layout.style())
    {
        layout.indent(|layout| {
            layout.hard_line();
            layout.lines(lines);
        });
        layout.hard_line();
    } else {
        layout.verbatim(body);
    }
    layout.text("@endphp");
}
