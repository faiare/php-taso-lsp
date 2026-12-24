//! PHP の断片の字句と、2 つの断片が同じプログラムかの比べ方。

use mago_database::file::FileId;
use mago_syntax::lexer::Lexer;
use mago_syntax::settings::LexerSettings;
use mago_syntax::token::TokenKind as T;
use mago_syntax_core::input::Input;

use crate::formatting::comments::Content;

/// 変数を埋め込んだ文字列とヒアドキュメントは、全体で 1 つにする。
#[derive(Clone, Copy, Debug)]
pub struct Token<'a> {
    pub kind: T,
    pub start: usize,
    pub text: &'a str,
}

impl Token<'_> {
    pub fn end(&self) -> usize {
        self.start + self.text.len()
    }

    /// 同じ意味の字句か。書き方で違ってよいのは、引用符、ヒアドキュメントの字下げ、キーワードの大文字。
    pub fn is_same(&self, other: &Self) -> bool {
        if let (T::DocumentStart(_), T::DocumentStart(_)) = (self.kind, other.kind) {
            return document(self.text) == document(other.text);
        }
        self.kind == other.kind
            && (self.text == other.text
                || self.kind.is_keyword() && self.text.eq_ignore_ascii_case(other.text)
                || self.kind == T::LiteralString
                    && literal(self.text).is_some_and(|value| Some(value) == literal(other.text)))
    }
}

/// `<?php` から始まる `code` の、空白を除いた字句。読めない字句があれば `None`。
pub fn tokens(code: &str) -> Option<Vec<Token<'_>>> {
    read(code, Lexer::new(input(code), LexerSettings::default()))
}

/// `<?php` のない `code` の、空白を除いた字句。
pub fn scripting(code: &str) -> Option<Vec<Token<'_>>> {
    read(
        code,
        Lexer::scripting(input(code), LexerSettings::default()),
    )
}

fn input(code: &str) -> Input<'_> {
    Input::new(FileId::zero(), code.as_bytes())
}

fn read<'a>(code: &'a str, mut lexer: Lexer<'a>) -> Option<Vec<Token<'a>>> {
    let mut tokens: Vec<Token> = Vec::new();
    // 文字列の始まりの番号と、それを終える字句。
    let mut open: Option<(usize, T)> = None;
    while let Some(token) = lexer.advance() {
        let token = token.ok()?;
        let start = token.start.offset as usize;
        let end = start + token.value.len();
        if let Some((at, close)) = open {
            if token.kind == close {
                tokens[at].text = code.get(tokens[at].start..end)?;
                open = None;
            }
            continue;
        }
        match token.kind {
            T::Whitespace => continue,
            T::DoubleQuote | T::Backtick => open = Some((tokens.len(), token.kind)),
            T::DocumentStart(_) => open = Some((tokens.len(), T::DocumentEnd)),
            _ => {}
        }
        tokens.push(Token {
            kind: token.kind,
            start,
            text: code.get(start..end)?,
        });
    }
    open.is_none().then_some(tokens)
}

/// `\` を含まない文字列の値。
fn literal(text: &str) -> Option<&str> {
    let quote = text.chars().next().filter(|next| "'\"".contains(*next))?;
    let value = text[1..].strip_suffix(quote)?;
    (!value.contains('\\')).then_some(value)
}

/// ヒアドキュメントの値と、変数や `\` を読むか。
fn document(text: &str) -> Option<(Vec<&str>, bool)> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let last = lines.pop()?;
    let indent = &last[..last.len() - last.trim_start().len()];
    let first = (!lines.is_empty()).then(|| lines.remove(0))?;
    let reads = !first.contains('\'') && lines.iter().any(|line| line.contains(['$', '\\']));
    let lines = lines.into_iter().map(|line| {
        let is_blank = line.trim().is_empty();
        line.strip_prefix(indent)
            .unwrap_or(if is_blank { "" } else { line })
    });
    Some((lines.collect(), reads))
}

pub fn is_opener(kind: T) -> bool {
    matches!(
        kind,
        T::LeftParenthesis | T::LeftBracket | T::LeftBrace | T::HashLeftBracket
    )
}

pub fn is_parenthesis(kind: T) -> bool {
    matches!(kind, T::LeftParenthesis | T::RightParenthesis)
}

pub fn is_closer(kind: T) -> bool {
    matches!(kind, T::RightParenthesis | T::RightBracket | T::RightBrace)
}

/// 2 つの断片が同じプログラムか。
///
/// 違ってよいのは、空白、字句ごとの書き方（[`Token::is_same`]）、最後の要素の後の `,`、`new A()` の `()`、
/// 最後の `;`、`use` 文の順と先頭の `\`・まとめ方。
pub fn is_same_program(one: &str, other: &str) -> bool {
    let (one, other) = (one.trim(), other.trim());
    one == other
        || match (scripting(one), scripting(other)) {
            (Some(one), Some(other)) => Program::of(one) == Program::of(other),
            _ => {
                // PHP として読めないもの。
                one.split_whitespace().eq(other.split_whitespace())
            }
        }
}

/// 比べるものだけにした断片。
pub struct Program<'a> {
    pub tokens: Vec<Token<'a>>,
    comments: Vec<Content>,
    /// 名前の順の `use` 文。
    imports: Vec<String>,
}

impl PartialEq for Program<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.tokens.len() == other.tokens.len()
            && self.imports == other.imports
            && self.comments == other.comments
            && self
                .tokens
                .iter()
                .zip(&other.tokens)
                .all(|(one, other)| one.is_same(other))
    }
}

impl<'a> Program<'a> {
    pub fn of(all: Vec<Token<'a>>) -> Self {
        let (mut tokens, mut comments): (Vec<Token>, _) = (Vec::new(), Vec::new());
        let mut imports = Vec::new();
        let mut depth = 0_usize;
        // 読んでいる `use` 文の始まり。
        let mut import = None;
        for token in all {
            if token.kind.is_comment() {
                comments.push(Content::of(token.text));
                continue;
            }
            if token.kind == T::Use && depth == 0 {
                let starts = tokens.last().is_none_or(|before| {
                    matches!(before.kind, T::Semicolon | T::RightBrace | T::OpenTag)
                });
                import = starts.then_some(tokens.len());
            }
            if is_opener(token.kind) {
                depth += 1;
            } else if is_closer(token.kind) {
                depth = depth.saturating_sub(1);
                if let [.., before, comma] = &tokens[..]
                    && comma.kind == T::Comma
                    && before.kind != T::Comma
                    && !is_opener(before.kind)
                {
                    tokens.pop();
                }
                if let [.., new, _, open] = &tokens[..]
                    && (new.kind, open.kind, token.kind)
                        == (T::New, T::LeftParenthesis, T::RightParenthesis)
                {
                    tokens.pop();
                    continue;
                }
            }
            if token.kind == T::Semicolon
                && let Some(start) = import.take()
            {
                imports.extend(imported(&tokens.split_off(start)));
                continue;
            }
            tokens.push(token);
        }
        while tokens.last().is_some_and(|last| last.kind == T::Semicolon) {
            tokens.pop();
        }
        imports.sort_unstable();
        Self {
            tokens,
            comments,
            imports,
        }
    }
}

/// `use` 文が取り込むもの。`use A\{B, C}` と `use A\B, A\C` は、1 つずつに分ける。
fn imported(statement: &[Token]) -> Vec<String> {
    let mut names = Vec::new();
    let (mut kind, mut group, mut name) = ("", String::new(), String::new());
    for token in &statement[1..] {
        match token.kind {
            T::Function | T::Const if name.is_empty() => kind = token.text,
            T::LeftBrace => group = std::mem::take(&mut name),
            T::Comma | T::RightBrace => {
                if !name.is_empty() {
                    names.push(format!("{kind} {group}{name}"));
                    name.clear();
                }
            }
            T::As => name.push_str(" as "),
            _ if name.is_empty() && group.is_empty() => {
                name.push_str(token.text.trim_start_matches('\\'));
            }
            _ => name.push_str(token.text),
        }
    }
    if !name.is_empty() {
        names.push(format!("{kind} {group}{name}"));
    }
    names
}
