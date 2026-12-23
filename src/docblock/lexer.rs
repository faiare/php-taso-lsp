// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/DocblockParser/Lexer.php @ 8244fb37

//! docblock の字句。必要な分だけを、その場で読む。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Token<'a> {
    /// 名前。`non-empty-string` や `BAR_*` も 1 つの名前とする。
    Label(&'a str),
    /// `$` を含む。
    Variable(&'a str),
    Integer(&'a str),
    Float(&'a str),
    /// 引用符を含む。
    Quoted(&'a str),
    DoubleColon,
    Ellipsis,
    Space,
    /// 改行と、次の行の先頭の `*`。
    Newline,
    Symbol(char),
    End,
}

#[derive(Clone, Copy)]
pub(super) struct Lexer<'a> {
    pub source: &'a str,
    pub position: usize,
}

impl<'a> Lexer<'a> {
    pub fn rest(&self) -> &'a str {
        &self.source[self.position..]
    }

    pub fn peek(&self) -> Token<'a> {
        self.read().0
    }

    pub fn next(&mut self) -> Token<'a> {
        let (token, length) = self.read();
        self.position += length;
        token
    }

    /// 次の字句と、その長さ。
    fn read(&self) -> (Token<'a>, usize) {
        let rest = self.rest();
        let Some(first) = rest.chars().next() else {
            return (Token::End, 0);
        };
        let span = |accepts: fn(char) -> bool| rest.find(|c| !accepts(c)).unwrap_or(rest.len());
        match first {
            ' ' | '\t' => (Token::Space, span(|c| matches!(c, ' ' | '\t'))),
            '\r' | '\n' => {
                let line = rest.trim_start();
                (
                    Token::Newline,
                    rest.len() - line.trim_start_matches('*').len(),
                )
            }
            '$' => match rest[1..].find(|c| !is_word(c)).unwrap_or(rest.len() - 1) {
                0 => (Token::Symbol('$'), 1),
                length => (Token::Variable(&rest[..=length]), length + 1),
            },
            '0'..='9' => number(rest, 0),
            '-' if rest[1..].starts_with(|c: char| c.is_ascii_digit()) => number(rest, 1),
            '\'' | '"' => {
                let line = rest[1..].find(['\r', '\n', first]);
                match line.filter(|end| rest[1 + end..].starts_with(first)) {
                    Some(end) => (Token::Quoted(&rest[..end + 2]), end + 2),
                    None => (Token::Symbol(first), 1),
                }
            }
            ':' if rest.starts_with("::") => (Token::DoubleColon, 2),
            '.' if rest.starts_with("...") => (Token::Ellipsis, 3),
            '\\' => label(rest, span(is_label)),
            _ if is_word(first) => label(rest, span(is_label)),
            _ => (Token::Symbol(first), first.len_utf8()),
        }
    }
}

fn label(rest: &str, length: usize) -> (Token<'_>, usize) {
    (Token::Label(&rest[..length]), length)
}

fn number(rest: &str, sign: usize) -> (Token<'_>, usize) {
    let digits = |text: &str| {
        text.find(|c: char| !c.is_ascii_digit() && c != '_')
            .unwrap_or(text.len())
    };
    let integer = sign + digits(&rest[sign..]);
    if let Some(fraction) = rest[integer..].strip_prefix('.')
        && fraction.starts_with(|c: char| c.is_ascii_digit())
    {
        let length = integer + 1 + digits(fraction);
        return (Token::Float(&rest[..length]), length);
    }
    (Token::Integer(&rest[..integer]), integer)
}

pub(super) fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii()
}

fn is_label(c: char) -> bool {
    is_word(c) || matches!(c, '-' | '\\' | '*')
}
