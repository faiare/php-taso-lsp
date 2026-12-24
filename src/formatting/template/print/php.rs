//! PHP の断片。
//!
//! 式（`{{ … }}` とディレクティブの引数）は、書かれた改行を残して、行の中だけを整える（[`expression`]）。
//! 文（`@php` と `<?php … ?>`）は、PHP のファイルと同じに並べる（[`statements`]）。整形すると字句が変わるものと
//! 読めないものは、書かれたまま残す。

mod expression;
mod settled;
mod statements;

use std::borrow::Cow;

use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Echo, Island};
use expression::Place;

/// `code` を整形した式。1 行に書いたものは、長くても 1 行のまま。複数行なら、2 行目からの字下げは、最初の行から
/// 数えて 4 桁ずつ。引用符の種類が変わることがある。
#[expect(dead_code, reason = "属性の値の `:name=\"式\"` に使う")]
pub fn expression(code: &str) -> Cow<'_, str> {
    let code = code.trim();
    let Some(lines) = expression::format(code, Place::Own) else {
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
    let body = echo.body.trim();
    let lines = expression::format(echo.body, Place::Own);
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

/// ディレクティブの引数。括弧は含まない。
pub fn arguments<'a>(layout: &mut Layout<'a>, arguments: &'a str) {
    match expression::format(arguments, Place::Arguments) {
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
            match expression::format(body, Place::Statement) {
                Some(lines) => layout.lines(lines),
                None => layout.text(body),
            }
        }
        layout.text(" ?>");
        return;
    }
    let Some(lines) = statements::format(body) else {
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
        && let Some(lines) = expression::format(code, Place::Statement)
    {
        layout.text(" ");
        layout.lines(lines);
        layout.text(" ");
    } else if body.contains('\n')
        && let Some(lines) = statements::format(code)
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
