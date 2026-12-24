//! JavaScript・CSS・HTML の中に書いた Blade と PHP を読み飛ばし、空白を変えてはならない改行を覚える。

use std::ops::Range;

use mago_database::file::FileId;
use mago_span::Position;
use mago_syntax::lexer::Lexer;
use mago_syntax::settings::LexerSettings;
use mago_syntax::token::TokenKind as T;
use mago_syntax_core::input::Input;
use memchr::memmem;

use crate::blade::{self, balanced, is_php, island_end};
use crate::formatting::template::tree::Raw;

/// 字下げと、行の終わりの空白。全角の空白などは、文字として残す。
const BLANK: [char; 4] = [' ', '\t', '\r', '\x0c'];

/// 名前のすぐ後に `(` を書ける、CSS の規則。Blade は、知らない名前を書かれたまま出力する。
const CSS_RULES: [&str; 4] = ["container", "media", "scope", "supports"];

pub fn trim(line: &str) -> &str {
    line.trim_matches(BLANK)
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches(BLANK).len()]
}

/// 空でない行に共通する字下げの長さ。
pub fn common_indent<'a>(lines: impl Iterator<Item = &'a str>) -> usize {
    let mut filled = lines.filter(|line| !trim(line).is_empty());
    let Some(first) = filled.next().map(indent_of) else {
        return 0;
    };
    filled.fold(first.len(), |common, line| {
        let shared = first.bytes().zip(indent_of(line).bytes());
        shared.take(common).take_while(|(a, b)| a == b).count()
    })
}

/// 共通の字下げを除いた行。
pub fn without(line: &str, common: usize) -> &str {
    line.get(common..).unwrap_or("")
}

/// 埋め込まれたもの。
pub enum Embedded<'a> {
    /// 値を書き出す `{{ … }}`・`<?= … ?>`。
    Echo,
    Comment,
    /// `<?php … ?>` の中。
    Island(&'a str),
    /// `@php … @endphp` の中。
    PhpBlock(Range<usize>),
    Directive {
        name: &'a str,
        has_arguments: bool,
    },
}

pub struct Scanner<'a> {
    pub text: &'a str,
    pub bytes: &'a [u8],
    pub at: usize,
    is_blade: bool,
    /// `@verbatim` の中か。
    is_verbatim: bool,
    kept: Vec<Range<usize>>,
}

impl<'a> Scanner<'a> {
    pub fn new(raw: Raw<'a>) -> Self {
        Self {
            text: raw.text,
            bytes: raw.text.as_bytes(),
            at: 0,
            is_blade: raw.is_blade,
            is_verbatim: false,
            kept: Vec::new(),
        }
    }

    /// `from` から `end` までだけを読むもの。見つけたものは [`Self::absorb`] で戻す。
    pub fn part(&self, from: usize, end: usize) -> Self {
        Self {
            text: &self.text[..end],
            bytes: &self.bytes[..end],
            at: from,
            is_blade: self.is_blade,
            is_verbatim: self.is_verbatim,
            kept: Vec::new(),
        }
    }

    pub fn absorb(&mut self, part: Self) {
        self.kept.extend(part.kept);
    }

    pub fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    pub fn starts_with(&self, text: &str) -> bool {
        self.bytes[self.at.min(self.bytes.len())..].starts_with(text.as_bytes())
    }

    /// 中の改行の後ろの空白を、変えないようにする。
    pub fn keep(&mut self, range: Range<usize>) {
        if self.bytes[range.clone()].contains(&b'\n') {
            self.kept.push(range);
        }
    }

    /// `skipped` バイト後ろから `text` を探し、その終わりまで進む。
    pub fn through(&mut self, skipped: usize, text: &str) -> Option<()> {
        let from = self.at + skipped;
        let found = memmem::find(self.bytes.get(from..)?, text.as_bytes())?;
        self.at = from + found + text.len();
        Some(())
    }

    /// 先頭から続く、正規表現の `\w*`。
    pub fn word(&self, from: usize) -> &'a str {
        let rest = self.bytes.get(from..).unwrap_or_default();
        let is_word = |byte: &&u8| byte.is_ascii_alphanumeric() || **byte == b'_';
        &self.text[from..from + rest.iter().take_while(is_word).count()]
    }

    /// `\` と、その次の文字。次が改行なら、行をまたいで続く文字列の一部。
    pub fn escape(&mut self) {
        let end = (self.at + 2).min(self.bytes.len());
        self.keep(self.at..end);
        self.at = end;
    }

    /// 引用符から、対になる引用符まで。文字列の途中で行が終われば `None`。
    pub fn string(&mut self) -> Option<()> {
        let quote = self.peek()?;
        self.at += 1;
        loop {
            if self.embedded()?.is_some() {
                continue;
            }
            match self.peek()? {
                b'\\' => self.escape(),
                b'\n' => return None,
                byte => {
                    self.at += 1;
                    if byte == quote {
                        return Some(());
                    }
                }
            }
        }
    }

    /// `/* … */`。
    pub fn comment(&mut self) -> Option<()> {
        let start = self.at;
        self.through(2, "*/")?;
        self.keep_comment(start..self.at);
        Some(())
    }

    /// 2 行目からがどれも `*` で始まるコメントは、字下げを変えてよい。
    fn keep_comment(&mut self, range: Range<usize>) {
        let mut rest = self.text[range.clone()].lines().skip(1);
        if !rest.all(|line| trim(line).starts_with('*')) {
            self.keep(range);
        }
    }

    /// Blade か PHP があれば、読み飛ばして返す。なければ進まずに `Some(None)`。閉じていなければ `None`。
    #[expect(clippy::option_option, reason = "閉じていないものと区別する")]
    pub fn embedded(&mut self) -> Option<Option<Embedded<'a>>> {
        match self.peek() {
            Some(b'<') if is_php(&self.bytes[self.at..]) => self.island().map(Some),
            Some(b'@') if self.is_verbatim => {
                if !self.starts_with("@endverbatim") {
                    return Some(None);
                }
                self.is_verbatim = false;
                self.directive()
            }
            Some(b'{') if self.is_blade && !self.is_verbatim => self.echo(),
            Some(b'@') if self.is_blade => {
                if self.starts_with("@{{") || self.starts_with("@{!!") {
                    return self.escaped_echo().map(Some);
                }
                self.directive()
            }
            _ => Some(None),
        }
    }

    #[expect(clippy::option_option, reason = "閉じていないものと区別する")]
    fn echo(&mut self) -> Option<Option<Embedded<'a>>> {
        let start = self.at;
        if self.starts_with("{{--") {
            self.through(4, "--}}")?;
            return Some(Some(Embedded::Comment));
        }
        let (open, close) = if self.starts_with("{!!") {
            ("{!!", "!!}")
        } else if self.starts_with("{{{") {
            ("{{{", "}}}")
        } else if self.starts_with("{{") {
            ("{{", "}}")
        } else {
            return Some(None);
        };
        self.through(open.len(), close)?;
        self.php(start + open.len()..self.at - close.len());
        Some(Some(Embedded::Echo))
    }

    /// `@{{ … }}`。中は、ほかのテンプレートの式。
    fn escaped_echo(&mut self) -> Option<Embedded<'a>> {
        let start = self.at;
        let close = if self.starts_with("@{{") { "}}" } else { "!!}" };
        self.through(3, close)?;
        if self.bytes[start..self.at].contains(&b'`') {
            self.keep(start..self.at);
        }
        Some(Embedded::Echo)
    }

    fn island(&mut self) -> Option<Embedded<'a>> {
        let start = self.at;
        let is_echo = self.starts_with("<?=");
        let (stop, next) = island_end(self.bytes, start)?;
        let inside = start + if is_echo { 3 } else { 5 };
        self.php(inside..stop);
        self.at = next;
        let body = &self.text[inside..stop];
        // `?>` のすぐ後の改行は PHP が取り除くので、次の行に字下げを足すと、値の後ろに空白ができる。
        let prints = is_echo || body.contains("echo");
        let is_joined = self.peek() == Some(b'\n')
            && self
                .bytes
                .get(next + 1)
                .is_some_and(|byte| !byte.is_ascii_whitespace());
        if prints && is_joined {
            self.keep(next..next + 1);
        }
        Some(if is_echo {
            Embedded::Echo
        } else {
            Embedded::Island(body)
        })
    }

    #[expect(clippy::option_option, reason = "閉じていないものと区別する")]
    fn directive(&mut self) -> Option<Option<Embedded<'a>>> {
        let start = self.at;
        let before = start.checked_sub(1).map(|at| self.bytes[at]);
        let name = self.word(start + 1);
        let is_inside =
            before.is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'@');
        if is_inside || !name.starts_with(|next: char| next.is_ascii_alphabetic()) {
            return Some(None);
        }
        let end = start + 1 + name.len();
        let spaces = self.bytes[end..].iter();
        let spaces = spaces.take_while(|byte| b" \t".contains(byte)).count();
        let is_known = blade::DIRECTIVES
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name));
        let open = end + spaces;
        let is_rule = CSS_RULES.contains(&name);
        let has_arguments =
            self.bytes.get(open) == Some(&b'(') && (is_known || spaces == 0 && !is_rule);
        if !is_known && !has_arguments {
            return Some(None);
        }
        self.at = end;
        if has_arguments {
            self.at = balanced(self.bytes, open, |_| {})?;
            self.php(open + 1..self.at - 1);
        } else if name.eq_ignore_ascii_case("php") {
            self.through(0, "@endphp")?;
            let body = end..self.at - "@endphp".len();
            self.php(body.clone());
            return Some(Some(Embedded::PhpBlock(body)));
        } else if name.eq_ignore_ascii_case("verbatim") {
            self.is_verbatim = true;
        }
        Some(Some(Embedded::Directive {
            name,
            has_arguments,
        }))
    }

    /// PHP の断片のうち、行をまたぐ文字列とコメントを残す。
    fn php(&mut self, range: Range<usize>) {
        if !self.bytes[range.clone()].contains(&b'\n') {
            return;
        }
        let start = Position::new(u32::try_from(range.start).unwrap_or(u32::MAX));
        let input = Input::anchored_at(FileId::zero(), &self.bytes[range.clone()], start);
        let mut lexer = Lexer::scripting(input, LexerSettings::default());
        let mut document = None;
        while let Some(token) = lexer.advance() {
            let Ok(token) = token else {
                self.keep(range);
                return;
            };
            let from = token.start.offset as usize;
            let whole = from..from + token.value.len();
            match token.kind {
                T::DocumentStart(_) => document = Some(from),
                T::DocumentEnd => {
                    if let Some(from) = document.take() {
                        self.keep(from..whole.end);
                    }
                }
                T::Whitespace => {}
                T::MultiLineComment | T::DocBlockComment => self.keep_comment(whole),
                _ => self.keep(whole),
            }
        }
        if let Some(from) = document {
            self.keep(from..range.end);
        }
    }

    pub fn finish(mut self) -> Scanned<'a> {
        self.kept.sort_unstable_by_key(|range| range.start);
        let mut kept: Vec<Range<usize>> = Vec::with_capacity(self.kept.len());
        for range in self.kept {
            match kept.last_mut() {
                Some(last) if range.start < last.end => last.end = last.end.max(range.end),
                _ => kept.push(range),
            }
        }
        Scanned {
            text: self.text,
            kept,
        }
    }
}

/// 読み終えたもの。
pub struct Scanned<'a> {
    pub text: &'a str,
    /// 改行の後ろの空白を変えてはならない範囲。重ならず、前から順。
    kept: Vec<Range<usize>>,
}

impl<'a> Scanned<'a> {
    /// `range` を、字下げを変えてよい改行で分ける。どれも、終わりの空白を除く。
    pub fn lines(&self, range: Range<usize>) -> Vec<&'a str> {
        let mut lines = Vec::new();
        let mut start = range.start;
        let mut next = self.kept.partition_point(|kept| kept.end <= range.start);
        for found in memchr::memchr_iter(b'\n', &self.text.as_bytes()[range.clone()]) {
            let at = range.start + found;
            while self.kept.get(next).is_some_and(|kept| kept.end <= at) {
                next += 1;
            }
            if self.kept.get(next).is_none_or(|kept| at < kept.start) {
                lines.push(self.text[start..at].trim_end_matches(BLANK));
                start = at + 1;
            }
        }
        lines.push(self.text[start..range.end].trim_end_matches(BLANK));
        lines
    }

    /// `at` のある行の字下げ。
    pub fn indent_at(&self, at: usize) -> &'a str {
        let start = memchr::memrchr(b'\n', &self.text.as_bytes()[..at]).map_or(0, |line| line + 1);
        indent_of(&self.text[start..at])
    }
}
