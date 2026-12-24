//! 値の中の JavaScript・CSS・PHP を、行に分ける。
//!
//! 整形器ではない。文字列・コメント・括弧だけを読み、変えても意味の変わらない空白（行の字下げ、行末、
//! `!` の後ろ）だけを決める。少しでも確かでなければ、何も変えない。

use crate::formatting::template::kind::{Language, ends_directive, ends_island};
use crate::formatting::template::tree::Part;

#[derive(Debug)]
pub enum Item<'a> {
    Text(&'a str),
    Part(Part<'a>),
    /// 書かれていない空白。
    Space,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// 最初の行と、最初の行で開いた括弧を閉じる行。値を書き始めた所に揃える。
    Outer,
    /// 1 段深い所に置く。
    Inner,
    /// 文字列の中から始まる。行頭の空白も変えない。
    Fixed,
}

#[derive(Debug)]
pub struct Line<'a> {
    pub place: Place,
    /// 行頭の空白の桁。
    pub columns: usize,
    pub items: Vec<Item<'a>>,
}

impl Line<'_> {
    pub fn is_blank(&self) -> bool {
        self.items.is_empty() && self.place != Place::Fixed
    }

    /// 後ろの改行を、PHP が取り除くか。
    fn is_joined(&self) -> bool {
        match self.items.last() {
            Some(Item::Part(part)) => ends_island(part),
            Some(Item::Text(text)) => ends_directive(text),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Code,
    Quoted(u8),
    /// `` ` `` の中。
    Template,
    LineComment,
    BlockComment,
    Regex {
        is_class: bool,
    },
}

/// 直前のもの。`/` が割り算か、正規表現の始まりかを決める。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    Operand,
    Operator,
    Unknown,
}

/// 後ろに式が続く語。
const OPERATORS: [&str; 13] = [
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
];

/// 値の行。読み違えるおそれがあれば `None`。
pub fn lines<'a>(
    parts: &[Part<'a>],
    language: Language,
    tab_width: usize,
) -> Option<Vec<Line<'a>>> {
    let mut scan = Scan {
        language,
        tab_width,
        lines: vec![Line {
            place: Place::Outer,
            columns: 0,
            items: Vec::new(),
        }],
        open: Vec::new(),
        templates: 0,
        has_closed: false,
        mode: Mode::Code,
        before: Before::Operator,
    };
    for (at, part) in parts.iter().enumerate() {
        match part {
            Part::Text(text) => {
                if language != Language::Style && is_uncertain(text) {
                    return None;
                }
                scan.text(text, at == 0)?;
            }
            _ => {
                scan.push(Item::Part(*part));
                if scan.mode == Mode::Code {
                    scan.before = Before::Unknown;
                }
            }
        }
    }
    scan.line_mut().trim_end();
    let is_closed = matches!(scan.mode, Mode::Code | Mode::LineComment) && scan.open.is_empty();
    is_closed.then_some(scan.lines)
}

/// 引用符を文字参照で書いたものか、読めなかったディレクティブがあるか。
fn is_uncertain(text: &str) -> bool {
    let has_entity = text.contains('&')
        && ["&quot;", "&apos;", "&grave;", "&#"]
            .iter()
            .any(|entity| text.contains(entity));
    has_entity
        || text.match_indices('@').any(|(at, _)| {
            let rest = &text[at + 1..];
            let name = rest.trim_start_matches(|next: char| next.is_ascii_alphanumeric());
            name.len() < rest.len() && name.trim_start_matches([' ', '\t']).starts_with('(')
        })
}

struct Scan<'a> {
    language: Language,
    tab_width: usize,
    lines: Vec<Line<'a>>,
    /// 閉じていない括弧と、それを含む行。`${` は `$`。
    open: Vec<(u8, usize)>,
    /// `open` の中の `$` の数。
    templates: usize,
    /// 最初の行で開いた括弧を閉じる行があったか。
    has_closed: bool,
    mode: Mode,
    before: Before,
}

impl<'a> Line<'a> {
    fn trim_end(&mut self) {
        loop {
            match self.items.last_mut() {
                Some(Item::Text(text)) if !text.trim_end().is_empty() => {
                    // `@endif ` の空白を消すと、後ろの改行が取り除かれるようになる。
                    if !ends_directive(text.trim_end()) {
                        *text = text.trim_end();
                    }
                    return;
                }
                Some(Item::Text(_) | Item::Space) => {}
                Some(Item::Part(_)) | None => return,
            }
            let space = self.items.pop();
            if self.is_joined() {
                self.items.extend(space);
                return;
            }
        }
    }
}

impl<'a> Scan<'a> {
    fn line_mut(&mut self) -> &mut Line<'a> {
        let last = self.lines.len() - 1;
        &mut self.lines[last]
    }

    fn push(&mut self, item: Item<'a>) {
        if !matches!(item, Item::Text("")) {
            self.line_mut().items.push(item);
        }
    }

    fn text(&mut self, text: &'a str, is_first: bool) -> Option<()> {
        let bytes = text.as_bytes();
        // まだ移していない所の始まり。
        let mut from = 0;
        if is_first {
            from = spaces(text);
        }
        let mut at = from;
        while let Some(&byte) = bytes.get(at) {
            let next = bytes.get(at + 1).copied();
            if byte == b'\n' {
                self.push(Item::Text(&text[from..at]));
                from = self.newline(&text[at + 1..])? + at + 1;
                at = from;
                continue;
            }
            let mut length = 1;
            match self.mode {
                Mode::Code => {
                    if byte == b'!' && self.language == Language::Script {
                        let spaces = spaces(&text[at + 1..]);
                        let is_doubled = next == Some(b'!') || at > 0 && bytes[at - 1] == b'!';
                        if next == Some(b'=') {
                            length = 2;
                        } else if !is_doubled
                            && &text[at + 1..at + 1 + spaces] != " "
                            && bytes.get(at + 1 + spaces) != Some(&b'\n')
                        {
                            self.push(Item::Text(&text[from..=at]));
                            self.push(Item::Space);
                            from = at + 1 + spaces;
                            length = 1 + spaces;
                        }
                        self.before = Before::Operator;
                    } else {
                        length = self.code(&text[at..])?;
                    }
                }
                Mode::Quoted(quote) => {
                    if byte == b'\\' {
                        length = 1 + usize::from(next.is_some_and(|next| next != b'\n'));
                    } else if byte == quote {
                        (self.mode, self.before) = (Mode::Code, Before::Operand);
                    }
                }
                Mode::Template => match (byte, next) {
                    (b'\\', Some(next)) if next != b'\n' => length = 2,
                    (b'`', _) => (self.mode, self.before) = (Mode::Code, Before::Operand),
                    (b'$', Some(b'{')) => {
                        length = 2;
                        self.open.push((b'$', self.lines.len() - 1));
                        self.templates += 1;
                        (self.mode, self.before) = (Mode::Code, Before::Operator);
                    }
                    _ => {}
                },
                Mode::LineComment => {}
                Mode::BlockComment => {
                    if byte == b'*' && next == Some(b'/') {
                        length = 2;
                        self.mode = Mode::Code;
                    }
                }
                Mode::Regex { is_class } => match byte {
                    b'\\' => length = 1 + usize::from(next.is_some_and(|next| next != b'\n')),
                    b'[' => self.mode = Mode::Regex { is_class: true },
                    b']' => self.mode = Mode::Regex { is_class: false },
                    b'/' if !is_class => {
                        (self.mode, self.before) = (Mode::Code, Before::Operand);
                    }
                    _ => {}
                },
            }
            at += length;
        }
        self.push(Item::Text(&text[from.min(text.len())..]));
        Some(())
    }

    /// `rest` の先頭を 1 つ読んで、長さを返す。
    fn code(&mut self, rest: &str) -> Option<usize> {
        let bytes = rest.as_bytes();
        let next = bytes.get(1).copied();
        let is_script = self.language == Language::Script;
        let is_style = self.language == Language::Style;
        let word = rest
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || b"_$".contains(byte) || *byte >= 128)
            .count();
        if word > 0 {
            self.before = if OPERATORS.contains(&&rest[..word]) {
                Before::Operator
            } else {
                Before::Operand
            };
            return Some(word);
        }
        match bytes[0] {
            b' ' | b'\t' | b'\r' => return Some(1),
            quote @ (b'\'' | b'"') => self.mode = Mode::Quoted(quote),
            b'`' if is_script => self.mode = Mode::Template,
            b'`' if !is_style => self.mode = Mode::Quoted(b'`'),
            b'/' if next == Some(b'*') => {
                self.mode = Mode::BlockComment;
                return Some(2);
            }
            b'/' if next == Some(b'/') && !is_style => self.mode = Mode::LineComment,
            b'#' if self.language == Language::Php && next != Some(b'[') => {
                self.mode = Mode::LineComment;
            }
            b'/' if is_script => match self.before {
                Before::Operand => self.before = Before::Operator,
                Before::Operator => self.mode = Mode::Regex { is_class: false },
                Before::Unknown => return None,
            },
            // ヒアドキュメントかもしれない。
            b'<' if self.language == Language::Php && rest.starts_with("<<<") => return None,
            open @ (b'(' | b'[' | b'{') => {
                self.open.push((open, self.lines.len() - 1));
                self.before = Before::Operator;
            }
            close @ (b')' | b']' | b'}') => {
                let (open, _) = self.open.pop()?;
                match (open, close) {
                    (b'$', b'}') => {
                        self.templates -= 1;
                        self.mode = Mode::Template;
                    }
                    (b'[', b']') => self.before = Before::Operand,
                    (b'(', b')') | (b'{', b'}') => self.before = Before::Unknown,
                    _ => return None,
                }
            }
            // `a++ / b` と `a + /b/`。
            sign @ (b'+' | b'-') if next == Some(sign) => {
                self.before = Before::Unknown;
                return Some(2);
            }
            _ => self.before = Before::Operator,
        }
        Some(1)
    }

    /// 改行の後ろの `rest` から始まる行を足して、読み飛ばした空白の長さを返す。
    fn newline(&mut self, rest: &str) -> Option<usize> {
        match self.mode {
            Mode::LineComment => (self.mode, self.before) = (Mode::Code, Before::Unknown),
            Mode::Quoted(_) if self.language != Language::Php => return None,
            Mode::Regex { .. } => return None,
            _ => {}
        }
        let is_fixed = matches!(self.mode, Mode::Quoted(_) | Mode::Template) || self.templates > 0;
        if is_fixed {
            self.lines.push(Line {
                place: Place::Fixed,
                columns: 0,
                items: Vec::new(),
            });
            return Some(0);
        }
        self.line_mut().trim_end();
        let spaces = spaces(rest);
        let columns = rest[..spaces]
            .bytes()
            .map(|byte| if byte == b'\t' { self.tab_width } else { 1 })
            .sum();
        let closes = self.mode == Mode::Code && rest[spaces..].starts_with([')', ']', '}']);
        let place = match self.open.last() {
            Some(&(_, line)) if closes => {
                let is_outer = self.lines[line].place == Place::Outer;
                self.has_closed |= is_outer;
                if is_outer { Place::Outer } else { Place::Inner }
            }
            None if self.has_closed => {
                // 字下げがなくなると、前の行とつながる。
                if self.line_mut().is_joined() {
                    return None;
                }
                Place::Outer
            }
            _ => Place::Inner,
        };
        self.lines.push(Line {
            place,
            columns,
            items: Vec::new(),
        });
        Some(spaces)
    }
}

/// 先頭の、改行を除く空白の長さ。
fn spaces(text: &str) -> usize {
    text.len() - text.trim_start_matches([' ', '\t', '\r']).len()
}
