// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Bridge/TolerantParser/WorseReflection/DocblockCompletor.php @ 8244fb37

//! docblock の中の候補。

use mago_database::file::FileId;
use mago_syntax::lexer::Lexer;
use mago_syntax::settings::LexerSettings;
use mago_syntax::token::TokenKind as T;
use mago_syntax_core::input::Input;

use crate::index::is_word_byte;

const TAGS: [&str; 14] = [
    "@param",
    "@return",
    "@var",
    "@throws",
    "@property",
    "@method",
    "@mixin",
    "@deprecated",
    "@internal",
    "@extends",
    "@implements",
    "@template",
    "@template-extends",
    "@use",
];

/// 型を書くタグ。
const TYPED: [&str; 14] = [
    "param",
    "return",
    "var",
    "throws",
    "property",
    "property-read",
    "property-write",
    "method",
    "mixin",
    "extends",
    "implements",
    "template-extends",
    "template-implements",
    "use",
];

#[derive(Debug, PartialEq, Eq)]
pub enum DocPlace {
    Nothing,
    /// `@` で始まる語。
    Tag,
    Type,
    /// `@param 型` の後の変数。
    Parameter,
}

pub fn tags() -> impl Iterator<Item = &'static str> {
    TAGS.into_iter()
}

/// `written`（`/**` から位置まで）の終わりに書けるものと、打ちかけの語。
pub fn place(written: &str) -> (DocPlace, &str) {
    let line = written.rsplit('\n').next().unwrap_or(written);
    let line = line
        .trim_start()
        .trim_start_matches(['/', '*'])
        .trim_start();
    let word_start = |is_word: fn(char) -> bool| {
        let kept = line.trim_end_matches(is_word).len();
        &line[kept..]
    };
    let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '\\' || !c.is_ascii();
    let Some(tag) = line.strip_prefix('@') else {
        return (DocPlace::Nothing, "");
    };
    let Some((tag, rest)) = tag.split_once(char::is_whitespace) else {
        return (DocPlace::Tag, line);
    };
    let tag = tag
        .strip_prefix("phpstan-")
        .or_else(|| tag.strip_prefix("psalm-"))
        .unwrap_or(tag);
    if !TYPED.contains(&tag) {
        return (DocPlace::Nothing, "");
    }
    let rest = rest.trim_start();
    // 括弧の外の空白で、型が終わる。`|` と `&` の前後の空白は、型の続き。
    let mut depth = 0_usize;
    let mut previous = None;
    let mut ended = None;
    for (at, char) in rest.char_indices() {
        match char {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth = depth.saturating_sub(1),
            ' ' | '\t' => continue,
            _ => {}
        }
        let joins = |c| matches!(c, Some('|' | '&' | ',' | ':'));
        let spaced = rest[..at].ends_with([' ', '\t']);
        if spaced && depth == 0 && !joins(previous) && !matches!(char, '|' | '&') {
            ended = Some(at);
            break;
        }
        previous = Some(char);
    }
    let after = match ended {
        Some(at) => Some(&rest[at..]),
        None if depth == 0 && rest.ends_with([' ', '\t']) => {
            (!matches!(previous, None | Some('|' | '&' | ',' | ':'))).then_some("")
        }
        None => None,
    };
    match after {
        Some(name) => {
            let is_variable =
                name.is_empty() || name.starts_with('$') && name[1..].bytes().all(is_word_byte);
            if tag == "param" && is_variable {
                (DocPlace::Parameter, name)
            } else {
                (DocPlace::Nothing, "")
            }
        }
        // `array{key: ...}` の鍵などと、変数は型ではない。
        None => {
            let word = word_start(is_name);
            let before = line[..line.len() - word.len()].chars().next_back();
            if matches!(before, Some('$' | '\'' | '"' | ':' | '-')) {
                (DocPlace::Nothing, "")
            } else {
                (DocPlace::Type, word)
            }
        }
    }
}

/// `offset` を含む docblock のすぐ後ろの関数の、引数の名前（`$` を含む）。
pub fn parameters(source: &str, offset: usize) -> Vec<String> {
    let Some(end) = source.get(offset..).and_then(|rest| rest.find("*/")) else {
        return Vec::new();
    };
    let rest = &source.as_bytes()[offset + end + 2..];
    let input = Input::new(FileId::new(b""), rest);
    let mut lexer = Lexer::scripting(input, LexerSettings::default());
    let mut depth = None;
    let mut found = Vec::new();
    while let Some(Ok(token)) = lexer.advance() {
        match (token.kind, depth) {
            (T::Function | T::Fn, None) => depth = Some(0),
            (T::Semicolon | T::LeftBrace | T::RightBrace, None | Some(0)) => break,
            (T::LeftParenthesis | T::LeftBracket | T::HashLeftBracket, Some(d)) => {
                depth = Some(d + 1);
            }
            (T::RightParenthesis | T::RightBracket, Some(d)) => {
                if d <= 1 {
                    break;
                }
                depth = Some(d - 1);
            }
            (T::Variable, Some(1)) => {
                found.push(String::from_utf8_lossy(token.value).into_owned());
            }
            _ => {}
        }
    }
    found
}
