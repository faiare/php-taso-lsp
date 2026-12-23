//! 構文の誤り。

use mago_syntax::cst::Program;
use mago_syntax::error::{Expected, ParseError, SyntaxError};
use mago_syntax::token::TokenKind;

use super::{Diagnostic, Kind};
use crate::parse::TextRange;

/// 最初の誤り。
///
/// 後のものは、最初の誤りから連なったものかどうかを見分けられない。PHP も、最初の 1 つだけを知らせる。
pub(super) fn first_error(program: &Program) -> Option<Diagnostic> {
    let error = program
        .errors
        .iter()
        .min_by_key(|error| TextRange::of(*error).start)?;
    let (range, message) = match error {
        // PHP では動く。
        ParseError::RecursionLimitExceeded(_)
        | ParseError::SyntaxError(SyntaxError::RecursionLimitExceeded(..)) => return None,
        ParseError::UnexpectedToken(expected, _, span) => match missing(expected) {
            Some(token) => (
                before(program, span.start.offset),
                format!("`{token}` がありません"),
            ),
            None => {
                let range = TextRange::of(span);
                let written = &program.source_text[range.start as usize..range.end as usize];
                let written = String::from_utf8_lossy(written);
                let line = written.lines().next().unwrap_or_default();
                (range, format!("ここに `{line}` は書けません"))
            }
        },
        ParseError::UnexpectedEndOfFile(expected, _, position) => {
            let message = match missing(expected) {
                Some(token) => format!("`{token}` がないまま、ファイルが終わっています"),
                None => ENDED.into(),
            };
            (before(program, position.offset), message)
        }
        ParseError::UnclosedLiteralString(_, span) => {
            (TextRange::of(span), "文字列が閉じられていません".into())
        }
        ParseError::SyntaxError(SyntaxError::UnexpectedEndOfFile(_, position)) => {
            (before(program, position.offset), ENDED.into())
        }
        ParseError::SyntaxError(error) => (
            whole_character(program.source_text, TextRange::of(error)),
            "ここにこの文字は書けません".into(),
        ),
    };
    Some(Diagnostic {
        range,
        kind: Kind::Syntax,
        message,
    })
}

const ENDED: &str = "書きかけのまま、ファイルが終わっています";

/// 書き忘れとみなせる記号。
fn missing(expected: &Expected) -> Option<&'static str> {
    let kinds = expected.kinds();
    if kinds.contains(&TokenKind::Semicolon) {
        return Some(";");
    }
    let [kind] = kinds else {
        return None;
    };
    Some(match kind {
        TokenKind::LeftParenthesis => "(",
        TokenKind::RightParenthesis => ")",
        TokenKind::LeftBrace => "{",
        TokenKind::RightBrace => "}",
        TokenKind::LeftBracket => "[",
        TokenKind::RightBracket => "]",
        TokenKind::Colon => ":",
        TokenKind::Comma => ",",
        TokenKind::Equal => "=",
        TokenKind::EqualGreaterThan => "=>",
        _ => return None,
    })
}

/// `offset` より前の、コメントと空白を除いた最後の文字。足りない記号は、その後に書く。
fn before(program: &Program, offset: u32) -> TextRange {
    let source = program.source_text;
    let mut end = offset as usize;
    for trivia in program.trivia.iter().rev() {
        let range = TextRange::of(trivia);
        end = source[..end.min(source.len())].trim_ascii_end().len();
        if range.end as usize == end {
            end = range.start as usize;
        } else if (range.end as usize) < end {
            break;
        }
    }
    let end = source[..end.min(source.len())].trim_ascii_end().len();
    whole_character(
        source,
        TextRange::at(end.saturating_sub(1), usize::from(end > 0)),
    )
}

/// 文字の途中で切れないように広げる。
fn whole_character(source: &[u8], range: TextRange) -> TextRange {
    let continues = |at: u32| {
        source
            .get(at as usize)
            .is_some_and(|byte| byte & 0xC0 == 0x80)
    };
    let TextRange { mut start, mut end } = range;
    while start > 0 && continues(start) {
        start -= 1;
    }
    while continues(end) {
        end += 1;
    }
    TextRange { start, end }
}
