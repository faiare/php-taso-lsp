//! CSS。字句だけを読み、宣言と規則を 1 つずつの行に並べる。値の中は、引用符のほかは変えない。

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

use memchr::memmem;

use super::scan::{self, Embedded, Scanned, Scanner};
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Gap, Raw};

/// 規則の入れ子の上限。
const MAX_DEPTH: usize = 50;

/// 対になるものを `@end…` の名前だけでは決められないか、ブロックの途中にだけ書くもの。
const UNCLEAR: [&str; 13] = [
    "append",
    "canany",
    "cannot",
    "case",
    "default",
    "hassection",
    "hasstack",
    "overwrite",
    "section",
    "sectionmissing",
    "show",
    "stop",
    "verbatim",
];

/// 読んだ CSS。
pub struct Sheet<'a> {
    scanned: Scanned<'a>,
    /// `'` に書き換える `"` の位置。前から順。
    quotes: Vec<usize>,
    items: Vec<Item>,
}

struct Item {
    gap: Gap,
    kind: Kind,
}

enum Kind {
    Comment(Range<usize>),
    /// 1 つで行を占める `{{ … }}` やディレクティブと、`@if … @endif` の全体。中は並べ直さない。
    Embedded(Range<usize>),
    /// `@php … @endphp` の全体と、その中。
    PhpBlock(Range<usize>, Range<usize>),
    /// 宣言か、`@import …;` など。
    Statement {
        range: Range<usize>,
        /// 名前と値を分ける `:` の位置。
        colon: Option<usize>,
        is_ended: bool,
    },
    Rule {
        prelude: Range<usize>,
        /// セレクターを分ける `,` の位置。
        commas: Vec<usize>,
        items: Vec<Item>,
    },
}

/// 字句だけを読む。読み違えているかもしれなければ `None`。
pub fn words(scanner: &mut Scanner) -> Option<()> {
    while let Some(byte) = scanner.peek() {
        if scanner.embedded()?.is_some() {
            continue;
        }
        match byte {
            b'"' | b'\'' => scanner.string()?,
            b'/' if scanner.starts_with("/*") => scanner.comment()?,
            b'(' if is_plain_url(scanner) => plain_url(scanner)?,
            b'\\' => scanner.escape(),
            _ => scanner.at += 1,
        }
    }
    Some(())
}

/// `(` の前が `url` で、中に引用符がないか。
fn is_plain_url(scanner: &Scanner) -> bool {
    let at = scanner.at;
    let name = at.checked_sub(3).map(|from| &scanner.bytes[from..at]);
    name.is_some_and(|name| name.eq_ignore_ascii_case(b"url"))
        && scanner.bytes[at + 1..]
            .iter()
            .find(|byte| !byte.is_ascii_whitespace())
            .is_some_and(|byte| !b"\"'".contains(byte))
}

/// `(` から、対になる `)` まで。
fn plain_url(scanner: &mut Scanner) -> Option<()> {
    loop {
        if scanner.embedded()?.is_some() {
            continue;
        }
        match scanner.peek()? {
            b'\\' => scanner.escape(),
            b')' => {
                scanner.at += 1;
                return Some(());
            }
            _ => scanner.at += 1,
        }
    }
}

/// 規則と宣言に分ける。確かに分けられなければ `None`。
pub fn read(raw: Raw) -> Option<Sheet> {
    let ends = memmem::find_iter(raw.text.as_bytes(), b"@end");
    let scanner = Scanner::new(raw);
    let mut reader = Reader {
        ends: ends
            .map(|at| scanner.word(at + 4).to_ascii_lowercase())
            .collect(),
        scanner,
        quotes: Vec::new(),
    };
    let items = reader.items(0)?;
    Some(Sheet {
        scanned: reader.scanner.finish(),
        quotes: reader.quotes,
        items,
    })
}

struct Reader<'a> {
    scanner: Scanner<'a>,
    /// `@end…` の、`…` の部分。
    ends: HashSet<String>,
    quotes: Vec<usize>,
}

impl<'a> Reader<'a> {
    /// `}` か、終わりまで。
    fn items(&mut self, depth: usize) -> Option<Vec<Item>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut items = Vec::new();
        loop {
            let gap = self.gap();
            match self.scanner.peek() {
                None => return (depth == 0).then_some(items),
                Some(b'}') => {
                    self.scanner.at += 1;
                    return (depth > 0).then_some(items);
                }
                Some(_) => {}
            }
            let kind = self.item(depth)?;
            items.push(Item { gap, kind });
        }
    }

    fn gap(&mut self) -> Gap {
        let start = self.scanner.at;
        while self
            .scanner
            .peek()
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            self.scanner.at += 1;
        }
        let between = &self.scanner.bytes[start..self.scanner.at];
        match memchr::memchr_iter(b'\n', between).take(2).count() {
            0 if between.is_empty() => Gap::None,
            0 => Gap::Space,
            1 => Gap::Line,
            _ => Gap::Blank,
        }
    }

    fn item(&mut self, depth: usize) -> Option<Kind> {
        let start = self.scanner.at;
        if self.scanner.starts_with("/*") {
            self.scanner.comment()?;
            return Some(Kind::Comment(start..self.scanner.at));
        }
        let mut count = 0;
        while let Some(embedded) = self.embedded()? {
            count += 1;
            let range = start..self.scanner.at;
            if count == 1 && matches!(embedded, Embedded::Comment) {
                return Some(Kind::Comment(range));
            }
            if self.ends_line() {
                return Some(match embedded {
                    Embedded::PhpBlock(body) if count == 1 => Kind::PhpBlock(range, body),
                    _ => Kind::Embedded(range),
                });
            }
            while self.scanner.peek() == Some(b' ') {
                self.scanner.at += 1;
            }
        }
        self.statement(start, depth)
    }

    /// 後ろに、同じ行に続くものがないか。
    fn ends_line(&self) -> bool {
        let rest = &self.scanner.bytes[self.scanner.at..];
        let spaces = rest.iter().take_while(|byte| b" \t".contains(byte)).count();
        let rest = &rest[spaces..];
        rest.is_empty() || rest.starts_with(b"\n") || rest[0] == b'}' || rest.starts_with(b"/*")
    }

    /// `;`・`{`・`}` まで。`start` からの埋め込みは、もう読んである。
    fn statement(&mut self, start: usize, depth: usize) -> Option<Kind> {
        let is_at = self.scanner.bytes[start] == b'@';
        let is_charset = self.scanner.text[start..].starts_with("@charset");
        // CSS のコメントでない `//` や、余った `;`。
        if b"/;<".contains(&self.scanner.bytes[start]) && self.scanner.at == start {
            return None;
        }
        let mut commas = Vec::new();
        let mut colon = None;
        // `:` の前の名前が、空白で分かれているか。
        let mut has_gap = self.scanner.at > start && self.follows_space();
        let mut parentheses = 0_usize;
        // 最後にあるものの後ろに、`;` を足せるか。
        let mut can_end = true;
        let end = loop {
            let at = self.scanner.at;
            if let Some(embedded) = self.embedded()? {
                can_end = matches!(embedded, Embedded::Echo);
                continue;
            }
            let Some(byte) = self.scanner.peek() else {
                break None;
            };
            if byte.is_ascii_whitespace() {
                self.scanner.at += 1;
                continue;
            }
            if parentheses == 0 && b";{}".contains(&byte) {
                break Some(byte);
            }
            can_end = true;
            if colon.is_none() && byte != b':' && at > start && self.follows_space() {
                has_gap = true;
            }
            match byte {
                b'"' | b'\'' => self.string(!is_charset)?,
                b'/' if self.scanner.starts_with("/*") => {
                    self.scanner.comment()?;
                    can_end = false;
                }
                b'\\' => self.scanner.escape(),
                b'(' if is_plain_url(&self.scanner) => plain_url(&mut self.scanner)?,
                b'(' | b'[' => {
                    parentheses += 1;
                    self.scanner.at += 1;
                }
                b')' | b']' => {
                    parentheses = parentheses.checked_sub(1)?;
                    self.scanner.at += 1;
                }
                _ => {
                    if parentheses == 0 && byte == b',' {
                        commas.push(at);
                    }
                    if byte == b':' && colon.is_none() {
                        colon = Some(at);
                    }
                    self.scanner.at += 1;
                }
            }
        };
        if parentheses > 0 {
            return None;
        }
        let range = start..self.scanner.at;
        if end == Some(b'{') {
            // 変数の値としての `{ … }` は、空白も値の一部。
            if colon.is_some() && self.scanner.text[start..].starts_with("--") {
                return None;
            }
            self.scanner.at += 1;
            if is_at {
                commas.clear();
            }
            let items = self.items(depth + 1)?;
            return Some(Kind::Rule {
                prelude: range,
                commas,
                items,
            });
        }
        let colon = colon.filter(|&colon| !is_at && !has_gap && colon > start);
        if end == Some(b';') {
            self.scanner.at += 1;
        }
        // 規則の最後の宣言には、`;` を足す。
        let is_ended = end == Some(b';') || end == Some(b'}') && colon.is_some() && can_end;
        Some(Kind::Statement {
            range,
            colon,
            is_ended,
        })
    }

    /// すぐ前が空白か。
    fn follows_space(&self) -> bool {
        self.scanner.bytes[self.scanner.at - 1].is_ascii_whitespace()
    }

    fn string(&mut self, is_free: bool) -> Option<()> {
        let start = self.scanner.at;
        self.scanner.string()?;
        let end = self.scanner.at - 1;
        let inside = &self.scanner.text[start + 1..end];
        if is_free && self.scanner.bytes[start] == b'"' && is_plain(inside) {
            self.quotes.extend([start, end]);
        }
        Some(())
    }

    /// [`Scanner::embedded`] と同じ。`@if` などは、`@endif` までを 1 つとする。
    #[expect(clippy::option_option, reason = "閉じていないものと区別する")]
    fn embedded(&mut self) -> Option<Option<Embedded<'a>>> {
        // 知らない名前の `@end…` も、ブロックの終わり。
        if self.scanner.starts_with("@end") {
            return None;
        }
        let Some(embedded) = self.scanner.embedded()? else {
            return Some(None);
        };
        match &embedded {
            Embedded::Directive {
                name,
                has_arguments,
            } => {
                let name = name.to_ascii_lowercase();
                let is_part = name.starts_with("else") || name == "empty" && !has_arguments;
                if is_part || UNCLEAR.contains(&name.as_str()) {
                    return None;
                }
                if self.ends.contains(&name) {
                    self.block()?;
                }
            }
            Embedded::Island(body) => {
                let body = body.trim().trim_end_matches(';');
                let is_control = body.ends_with([':', '{']) || body.starts_with(['}']);
                if is_control || body.starts_with("end") {
                    return None;
                }
            }
            _ => {}
        }
        Some(Some(embedded))
    }

    /// 始まりのディレクティブの後ろから、対になる `@end…` まで。
    fn block(&mut self) -> Option<()> {
        let mut depth = 1_usize;
        while depth > 0 {
            match self.scanner.embedded()? {
                Some(Embedded::Directive {
                    name,
                    has_arguments,
                }) => {
                    let name = name.to_ascii_lowercase();
                    let is_middle = ["case", "default"].contains(&name.as_str());
                    if name.starts_with("end") {
                        depth -= 1;
                    } else if UNCLEAR.contains(&name.as_str()) && !is_middle {
                        return None;
                    } else if self.ends.contains(&name) && (name != "empty" || has_arguments) {
                        depth += 1;
                    }
                }
                Some(_) => {}
                None if self.scanner.starts_with("/*") => self.scanner.comment()?,
                None if self.scanner.starts_with("\\") => self.scanner.escape(),
                None if self.scanner.starts_with("@end") => {
                    // `@endadmin` など。
                    self.scanner.at += 4 + self.scanner.word(self.scanner.at + 4).len();
                    depth -= 1;
                }
                None => {
                    self.scanner.peek()?;
                    self.scanner.at += 1;
                }
            }
        }
        Some(())
    }
}

/// どちらの引用符で囲んでも、同じ文字列になるか。
fn is_plain(inside: &str) -> bool {
    let is_special = |text: &str| text.contains(['"', '\'', '\\', '{', '<', '@']);
    // `@@` は、`@` の文字になる。
    !is_special(&inside.replace("@@", ""))
}

impl<'a> Sheet<'a> {
    pub fn print(&self, layout: &mut Layout<'a>) {
        self.items(layout, &self.items);
    }

    /// 整形の前後で同じでなければならないもの。[`Self::print`] が決める、宣言の `:` やセレクターの `,` などの隣の
    /// 空白と、行の両端の空白は含まない。ほかの空白は、1 つでも違えば違うものになる。
    pub fn parts(&self) -> Vec<Cow<'a, str>> {
        let mut parts = Vec::new();
        self.collect(&mut parts, &self.items);
        parts
    }

    fn collect(&self, parts: &mut Vec<Cow<'a, str>>, items: &[Item]) {
        for item in items {
            match &item.kind {
                Kind::Comment(range) | Kind::Embedded(range) | Kind::PhpBlock(range, _) => {
                    self.collect_lines(parts, range.clone());
                }
                Kind::Statement {
                    range,
                    colon,
                    is_ended,
                } => {
                    let mut start = range.start;
                    if let Some(colon) = *colon {
                        self.collect_lines(parts, start..colon);
                        parts.push(":".into());
                        start = colon + 1;
                    }
                    self.collect_lines(parts, start..range.end);
                    if *is_ended {
                        parts.push(";".into());
                    }
                }
                Kind::Rule {
                    prelude,
                    commas,
                    items,
                } => {
                    let mut start = prelude.start;
                    for &comma in commas {
                        self.collect_lines(parts, start..comma);
                        parts.push(",".into());
                        start = comma + 1;
                    }
                    self.collect_lines(parts, start..prelude.end);
                    parts.push("{".into());
                    self.collect(parts, items);
                    parts.push("}".into());
                }
            }
        }
    }

    fn collect_lines(&self, parts: &mut Vec<Cow<'a, str>>, range: Range<usize>) {
        let lines = self.scanned.lines(range).into_iter().map(scan::trim);
        parts.extend(
            lines
                .filter(|line| !line.is_empty())
                .map(|line| self.written(line)),
        );
    }

    fn items(&self, layout: &mut Layout<'a>, items: &[Item]) {
        for (at, item) in items.iter().enumerate() {
            // 宣言の後ろの説明は、同じ行に残す。
            if at > 0 && item.gap < Gap::Line && matches!(item.kind, Kind::Comment(_)) {
                layout.text(" ");
            } else if at > 0 && item.gap == Gap::Blank {
                layout.blank_line();
            } else {
                layout.hard_line();
            }
            self.item(layout, &item.kind);
        }
    }

    fn item(&self, layout: &mut Layout<'a>, kind: &Kind) {
        match kind {
            Kind::Comment(range) | Kind::Embedded(range) => self.embedded(layout, range),
            Kind::PhpBlock(range, body) => self.php_block(layout, range, body),
            Kind::Statement {
                range,
                colon,
                is_ended,
            } => {
                if let Some(colon) = *colon {
                    layout
                        .verbatim(self.written(scan::trim(&self.scanned.text[range.start..colon])));
                    layout.text(":");
                    self.part(layout, colon + 1..range.end, " ");
                } else {
                    self.part(layout, range.clone(), "");
                }
                if *is_ended {
                    layout.text(";");
                }
            }
            Kind::Rule {
                prelude,
                commas,
                items,
            } => {
                let mut start = prelude.start;
                for &comma in commas {
                    self.part(layout, start..comma, "");
                    layout.text(",");
                    layout.hard_line();
                    start = comma + 1;
                }
                self.part(layout, start..prelude.end, "");
                layout.text(if prelude.is_empty() { "{" } else { " {" });
                layout.indent(|layout| self.items(layout, items));
                layout.hard_line();
                layout.text("}");
            }
        }
    }

    /// 並べ直さないもの。行の間の字下げの差は残す。
    fn embedded(&self, layout: &mut Layout<'a>, range: &Range<usize>) {
        let lines = self.scanned.lines(range.clone());
        layout.verbatim(lines[0]);
        if lines.len() > 1 {
            let first = self.scanned.indent_at(range.start);
            // 字下げだけの行は数えないので、後ろに印を付けて数える。
            let first = format!("{first}.");
            let rest = lines[1..].iter().copied();
            let common = scan::common_indent(rest.chain([first.as_str()]));
            following(layout, &lines[1..], common);
        }
    }

    fn php_block(&self, layout: &mut Layout<'a>, range: &Range<usize>, body: &Range<usize>) {
        let lines = self.scanned.lines(body.clone());
        let is_blank = |line: &str| scan::trim(line).is_empty();
        let (first, last) = (lines[0], lines[lines.len() - 1]);
        if lines.len() < 3 || !is_blank(first) || !is_blank(last) {
            self.embedded(layout, range);
            return;
        }
        let inside = &lines[1..lines.len() - 1];
        layout.text(&self.scanned.text[range.start..body.start]);
        layout.indent(|layout| {
            let common = scan::common_indent(inside.iter().copied());
            following(layout, inside, common);
        });
        layout.hard_line();
        layout.text(&self.scanned.text[body.end..range.end]);
    }

    /// 値かセレクター。中身があれば、前に `before` を置く。続きの行は 1 段深くし、その中の字下げの差は残す。
    fn part(&self, layout: &mut Layout<'a>, range: Range<usize>, before: &'static str) {
        let text = &self.scanned.text[range.clone()];
        let blank = |text: &str| text.len() - text.trim_start_matches([' ', '\t', '\n']).len();
        let start = range.start + blank(text);
        // 名前の次の行から始まる値は、続きの行とする。
        let is_below = !before.is_empty() && text[..start - range.start].contains('\n');
        let mut lines = self
            .scanned
            .lines(if is_below { range } else { start..range.end });
        while lines.len() > 1 && lines.last().is_some_and(|line| scan::trim(line).is_empty()) {
            lines.pop();
        }
        let first = scan::trim(lines[0]);
        if !first.is_empty() {
            layout.text(before);
            layout.verbatim(self.written(first));
        }
        let mut rest = lines.split_off(1);
        rest.retain(|line| !scan::trim(line).is_empty());
        let common = scan::common_indent(rest.iter().copied());
        let print = |layout: &mut Layout<'a>| {
            for line in &rest {
                layout.hard_line();
                layout.verbatim(self.written(scan::without(line, common)));
            }
        };
        // `(` から `)` までを分けて書いたものは、`)` を始まりに揃える。
        let is_wrapped = first.ends_with('(')
            && rest
                .last()
                .is_some_and(|line| scan::trim(line).starts_with(')'));
        if is_wrapped {
            print(layout);
        } else {
            layout.indent(print);
        }
    }

    /// `text`（中身の一部）の引用符を揃えたもの。
    fn written(&self, text: &'a str) -> Cow<'a, str> {
        let start = text.as_ptr().addr() - self.scanned.text.as_ptr().addr();
        let first = self.quotes.partition_point(|&at| at < start);
        let count = self.quotes[first..].partition_point(|&at| at < start + text.len());
        if count == 0 {
            return Cow::Borrowed(text);
        }
        let mut written = String::with_capacity(text.len());
        let mut from = 0;
        for at in &self.quotes[first..first + count] {
            written.push_str(&text[from..at - start]);
            written.push('\'');
            from = at - start + 1;
        }
        written.push_str(&text[from..]);
        Cow::Owned(written)
    }
}

fn following<'a>(layout: &mut Layout<'a>, lines: &[&'a str], common: usize) {
    for line in lines {
        layout.hard_line();
        layout.verbatim(scan::without(line, common));
    }
}
