//! 改行を書かれたまま残し、行の中だけを `mago-formatter` に合わせる。
//!
//! 整形した字句の列を元の列と前から突き合わせ、同じ行に並ぶ字句の間の空白と、引用符などの書き方だけを写す。
//! 字下げは、括弧の深さから決める。

use mago_allocator::LocalArena;
use mago_formatter::settings::FormatSettings;
use mago_syntax::token::TokenKind as T;

use super::settled::is_settled;
use crate::formatting::template::layout::Line;
use crate::formatting::template::tokens::{Token, is_closer, is_opener, is_parenthesis, tokens};
use crate::formatting::{Options, Style, copies_too_much, printed, settings};
use crate::parse::parse;

/// 断片のある所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// `{{` と `}}` の間。
    Echo,
    /// 属性の値。
    Attribute,
    /// `(` と `)` の間。
    Arguments,
    /// 1 行に書いた文。
    Statement,
}

/// 整形した `body`。読めないか、整形すると字句が変わるなら `None`。
pub fn format(body: &str, place: Place, style: Style) -> Option<Vec<Line>> {
    let code = body.trim();
    if code.is_empty() {
        return None;
    }
    // 引数は、括弧のすぐ内側の改行も残すので、改行があれば行に分ける。
    if is_settled(code) && (place != Place::Arguments || !body.contains('\n')) {
        return Some(vec![Line {
            level: 0,
            text: code.to_owned(),
        }]);
    }
    let wrappers: &[(&str, &str)] = match place {
        Place::Echo | Place::Attribute => &[("f(", ");")],
        Place::Arguments => &[("f(", ");"), ("foreach (", ") {}"), ("for (", ") {}")],
        // `<?php if ($a): ?>` のように、ブロックを始めるか終えるだけのものは、残りを補う。
        Place::Statement => &[
            ("", ""),
            ("", ";"),
            ("", " endif;"),
            ("", " endforeach;"),
            ("", " endfor;"),
            ("", " endwhile;"),
            ("", " }"),
        ],
    };
    // 式の始まりまでの改行も、書かれたまま残す。
    let inside = match place {
        Place::Arguments => body,
        Place::Echo | Place::Attribute | Place::Statement => code,
    };
    wrappers
        .iter()
        .filter(|(before, after)| suits(code, before, after))
        .find_map(|(before, after)| wrapped((before, after), inside, place, style))
}

/// 無駄に解析しないための、大まかな見分け方。
fn suits(code: &str, before: &str, after: &str) -> bool {
    match (before, after.trim()) {
        ("foreach (", _) => code.contains(" as ") || code.contains("\nas "),
        ("for (", _) => code.contains(';'),
        ("", "") => code.ends_with([';', '}']),
        ("", ";") => !code.ends_with([';', '}', '{', ':']),
        ("", "}") => code.ends_with('{') && !code.starts_with('}'),
        ("", "endif;") => code.ends_with(':') && code.starts_with("if"),
        ("", "endforeach;") => code.ends_with(':') && code.starts_with("foreach"),
        ("", "endfor;") => code.ends_with(':') && code.starts_with("for"),
        ("", "endwhile;") => code.ends_with(':') && code.starts_with("while"),
        _ => true,
    }
}

fn wrapped(
    (before, after): (&str, &str),
    inside: &str,
    place: Place,
    style: Style,
) -> Option<Vec<Line>> {
    let start = "<?php\n\n".len() + before.len();
    let code = format!("<?php\n\n{before}{inside}{after}");
    let arena = LocalArena::new();
    let program = parse(&arena, code.as_bytes());
    if program.has_errors() || copies_too_much(program) {
        return None;
    }
    let shared = settings(Options {
        style,
        tab_width: 4,
        uses_tabs: false,
    });
    let settings = FormatSettings {
        // 改行は写さないので、折らせない。
        print_width: usize::MAX / 4,
        // 中身に触れない。
        indent_heredoc: false,
        preserve_redundant_logical_binary_expression_parentheses: true,
        ..shared
    };
    let output = printed(&arena, &code, program, settings)?;
    let end = start + inside.len();
    let written: Vec<Token> = tokens(&code)?;
    let first = written.iter().position(|token| token.start >= start)?;
    let last = written.iter().rposition(|token| token.end() <= end)?;
    // 行末のコメントだけなら、補ったものまでコメントになる。
    if last < first {
        return None;
    }
    if written[first..=last]
        .iter()
        .any(|token| token.kind == T::CloseTag)
    {
        return None;
    }
    let printed = tokens(output)?;
    let aligned = align(
        &code,
        &written[first..=last],
        output,
        &printed[first..],
        place == Place::Echo && style == Style::Pint,
    )?;
    let ends_line =
        place == Place::Arguments && inside.trim_end_matches([' ', '\t']).ends_with('\n');
    let starts_line =
        place == Place::Arguments && inside.trim_start_matches([' ', '\t']).starts_with('\n');
    Some(Lines::new(&code, aligned, place).collect(starts_line, ends_line))
}

/// 前の字句との間。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Between {
    None,
    Space,
    /// 改行。`true` なら空行も。
    Line(bool),
}

/// 並べる字句。
#[derive(Debug)]
struct Aligned<'a> {
    between: Between,
    kind: T,
    /// 書かれた所。足したものは、次の字句と同じ。
    start: usize,
    text: &'a str,
}

/// 書かれた字句を、整形したものと突き合わせる。`keeps_operators` なら、`.` の前後と `!` の後ろの
/// 空白は、書かれたままにする。
fn align<'a>(
    code: &'a str,
    written: &[Token<'a>],
    output: &'a str,
    printed: &[Token<'a>],
    keeps_operators: bool,
) -> Option<Vec<Aligned<'a>>> {
    let mut printed = printed
        .iter()
        .filter(|token| !token.kind.is_comment())
        .peekable();
    // `@php($data = […])` のように、引数の全体が代入なら、`,` を足さない。
    let is_assignment = matches!(written, [variable, equal, ..]
        if variable.kind == T::Variable && equal.kind == T::Equal);
    let mut aligned: Vec<Aligned> = Vec::with_capacity(written.len());
    // すぐ前の字句と組になった、整形した字句。
    let mut matched: Option<&Token> = None;
    let mut skipped = 0;
    for (at, token) in written.iter().enumerate() {
        if skipped > 0 {
            skipped -= 1;
            matched = None;
            continue;
        }
        let gap = at
            .checked_sub(1)
            .map_or("", |before| &code[written[before].end()..token.start]);
        let between = match gap.matches('\n').count() {
            0 if gap.is_empty() => Between::None,
            0 => Between::Space,
            lines => Between::Line(lines > 1),
        };
        let push = |aligned: &mut Vec<Aligned<'a>>, between, text| {
            aligned.push(Aligned {
                between,
                kind: token.kind,
                start: token.start,
                text,
            });
        };
        if token.kind.is_comment() {
            let between = if between == Between::None && at > 0 {
                Between::Space
            } else {
                between
            };
            push(&mut aligned, between, token.text);
            matched = None;
            continue;
        }
        let closes = is_closer(token.kind);
        let mut ahead = printed.clone();
        if closes
            && ahead.next().is_some_and(|next| next.kind == T::Comma)
            && ahead.next().is_some_and(|next| is_closer(next.kind))
        {
            printed.next();
            let before = aligned.iter().rposition(|before| !before.kind.is_comment());
            if token.kind == T::RightBracket
                && matches!(between, Between::Line(_))
                && !is_assignment
                && let Some(before) = before
            {
                let start = aligned[before].start;
                aligned.insert(
                    before + 1,
                    Aligned {
                        between: Between::None,
                        kind: T::Comma,
                        start,
                        text: ",",
                    },
                );
            }
            matched = None;
        }
        // `mago-formatter` が足した括弧。
        while !is_parenthesis(token.kind)
            && printed.next_if(|next| is_parenthesis(next.kind)).is_some()
        {
            matched = None;
        }
        let Some(same) = printed.next_if(|next| next.is_same(token)) else {
            match token.kind {
                // 1 行に書いた最後の `,` は除く。
                T::Comma
                    if printed.peek().is_some_and(|next| is_closer(next.kind))
                        && written.get(at + 1).is_some_and(|next| is_closer(next.kind)) =>
                {
                    let after = &code[token.end()..written[at + 1].start];
                    if after.contains('\n') {
                        push(&mut aligned, between, token.text);
                    }
                }
                // `new A()` の `()`。
                T::LeftParenthesis
                    if written
                        .get(at + 1)
                        .is_some_and(|next| next.kind == T::RightParenthesis) =>
                {
                    skipped = 1;
                }
                // `mago-formatter` が要らないとみなす括弧。
                T::LeftParenthesis | T::RightParenthesis => {
                    let between = beside_parenthesis(between, &aligned, token.kind);
                    push(&mut aligned, between, token.text);
                }
                _ => return None,
            }
            matched = None;
            continue;
        };
        let is_dot = |kind| kind == T::Dot;
        let is_kept = is_dot(token.kind)
            || aligned
                .last()
                .is_some_and(|before| is_dot(before.kind) || before.kind == T::Bang);
        let between = match (between, matched) {
            (Between::Line(_), _) => between,
            _ if keeps_operators && is_kept => between,
            (_, Some(before)) => {
                let gap = &output[before.end()..same.start];
                if gap.contains('\n') {
                    unfolded(before.kind, same.kind)
                } else if gap.is_empty() {
                    Between::None
                } else {
                    Between::Space
                }
            }
            (_, None) => beside_parenthesis(between, &aligned, token.kind),
        };
        // 文字列の中身は、字下げも含めて書かれたまま。
        let text = if token.text.contains('\n') {
            token.text
        } else {
            same.text
        };
        push(&mut aligned, between, text);
        matched = Some(same);
    }
    Some(aligned)
}

/// 折った所を、1 行に戻したときの空白。
fn unfolded(before: T, after: T) -> Between {
    let is_tight = matches!(before, T::LeftParenthesis | T::LeftBracket)
        || matches!(
            after,
            T::RightParenthesis
                | T::RightBracket
                | T::MinusGreaterThan
                | T::QuestionMinusGreaterThan
                | T::ColonColon
                | T::Comma
                | T::Semicolon
        );
    if is_tight {
        Between::None
    } else {
        Between::Space
    }
}

/// 突き合わせるもののない所の空白。括弧の内側には置かない。
fn beside_parenthesis(between: Between, aligned: &[Aligned], kind: T) -> Between {
    let is_inside = aligned
        .last()
        .is_some_and(|before| is_opener(before.kind) && before.kind != T::LeftBrace)
        || matches!(
            kind,
            T::RightParenthesis | T::RightBracket | T::Comma | T::Semicolon
        );
    match between {
        Between::Space if is_inside => Between::None,
        _ => between,
    }
}

/// 開いている括弧。
struct Bracket {
    /// 閉じる括弧から始まる行の深さ。
    outside: usize,
    /// 中の行の深さ。
    inside: usize,
    /// 読んでいる要素か文が始まる桁。行の途中から始まるなら `None`。
    start: Option<usize>,
}

/// 字句を行に分ける。
struct Lines<'a> {
    code: &'a str,
    tokens: Vec<Aligned<'a>>,
    place: Place,
}

impl<'a> Lines<'a> {
    fn new(code: &'a str, tokens: Vec<Aligned<'a>>, place: Place) -> Self {
        Self {
            code,
            tokens,
            place,
        }
    }

    /// 書かれた桁。
    fn column(&self, at: usize) -> usize {
        let line = self.code[..at].rfind('\n').map_or(0, |newline| newline + 1);
        self.code[line..at].chars().count()
    }

    /// `starts_line`・`ends_line` は、引数の括弧のすぐ内側に改行があるか。
    fn collect(self, starts_line: bool, ends_line: bool) -> Vec<Line> {
        let first = usize::from(self.place == Place::Arguments);
        let mut lines = vec![Line {
            level: 0,
            text: String::new(),
        }];
        if starts_line {
            lines.push(Line {
                level: first,
                text: String::new(),
            });
        }
        let mut brackets = vec![Bracket {
            outside: 0,
            inside: first,
            start: starts_line.then(|| self.column(self.tokens[0].start)),
        }];
        let mut previous: Option<T> = None;
        for token in &self.tokens {
            let closed = (is_closer(token.kind) && brackets.len() > 1)
                .then(|| brackets.pop())
                .flatten();
            let depth = brackets.len() - 1;
            let ends = previous.is_none_or(|before| {
                is_opener(before) || matches!(before, T::Comma | T::Semicolon | T::RightBrace)
            });
            let is_edge = previous.is_some_and(is_opener) || closed.is_some();
            match token.between {
                Between::Line(is_blank) => {
                    if is_blank && !is_edge {
                        lines.push(Line {
                            level: 0,
                            text: String::new(),
                        });
                    }
                    let column = self.column(token.start);
                    let level = match &closed {
                        Some(closed) => closed.outside,
                        None => {
                            let bracket = &mut brackets[depth];
                            // `}` の後ろの `->` や `)` は、文の続き。
                            let is_link = matches!(
                                token.kind,
                                T::MinusGreaterThan | T::QuestionMinusGreaterThan | T::ColonColon
                            );
                            if ends && !is_link {
                                bracket.start = Some(column);
                                bracket.inside
                            } else {
                                let is_deeper = bracket.start.is_some_and(|start| column > start);
                                bracket.inside + usize::from(is_link || is_deeper)
                            }
                        }
                    };
                    lines.push(Line {
                        level,
                        text: String::new(),
                    });
                }
                _ if closed.is_none() && ends && previous.is_some() => {
                    brackets[depth].start = None;
                }
                _ => {}
            }
            let line = lines.last_mut().expect("最初の行がある");
            if token.between == Between::Space && !line.text.is_empty() {
                line.text.push(' ');
            }
            line.text.push_str(token.text);
            if is_opener(token.kind) {
                let level = line.level;
                brackets.push(Bracket {
                    outside: level,
                    inside: level + 1,
                    start: None,
                });
            }
            previous = Some(token.kind);
        }
        if ends_line {
            lines.push(Line {
                level: 0,
                text: String::new(),
            });
        }
        lines
    }
}
