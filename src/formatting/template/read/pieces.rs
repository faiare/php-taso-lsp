//! ソースを、前から順に区切る。

use std::collections::HashSet;
use std::ops::Range;

use mago_syntax::token::TokenKind as T;
use memchr::memmem;

use crate::blade::{self, balanced, is_php, island_end};
use crate::formatting::template::display;
use crate::formatting::template::tree::{
    Attribute, Comment, Directive, Echo, Gap, Head, Island, Node, Part, Raw, Tag, Value,
};

/// 閉じていない引数を探して、無駄に読んでよい字句の数。同じ所を何度も読んで、時間がかかり続けないようにする。
const MAX_WASTED: usize = 100_000;

pub enum Piece<'a> {
    Leaf(Node<'a>),
    /// ブロックの一部かもしれないもの。
    Control(Head<'a>, Control),
    /// 中身を読まない要素と、その中身。
    Raw(Tag<'a>, Raw<'a>),
    Open(Tag<'a>),
    Close(&'a str),
}

/// ブロックの中の役目。名前は小文字で、PHP の波括弧は `{`。
pub enum Control {
    Open(String),
    /// `@else`・`@case` など。
    Middle(String),
    /// `@end…` の `…`。
    Close(String),
}

pub struct Pieces<'a> {
    /// それぞれの前の空白と、区切ったもの。
    pub list: Vec<(Gap, Option<Piece<'a>>)>,
    /// 最後の後ろの空白。
    pub end: Gap,
}

/// `source` を区切る。閉じていないものがあれば `None`。
pub fn split(source: &str, is_blade: bool) -> Option<Pieces<'_>> {
    let mut reader = Reader {
        source,
        bytes: source.as_bytes(),
        at: 0,
        is_blade,
        ends: if is_blade {
            ends(source)
        } else {
            HashSet::new()
        },
        list: Vec::new(),
        wasted: 0,
    };
    let end = reader.read()?;
    Some(Pieces {
        list: reader.list,
        end,
    })
}

/// `@end…` の、`…` の部分。
fn ends(source: &str) -> HashSet<String> {
    let found = memmem::find_iter(source.as_bytes(), b"@end");
    let mut ends: HashSet<String> = found
        .map(|at| word(&source[at + 4..]).to_ascii_lowercase())
        .collect();
    // `@endif` か、別の名前で閉じるもの。
    for name in [
        "hassection",
        "sectionmissing",
        "hasstack",
        "section",
        "cannot",
        "canany",
    ] {
        ends.insert(name.to_owned());
    }
    ends
}

/// 先頭から続く、正規表現の `\w+`。
fn word(text: &str) -> &str {
    let is_word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    &text[..text.bytes().take_while(|byte| is_word(byte)).count()]
}

struct Reader<'a> {
    source: &'a str,
    bytes: &'a [u8],
    at: usize,
    is_blade: bool,
    ends: HashSet<String>,
    list: Vec<(Gap, Option<Piece<'a>>)>,
    /// 閉じていない引数を探して、無駄に読んだ字句の数。
    wasted: usize,
}

impl<'a> Reader<'a> {
    /// 最後まで読んで、終わりの空白を返す。
    fn read(&mut self) -> Option<Gap> {
        let mut follows_php = false;
        loop {
            let mut gap = self.gap();
            if follows_php && gap == Gap::Line && self.is_eaten() {
                gap = Gap::Eaten;
            }
            if self.at == self.bytes.len() {
                return Some(gap);
            }
            let piece = self.piece()?;
            follows_php = match &piece {
                Piece::Leaf(Node::Echo(echo)) => echo.close == "?>",
                Piece::Leaf(Node::Php(_)) | Piece::Control(Head::Php(_), _) => true,
                _ => false,
            };
            self.list.push((gap, Some(piece)));
        }
    }

    fn gap(&mut self) -> Gap {
        let start = self.at;
        let rest = self.bytes[start..].iter();
        self.at += rest.take_while(|byte| byte.is_ascii_whitespace()).count();
        let mut lines = memchr::memchr_iter(b'\n', &self.bytes[start..self.at]);
        match (self.at > start, lines.next(), lines.next()) {
            (false, ..) => Gap::None,
            (true, None, _) => Gap::Space,
            (true, Some(_), None) => Gap::Line,
            (true, Some(_), Some(_)) => Gap::Blank,
        }
    }

    /// 直前の空白が、`?>` のすぐ後の改行だけか。
    fn is_eaten(&self) -> bool {
        let before = &self.source[..self.at];
        let before = before.strip_suffix('\n').unwrap_or(before);
        before.strip_suffix('\r').unwrap_or(before).ends_with("?>")
    }

    fn rest(&self) -> &'a str {
        &self.source[self.at..]
    }

    /// `end` までを読んだものとして返す。
    fn take(&mut self, end: usize) -> &'a str {
        let text = &self.source[self.at..end];
        self.at = end;
        text
    }

    /// `text` を探して、その終わりまでを読む。
    fn through(&mut self, skipped: usize, text: &str) -> Option<&'a str> {
        let from = self.at + skipped;
        let found = memmem::find(self.bytes.get(from..)?, text.as_bytes())?;
        Some(self.take(from + found + text.len()))
    }

    /// `close` で終わるコメント。
    fn comment(&mut self, close: &str) -> Option<Comment<'a>> {
        let start = self.at;
        let text = self.through(4, close)?;
        // 1 行のものでは使わない。長い行にいくつもあるとき、行の始まりを何度も探さない。
        let indent = if text.contains('\n') {
            let line = memchr::memrchr(b'\n', &self.bytes[..start]).map_or(0, |at| at + 1);
            let line = &self.source[line..start];
            &line[..line.len() - line.trim_start().len()]
        } else {
            ""
        };
        Some(Comment { text, indent })
    }

    fn piece(&mut self) -> Option<Piece<'a>> {
        let rest = self.rest();
        if is_php(rest.as_bytes()) {
            return self.php();
        }
        if rest.starts_with("<!--") {
            return Some(Piece::Leaf(Node::HtmlComment(self.comment("-->")?)));
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            return Some(Piece::Leaf(Node::Declaration(self.through(2, ">")?)));
        }
        if rest.starts_with("</") && self.starts_name(2) {
            self.at += 2;
            let start = self.at;
            self.skip(|next| next == '>')?;
            let name = self.source[start..self.at].trim();
            self.at += 1;
            return Some(Piece::Close(name));
        }
        if rest.starts_with('<') && self.starts_name(1) {
            return self.tag();
        }
        if self.is_blade {
            if rest.starts_with("{{--") {
                return Some(Piece::Leaf(Node::BladeComment(self.comment("--}}")?)));
            }
            if rest.starts_with("{{") || rest.starts_with("{!!") {
                return Some(Piece::Leaf(Node::Echo(self.echo()?)));
            }
            if self.is_directive()
                && let Some(piece) = self.directive()?
            {
                return Some(piece);
            }
        }
        self.text().map(|text| Piece::Leaf(Node::Word(text)))
    }

    /// 地の文の、空白かほかのものの手前まで。
    fn text(&mut self) -> Option<&'a str> {
        let start = self.at;
        loop {
            let rest = self.rest();
            if self.is_blade && (rest.starts_with("@{{") || rest.starts_with("@{!!")) {
                let close = if rest.starts_with("@{{") { "}}" } else { "!!}" };
                self.through(3, close)?;
            } else if self.is_blade && rest.starts_with("@@") {
                self.at += 2 + word(&rest[2..]).len();
            } else {
                self.at += rest.chars().next().map_or(0, char::len_utf8);
            }
            let rest = self.rest();
            let is_tag = rest.starts_with('<')
                && (self.starts_name(1) || rest[1..].starts_with(['/', '!', '?']));
            let is_blade = self.is_blade
                && (rest.starts_with("{{") || rest.starts_with("{!!") || self.is_directive());
            if rest.is_empty()
                || rest.starts_with(|next: char| next.is_ascii_whitespace())
                || is_tag
                || is_blade
            {
                return Some(&self.source[start..self.at]);
            }
        }
    }

    fn echo(&mut self) -> Option<Echo<'a>> {
        let rest = self.rest();
        let (open, close) = if rest.starts_with("{!!") {
            ("{!!", "!!}")
        } else if rest.starts_with("{{{") {
            ("{{{", "}}}")
        } else {
            ("{{", "}}")
        };
        let whole = self.through(open.len(), close)?;
        let body = &whole[open.len()..whole.len() - close.len()];
        Some(Echo { open, body, close })
    }

    /// `<?php … ?>` と `<?= … ?>`。
    fn php(&mut self) -> Option<Piece<'a>> {
        let start = self.at;
        let end = island_end(self.bytes, start);
        let is_echo = self.rest().starts_with("<?=");
        let inside = start + if is_echo { 3 } else { 5 };
        let (stop, next) = end.unwrap_or((self.bytes.len(), self.bytes.len()));
        let body = &self.source[inside..stop];
        self.at = next;
        if is_echo {
            end?;
            return Some(Piece::Leaf(Node::Echo(Echo {
                open: "<?=",
                body,
                close: "?>",
            })));
        }
        let island = Island {
            body,
            is_closed: end.is_some(),
            is_silent: is_silent(body),
        };
        Some(match php_control(body) {
            Some(control) => Piece::Control(Head::Php(island), control),
            None => Piece::Leaf(Node::Php(island)),
        })
    }

    /// `@` から始まる名前があるか。メールアドレスの途中などは除く。
    fn is_directive(&self) -> bool {
        let is_inside = self.at > 0 && {
            let before = self.bytes[self.at - 1];
            before.is_ascii_alphanumeric() || before == b'_' || before == b'@'
        };
        !is_inside && self.rest().starts_with('@') && self.rest()[1..].starts_with(is_letter)
    }

    /// `@if (…)` など。ディレクティブでなければ、読まずに `Some(None)`。
    #[expect(clippy::option_option, reason = "閉じていないものと区別する")]
    fn directive(&mut self) -> Option<Option<Piece<'a>>> {
        let start = self.at;
        let Some(directive) = self.written()? else {
            return Some(None);
        };
        let name = directive.name.to_ascii_lowercase();
        if directive.arguments.is_none() {
            if name == "php" {
                let block = self.through(0, "@endphp")?;
                let body = &block[..block.len() - "@endphp".len()];
                return Some(Some(Piece::Leaf(Node::PhpBlock(body))));
            }
            if name == "verbatim" {
                self.at = start;
                return Some(Some(Piece::Leaf(Node::Verbatim(
                    self.through(0, "@endverbatim")?,
                ))));
            }
        }
        let is_middle = name == "empty" && directive.arguments.is_none()
            || name == "case"
            || name == "default"
            || name.starts_with("else");
        let control = if is_middle {
            Control::Middle(name)
        } else if ["stop", "show", "append", "overwrite"].contains(&name.as_str()) {
            Control::Close("section".to_owned())
        } else if let Some(closed) = name.strip_prefix("end") {
            Control::Close(closed.to_owned())
        } else if self.ends.contains(&name) && !(name == "section" && has_value(directive)) {
            Control::Open(name)
        } else {
            return Some(Some(Piece::Leaf(Node::Directive(directive))));
        };
        Some(Some(Piece::Control(Head::Blade(directive), control)))
    }

    /// ディレクティブの名前と引数。知らない名前なら、読まずに `Some(None)`。
    #[expect(clippy::option_option, reason = "閉じていないものと区別する")]
    fn written(&mut self) -> Option<Option<Directive<'a>>> {
        let rest = &self.rest()[1..];
        let mut name = word(rest);
        if rest[name.len()..].starts_with("::") {
            name = &rest[..name.len() + 2 + word(&rest[name.len() + 2..]).len()];
        }
        let lower = name.to_ascii_lowercase();
        let closed = lower.strip_prefix("end").unwrap_or(&lower);
        let is_known = blade::DIRECTIVES
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
            || self.ends.contains(closed);
        let after = &rest[name.len()..];
        let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
        let has_arguments = after[spaces..].starts_with('(') && (is_known || spaces == 0);
        if !is_known && !has_arguments {
            return Some(None);
        }
        let end = self.at + 1 + name.len();
        if !has_arguments {
            self.at = end;
            return Some(Some(Directive {
                name,
                arguments: None,
            }));
        }
        let open = end + spaces;
        let mut read = 0;
        let Some(close) = balanced(self.bytes, open, |_| read += 1) else {
            // 知らないものは、PHP でないかもしれない。
            self.wasted += read;
            let gives_up = is_known || self.wasted > MAX_WASTED;
            return if gives_up { None } else { Some(None) };
        };
        self.at = close;
        let arguments = Some(&self.source[open + 1..close - 1]);
        Some(Some(Directive { name, arguments }))
    }

    fn tag(&mut self) -> Option<Piece<'a>> {
        self.at += 1;
        let start = self.at;
        self.skip(|next| next.is_ascii_whitespace() || "/>\"'".contains(next))?;
        let name = &self.source[start..self.at];
        let mut attributes = Vec::new();
        let is_closed = loop {
            self.gap();
            let rest = self.rest();
            if rest.starts_with("/>") {
                self.at += 2;
                break true;
            }
            if rest.starts_with('>') {
                self.at += 1;
                break false;
            }
            if rest.starts_with('/') {
                self.at += 1;
                continue;
            }
            attributes.push(self.attribute()?);
        };
        let tag = Tag {
            name,
            attributes,
            is_closed,
        };
        if !is_closed && display::is_raw(name) {
            let raw = Raw {
                text: self.raw(name)?,
                is_blade: self.is_blade,
            };
            return Some(Piece::Raw(tag, raw));
        }
        Some(Piece::Open(tag))
    }

    /// `skipped` バイト後ろから、タグの名前が始まるか。`{{ $tag }}` でもよい。
    fn starts_name(&self, skipped: usize) -> bool {
        let rest = &self.rest()[skipped..];
        let is_echo = self.is_blade && (rest.starts_with("{{") || rest.starts_with("{!!"));
        rest.starts_with(is_letter) || is_echo || rest.starts_with("<?=")
    }

    /// `</name>` までの中身。
    fn raw(&mut self, name: &str) -> Option<&'a str> {
        let name = display::fixed(name);
        let start = self.at;
        let mut from = start;
        loop {
            let found = from + memmem::find(&self.bytes[from..], b"</")?;
            let rest = &self.source[found + 2..];
            let is_same = rest
                .get(..name.len())
                .is_some_and(|written| written.eq_ignore_ascii_case(name));
            if is_same && rest[name.len()..].trim_start().starts_with('>') {
                self.at = found;
                self.through(0, ">")?;
                return Some(&self.source[start..found]);
            }
            from = found + 2;
        }
    }

    fn attribute(&mut self) -> Option<Attribute<'a>> {
        let rest = self.rest();
        if is_php(rest.as_bytes()) {
            return Some(match self.php()? {
                Piece::Leaf(Node::Echo(echo)) => Attribute::Echo(echo),
                Piece::Leaf(Node::Php(island)) | Piece::Control(Head::Php(island), _) => {
                    Attribute::Php(island)
                }
                _ => return None,
            });
        }
        if self.is_blade {
            if rest.starts_with("{{--") {
                return Some(Attribute::Comment(self.through(4, "--}}")?));
            }
            if rest.starts_with("{{") || rest.starts_with("{!!") {
                let start = self.at;
                let echo = self.echo()?;
                if self.ends_attribute() {
                    return Some(Attribute::Echo(echo));
                }
                // `{{ $name }}="…"` など。
                self.at = start;
            } else if rest.starts_with('@') && !self.is_event() {
                let start = self.at;
                if let Some(directive) = self.written()? {
                    // `@if($a)class="b"@endif` は、続けて書ける。
                    return Some(Attribute::Directive(directive));
                }
                self.at = start;
            }
        }
        let start = self.at;
        self.skip(|next| next.is_ascii_whitespace() || "=>/".contains(next))?;
        if self.at == start {
            // `=` から始まるものなど。
            return None;
        }
        let name = &self.source[start..self.at];
        let after = self.at;
        self.gap();
        if !self.rest().starts_with('=') {
            self.at = after;
            return Some(Attribute::Plain { name, value: None });
        }
        self.at += 1;
        self.gap();
        let quote = self
            .rest()
            .chars()
            .next()
            .filter(|next| "\"'".contains(*next));
        let start = self.at + usize::from(quote.is_some());
        self.at = start;
        let parts = match quote {
            Some(quote) => self.parts(|next| next == quote)?,
            None => self.parts(|next| next.is_ascii_whitespace() || next == '>')?,
        };
        self.at += usize::from(quote.is_some());
        Some(Attribute::Plain {
            name,
            value: Some(Value { quote, parts }),
        })
    }

    /// `@click="…"`・`@click.away` のように、ディレクティブでない属性か。
    fn is_event(&self) -> bool {
        let rest = &self.rest()[1..];
        let after = &rest[word(rest).len()..];
        after.starts_with(['=', '.', ':', '-']) && !after.starts_with("::")
    }

    /// 属性が、ここで終わるか。
    fn ends_attribute(&self) -> bool {
        let rest = self.rest();
        // `{{ $a }}{{ $b }}` は、1 つの名前かもしれないので、分けない。
        rest.starts_with('@')
            || rest.starts_with(|next: char| next.is_ascii_whitespace() || "/>".contains(next))
    }

    /// [`Self::skip`] で読み飛ばすものを、部分に分けて返す。
    fn parts(&mut self, is_end: impl Fn(char) -> bool) -> Option<Vec<Part<'a>>> {
        let mut parts = Vec::new();
        let mut start = self.at;
        self.walk(is_end, |source, range, part| {
            if start < range.start {
                parts.push(Part::Text(&source[start..range.start]));
            }
            start = range.end;
            parts.push(part);
        })?;
        if start < self.at {
            parts.push(Part::Text(&self.source[start..self.at]));
        }
        Some(parts)
    }

    /// `is_end` の文字の手前まで進む。`{{ … }}`・PHP・ディレクティブの引数の中は見ない。
    fn skip(&mut self, is_end: impl Fn(char) -> bool) -> Option<()> {
        self.walk(is_end, |_, _, _| {})
    }

    /// [`Self::skip`] と同じに進み、中を見ないものを、その範囲と一緒に `seen` に渡す。
    fn walk(
        &mut self,
        is_end: impl Fn(char) -> bool,
        mut seen: impl FnMut(&'a str, Range<usize>, Part<'a>),
    ) -> Option<()> {
        let source = self.source;
        loop {
            let rest = self.rest();
            let start = self.at;
            if is_php(rest.as_bytes()) {
                let (stop, end) = island_end(self.bytes, start)?;
                self.at = end;
                let part = if rest.starts_with("<?=") {
                    Part::Echo(Echo {
                        open: "<?=",
                        body: &source[start + 3..stop],
                        close: "?>",
                    })
                } else {
                    Part::Other(&source[start..end])
                };
                seen(source, start..end, part);
                continue;
            }
            if self.is_blade {
                if rest.starts_with("{{--") {
                    let comment = self.through(4, "--}}")?;
                    seen(source, start..self.at, Part::Other(comment));
                    continue;
                }
                if rest.starts_with("{{") || rest.starts_with("{!!") {
                    let echo = self.echo()?;
                    // `@{{ … }}` は、書かれたまま出力される。
                    let is_escaped = source[..start].ends_with('@');
                    let part = if is_escaped {
                        Part::Other(&source[start..self.at])
                    } else {
                        Part::Echo(echo)
                    };
                    seen(source, start..self.at, part);
                    continue;
                }
                if self.is_directive() {
                    let name = word(&rest[1..]);
                    let after = &rest[1 + name.len()..];
                    let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
                    let is_known = blade::DIRECTIVES
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(name));
                    if is_known && after[spaces..].starts_with('(') {
                        let open = start + 1 + name.len() + spaces;
                        self.at = balanced(self.bytes, open, |_| {})?;
                        let arguments = Some(&source[open + 1..self.at - 1]);
                        let directive = Directive { name, arguments };
                        seen(source, start..self.at, Part::Directive(directive));
                        continue;
                    }
                }
            }
            let next = rest.chars().next()?;
            if is_end(next) {
                return Some(());
            }
            self.at += next.len_utf8();
        }
    }
}

fn is_letter(next: char) -> bool {
    next.is_ascii_alphabetic()
}

/// `@section('title', '値')` のように、中身を引数で渡しているか。
fn has_value(directive: Directive) -> bool {
    let Some(arguments) = directive.arguments else {
        return false;
    };
    let wrapped = format!("({arguments})");
    let (mut depth, mut has_comma, mut is_last) = (0_usize, false, false);
    balanced(wrapped.as_bytes(), 0, |token| match token.kind {
        T::LeftParenthesis | T::LeftBracket | T::LeftBrace => depth += 1,
        T::RightParenthesis | T::RightBracket | T::RightBrace => depth = depth.saturating_sub(1),
        T::Comma if depth == 1 => is_last = true,
        kind if !kind.is_trivia() && is_last => has_comma = true,
        _ => {}
    });
    has_comma
}

/// `switch (…) {` の名前。`}` で終わるが、`case` で分ける。
pub const BRACED_SWITCH: &str = "switch {";

/// `<?php … ?>` の中身から、前後の空白とコメントを除いたもの。
fn code(body: &str) -> &str {
    let body = body.trim();
    if !["//", "#", "/*"].iter().any(|mark| body.contains(mark)) {
        return body;
    }
    // 行の終わりまでのコメントが、足した `)` を含まないようにする。
    let wrapped = format!("({body}\n)");
    let (mut start, mut end) = (None, 0);
    let close = balanced(wrapped.as_bytes(), 0, |token| {
        let at = token.start.offset as usize;
        if at > 0 && at <= body.len() && !token.kind.is_trivia() {
            start.get_or_insert(at - 1);
            end = at - 1 + token.value.len();
        }
    });
    match (start, close) {
        (Some(start), Some(close)) if close == wrapped.len() => &body[start..end],
        _ => body,
    }
}

/// `<?php … ?>` の中身が、ブロックの一部か。
pub fn php_control(body: &str) -> Option<Control> {
    let body = code(body).trim_end_matches(';').trim_end();
    let name = word(body);
    let after = body[name.len()..].trim_start();
    let is_alone = after.is_empty();
    match name {
        "endif" | "endforeach" | "endfor" | "endwhile" | "endswitch" if is_alone => {
            Some(Control::Close(name[3..].to_owned()))
        }
        "if" | "foreach" | "for" | "while" | "switch" if after.starts_with('(') => {
            let close = balanced(after.as_bytes(), 0, |_| {})?;
            match after[close..].trim() {
                ":" => Some(Control::Open(name.to_owned())),
                "{" if name == "switch" => Some(Control::Open(BRACED_SWITCH.to_owned())),
                "{" => Some(Control::Open("{".to_owned())),
                _ => None,
            }
        }
        "elseif" | "else" | "case" | "default" if after.ends_with(':') && !after.contains(';') => {
            Some(Control::Middle(name.to_owned()))
        }
        "" if body == "}" => Some(Control::Close("{".to_owned())),
        "" => {
            let after = body.strip_prefix('}')?.trim_start();
            let is_else = after.starts_with("else") && after.ends_with('{');
            (is_else && !after.contains(';')).then(|| Control::Middle("}".to_owned()))
        }
        _ => None,
    }
}

/// 何も出力しないと言える PHP か。呼び出しは出力することがあるので、1 行のものでは、代入のほかにないときだけ。
fn is_silent(body: &str) -> bool {
    let prints = ["echo", "print", "include", "require", "render"];
    !prints.iter().any(|name| body.contains(name))
        && (body.contains('\n') || !body.contains('(') || is_assignment(body))
}

/// `$a = …` か。値は変数に入るので、呼び出しがあっても出力しないとみなす。
fn is_assignment(body: &str) -> bool {
    let Some(rest) = body.trim_start().strip_prefix('$') else {
        return false;
    };
    let is_name = |next: char| next.is_alphanumeric() || next == '_';
    let rest = rest.trim_start_matches(is_name).trim_start();
    // `$a == f()` は代入でない。
    rest.starts_with('=') && !rest.starts_with("==")
}
