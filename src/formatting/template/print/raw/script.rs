//! JavaScript と、`text/x-template` などの HTML。整形はせず、字下げを変えてよい行だけを調べる。

use std::ops::Range;

use super::scan::Scanner;
use crate::formatting::template::display;

/// 後ろに式が続くので、次の `/` が正規表現になる語。
const BEFORE_EXPRESSION: [&str; 14] = [
    "await",
    "case",
    "delete",
    "do",
    "else",
    "in",
    "instanceof",
    "new",
    "of",
    "return",
    "throw",
    "typeof",
    "void",
    "yield",
];

/// 前にあるもの。`/` の意味を決める。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    /// 値。`/` は割り算。
    Value,
    /// `)`・`}` など。どちらもありうる。
    Unclear,
    Operator,
}

enum Open {
    /// `` ` `` の位置。
    Template(usize),
    Brace,
}

/// JavaScript。読み違えているかもしれなければ `None`。
pub fn code(scanner: &mut Scanner) -> Option<()> {
    let mut open: Vec<Open> = Vec::new();
    let mut before = Before::Operator;
    while let Some(byte) = scanner.peek() {
        if scanner.embedded()?.is_some() {
            before = Before::Unclear;
            continue;
        }
        if let Some(&Open::Template(start)) = open.last() {
            match byte {
                b'\\' => scanner.escape(),
                b'`' => {
                    scanner.at += 1;
                    scanner.keep(start..scanner.at);
                    open.pop();
                    before = Before::Value;
                }
                b'$' if scanner.starts_with("${") => {
                    scanner.at += 2;
                    open.push(Open::Brace);
                    before = Before::Operator;
                }
                _ => scanner.at += 1,
            }
            continue;
        }
        match byte {
            b'/' if scanner.starts_with("//") => line_comment(scanner)?,
            b'/' if scanner.starts_with("/*") => scanner.comment()?,
            b'/' => before = slash(scanner, before)?,
            b'"' | b'\'' => {
                scanner.string()?;
                before = Before::Value;
            }
            b'`' => {
                open.push(Open::Template(scanner.at));
                scanner.at += 1;
            }
            b'{' => {
                open.push(Open::Brace);
                scanner.at += 1;
                before = Before::Operator;
            }
            b'}' => {
                open.pop();
                scanner.at += 1;
                before = Before::Unclear;
            }
            b')' => {
                scanner.at += 1;
                before = Before::Unclear;
            }
            b'\\' => scanner.escape(),
            _ if byte.is_ascii_whitespace() => scanner.at += 1,
            _ if byte.is_ascii_alphanumeric() || byte == b'_' => {
                let word = scanner.word(scanner.at);
                scanner.at += word.len();
                before = if BEFORE_EXPRESSION.contains(&word) {
                    Before::Operator
                } else {
                    Before::Value
                };
            }
            _ => {
                scanner.at += 1;
                before = if byte == b']' || byte == b'$' || !byte.is_ascii() {
                    Before::Value
                } else {
                    Before::Operator
                };
            }
        }
    }
    let is_closed = !open.iter().any(|open| matches!(open, Open::Template(_)));
    is_closed.then_some(())
}

fn line_comment(scanner: &mut Scanner) -> Option<()> {
    while scanner.peek().is_some_and(|byte| byte != b'\n') {
        if scanner.embedded()?.is_none() {
            scanner.at += 1;
        }
    }
    Some(())
}

/// 割り算か、正規表現。
fn slash(scanner: &mut Scanner, before: Before) -> Option<Before> {
    if before == Before::Operator {
        regex(scanner)?;
        return Some(Before::Value);
    }
    if before == Before::Unclear {
        // 正規表現だとすると、中の引用符で読み違えるなら、あきらめる。
        let rest = &scanner.bytes[scanner.at + 1..];
        let mut is_escaped = false;
        let end = rest.iter().position(|&byte| {
            let ends = byte == b'\n' || byte == b'/' && !is_escaped;
            is_escaped = byte == b'\\' && !is_escaped;
            ends
        });
        let inside = &rest[..end.unwrap_or(rest.len())];
        let is_closed = end.is_some_and(|end| rest[end] == b'/');
        if is_closed && inside.iter().any(|byte| b"\"'`".contains(byte)) {
            return None;
        }
    }
    scanner.at += 1;
    Some(Before::Operator)
}

fn regex(scanner: &mut Scanner) -> Option<()> {
    scanner.at += 1;
    let mut is_class = false;
    loop {
        if scanner.embedded()?.is_some() {
            continue;
        }
        match scanner.peek()? {
            b'\n' => return None,
            b'\\' => {
                scanner.escape();
                continue;
            }
            b'[' => is_class = true,
            b']' => is_class = false,
            b'/' if !is_class => {
                scanner.at += 1;
                return Some(());
            }
            _ => {}
        }
        scanner.at += 1;
    }
}

/// HTML。閉じていないものがあれば `None`。
pub fn markup(scanner: &mut Scanner) -> Option<()> {
    while scanner.peek().is_some() {
        if scanner.embedded()?.is_some() {
            continue;
        }
        if scanner.starts_with("<!--") {
            let start = scanner.at;
            scanner.through(4, "-->")?;
            scanner.keep(start..scanner.at);
            continue;
        }
        let is_tag = scanner.peek() == Some(b'<');
        scanner.at += 1;
        if is_tag && (!scanner.word(scanner.at).is_empty() || scanner.starts_with("{{")) {
            tag(scanner)?;
        }
    }
    Some(())
}

/// タグの名前から `>` まで。空白を変えてはならない要素なら、中身も読む。
fn tag(scanner: &mut Scanner) -> Option<()> {
    let name = scanner.word(scanner.at);
    until(scanner, |byte| b"/>".contains(&byte))?;
    loop {
        match scanner.peek()? {
            b'>' => break,
            byte if byte == b'/' || byte.is_ascii_whitespace() => scanner.at += 1,
            _ => attribute(scanner)?,
        }
    }
    scanner.at += 1;
    if display::is_preformatted(name) {
        let start = scanner.at;
        loop {
            scanner.through(0, "</")?;
            if scanner.word(scanner.at).eq_ignore_ascii_case(name) {
                break;
            }
        }
        scanner.keep(start..scanner.at);
    }
    Some(())
}

/// 空白か、`is_end` の手前まで進む。
fn until(scanner: &mut Scanner, is_end: impl Fn(u8) -> bool) -> Option<()> {
    loop {
        if scanner.embedded()?.is_some() {
            continue;
        }
        let byte = scanner.peek()?;
        if byte.is_ascii_whitespace() || is_end(byte) {
            return Some(());
        }
        scanner.at += 1;
    }
}

fn attribute(scanner: &mut Scanner) -> Option<()> {
    let start = scanner.at;
    // `=` から始まるものも、名前として進む。
    if scanner.embedded()?.is_none() {
        scanner.at += 1;
    }
    until(scanner, |byte| b"=/>".contains(&byte))?;
    let name = start..scanner.at;
    if scanner.peek() != Some(b'=') {
        return Some(());
    }
    scanner.at += 1;
    while scanner.peek()?.is_ascii_whitespace() {
        scanner.at += 1;
    }
    let quote = scanner.peek()?;
    if !b"\"'".contains(&quote) {
        return until(scanner, |byte| byte == b'>');
    }
    scanner.at += 1;
    let from = scanner.at;
    loop {
        if scanner.embedded()?.is_some() {
            continue;
        }
        if scanner.peek()? == quote {
            break;
        }
        scanner.at += 1;
    }
    value(scanner, name, from..scanner.at);
    scanner.at += 1;
    Some(())
}

/// 属性の値のうち、空白に意味があるかもしれない所を残す。
fn value(scanner: &mut Scanner, name: Range<usize>, value: Range<usize>) {
    if !scanner.bytes[value.clone()].contains(&b'\n') {
        return;
    }
    let name = &scanner.text[name];
    if ["class", "style", "d", "points"]
        .iter()
        .any(|known| known.eq_ignore_ascii_case(name))
    {
        return;
    }
    // Vue と Alpine の式。
    let is_code = [":", "@", "#", "v-", "x-"]
        .iter()
        .any(|start| name.starts_with(start));
    let mut part = scanner.part(value.start, value.end);
    if !(is_code && code(&mut part).is_some()) {
        part = scanner.part(value.start, value.end);
        if text(&mut part).is_none() {
            scanner.keep(value);
            return;
        }
    }
    scanner.absorb(part);
}

/// 書かれたまま渡る文字列。`{{ … }}` の中のほかの改行を残す。
fn text(scanner: &mut Scanner) -> Option<()> {
    while scanner.peek().is_some() {
        if scanner.embedded()?.is_none() {
            scanner.keep(scanner.at..scanner.at + 1);
            scanner.at += 1;
        }
    }
    Some(())
}
