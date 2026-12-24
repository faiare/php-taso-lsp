//! 画面に出る空白の比べ方。整形器の木を使わず、ソースの文字だけから決める。
//!
//! Blade と PHP の部分を決まった文字に置き換え、HTML の決まりで空白をまとめる。`@if` などは、どの枝を通るかで
//! 隣り合うものが変わるので、枝の組み合わせをいくつか選び、それぞれの文字列を作る。

use std::fmt::Write as _;

/// 前後の空白が画面に出ないタグ。
const BLOCK: &str = " address article aside blockquote body br caption center col colgroup dd details dialog dir div dl \
    dt fieldset figcaption figure footer form h1 h2 h3 h4 h5 h6 header hgroup hr html legend li main menu nav ol \
    optgroup option p pre search section summary table tbody td tfoot th thead tr ul x-slot ";
/// 中の両端の空白だけが、画面に出ないタグ。
const BOX: &str = " audio button meter object progress select video ";
/// 画面に出ず、前後の空白がつながるタグ。
const HIDDEN: &str = " base head link meta param script source style template title track ";
/// 中身が別の所に出るブロック。
const ELSEWHERE: &str = " section push pushonce pushif prepend prependonce slot ";
const LOOPS: &str = " for foreach forelse while ";
/// `@end…` のない名前で終わるもの。
const ENDS: &str = " stop show append overwrite ";

fn is_in(list: &str, name: &str) -> bool {
    list.contains(&format!(" {name} "))
}

#[derive(Debug)]
enum Token<'a> {
    Text(&'a str),
    Space,
    /// 値を出すもの。
    Value,
    /// 何も出さず、前後の空白がつながるもの。
    Nothing,
    Open(String),
    Close(String),
    /// 中身の空白がそのまま出るもの。
    Exact(&'a str),
    /// ディレクティブの小文字の名前と、引数。
    Directive(String, &'a str),
}

/// すべてのブロックで同じ番号の枝を選ぶ回数。最後は、どの枝もない。
const UNIFORM: usize = 4;
/// ブロックごとに違う枝を選ぶ回数。入れ子の内と外で、違う番号の枝を通す。
const MIXED: usize = 12;

/// `round` 回目に、`ordinal` 番目のブロックで選ぶ枝。`count` なら、どれも選ばない。
fn pick(round: usize, ordinal: usize, count: usize) -> usize {
    if round < UNIFORM {
        return round;
    }
    let mixed = (round * 0x9E37 + ordinal).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed >> 32) % (count + 1)
}

/// 枝の選び方ごとの、画面に出る文字列。違いは、どれか 1 つにでも現れる。
pub fn rendered(source: &str) -> Vec<String> {
    let tokens = tokens(source);
    let blocks = blocks(&tokens);
    let renders = (0..UNIFORM + MIXED).map(|round| {
        let mut screen = Screen::default();
        // 整形は、ファイルの両端の空白を詰める。
        screen.edge();
        screen.render(&tokens, &blocks, 0..tokens.len(), round);
        screen.text
    });
    renders.collect()
}

/// 最初の違いの前後。同じなら `None`。
pub fn difference(before: &str, after: &str) -> Option<String> {
    let pairs = rendered(before).into_iter().zip(rendered(after));
    for (before, after) in pairs {
        if before == after {
            continue;
        }
        let (one, other): (Vec<_>, Vec<_>) = (before.chars().collect(), after.chars().collect());
        let same = one.iter().zip(&other).take_while(|(a, b)| a == b).count();
        let near = |text: &[char]| -> String {
            let end = text.len().min(same + 30);
            text[same.saturating_sub(40)..end].iter().collect()
        };
        return Some(format!("{:?} → {:?}", near(&one), near(&other)));
    }
    None
}

/// `text` から始まるものの長さ。文字列とコメントの中の括弧は数えない。
fn balanced(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let (mut depth, mut at) = (0_usize, 0);
    while at < bytes.len() {
        match bytes[at] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            quote @ (b'\'' | b'"') => {
                at += 1;
                while *bytes.get(at)? != quote {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => at += text[at..].find("*/")? + 1,
            b'/' if bytes.get(at + 1) == Some(&b'/') => at += text[at..].find('\n')?,
            _ => {}
        }
        at += 1;
    }
    None
}

fn word(text: &str) -> &str {
    let end = text.find(|next: char| !next.is_ascii_alphanumeric() && next != '_');
    &text[..end.unwrap_or(text.len())]
}

/// 先頭の `open` から `close` の終わりまでの長さ。閉じていなければ、最後まで。
fn through(text: &str, open: &str, close: &str) -> usize {
    let found = text[open.len()..].find(close);
    found.map_or(text.len(), |at| open.len() + at + close.len())
}

/// Blade か PHP の、タグの中でも読み飛ばすものの長さ。
fn island(text: &str) -> Option<usize> {
    let pairs = [("{{--", "--}}"), ("{{", "}}"), ("{!!", "!!}"), ("<?", "?>")];
    let found = pairs.into_iter().find(|(open, _)| text.starts_with(open));
    found.map(|(open, close)| through(text, open, close))
}

/// `@name (…)` の名前・引数・長さ。
fn directive(text: &str) -> Option<(String, &str, usize)> {
    let name = word(text.strip_prefix('@')?);
    if !name.starts_with(|next: char| next.is_ascii_alphabetic()) {
        return None;
    }
    let after = &text[1 + name.len()..];
    let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
    let arguments = if after[spaces..].starts_with('(') {
        balanced(&after[spaces..])
    } else {
        None
    };
    let (written, length) = match arguments {
        Some(length) => (&after[spaces..spaces + length], spaces + length),
        None => ("", 0),
    };
    Some((name.to_ascii_lowercase(), written, 1 + name.len() + length))
}

/// `<name …>` の長さ。
fn tag(text: &str) -> Option<usize> {
    let mut at = 1;
    let mut quote = None;
    while at < text.len() {
        let rest = &text[at..];
        if let Some(length) = island(rest) {
            at += length;
            continue;
        }
        let next = rest.chars().next()?;
        match quote {
            Some(open) if next == open => quote = None,
            Some(_) => {}
            None if next == '>' => return Some(at + 1),
            None if next == '"' || next == '\'' => quote = Some(next),
            None if next == '@' => {
                if let Some((_, arguments, length)) = directive(rest)
                    && !arguments.is_empty()
                {
                    at += length;
                    continue;
                }
            }
            None => {}
        }
        at += next.len_utf8();
    }
    None
}

fn tokens(source: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut braces = Vec::new();
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        let next = rest.chars().next().unwrap_or_default();
        if next.is_ascii_whitespace() {
            tokens.push(Token::Space);
            at += rest.len()
                - rest
                    .trim_start_matches(|next: char| next.is_ascii_whitespace())
                    .len();
            continue;
        }
        if rest.starts_with("@{{") || rest.starts_with("@{!!") {
            let length = 1 + island(&rest[1..]).unwrap_or(0);
            tokens.push(Token::Text(&rest[..length]));
            at += length;
            continue;
        }
        if let Some(escaped) = rest.strip_prefix("@@") {
            let length = 2 + word(escaped).len();
            tokens.push(Token::Text(&rest[..length]));
            at += length;
            continue;
        }
        if rest.starts_with("<!--") {
            tokens.push(Token::Nothing);
            at += through(rest, "<!--", "-->");
            continue;
        }
        if let Some(length) = island(rest) {
            let is_silent = rest.starts_with("{{--") || rest.starts_with("<?php");
            tokens.push(if let Some(name) = control(&rest[..length], &mut braces) {
                Token::Directive(name, "")
            } else if is_silent {
                Token::Nothing
            } else {
                Token::Value
            });
            at += length;
            // PHP は、`?>` のすぐ後の改行を出さない。
            if rest.starts_with("<?") && source[at..].starts_with('\n') {
                at += 1;
            }
            continue;
        }
        let is_name =
            |next: Option<char>| next.is_some_and(|next| next.is_ascii_alphabetic() || next == '{');
        let is_close = rest.starts_with("</") && is_name(rest[2..].chars().next());
        if next == '<' && (is_close || rest.starts_with("<!") || is_name(rest[1..].chars().next()))
        {
            let Some(length) = tag(rest) else {
                tokens.push(Token::Text(rest));
                break;
            };
            let start = if is_close { 2 } else { 1 };
            let name = rest[start..length]
                .split(|next: char| next.is_ascii_whitespace() || "/><".contains(next));
            let name = name
                .into_iter()
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            at += length;
            if is_close {
                tokens.push(Token::Close(name));
                continue;
            }
            let is_raw = ["pre", "textarea", "script", "style"].contains(&name.as_str());
            let is_closed = rest[..length].ends_with("/>");
            tokens.push(Token::Open(name.clone()));
            if is_raw && !is_closed {
                let lower = source[at..].to_ascii_lowercase();
                let length = lower.find(&format!("</{name}")).unwrap_or(lower.len());
                if name == "pre" || name == "textarea" {
                    tokens.push(Token::Exact(&source[at..at + length]));
                }
                at += length;
            }
            continue;
        }
        let before = source[..at].chars().next_back();
        let is_inside =
            before.is_some_and(|before| before.is_ascii_alphanumeric() || before == '_');
        if !is_inside && let Some((name, arguments, length)) = directive(rest) {
            at += length;
            if name == "php" && arguments.is_empty() {
                at += through(&source[at..], "", "@endphp");
                tokens.push(Token::Nothing);
            } else if !name.ends_with("verbatim") {
                tokens.push(Token::Directive(name, arguments));
            }
            continue;
        }
        tokens.push(Token::Text(&rest[..next.len_utf8()]));
        at += next.len_utf8();
    }
    tokens
}

/// `<?php if (…): ?>` のように、流れを変えるだけのものの名前。`braces` は、`{` で開いているもの。
fn control(island: &str, braces: &mut Vec<String>) -> Option<String> {
    let body = island.strip_prefix("<?php")?.strip_suffix("?>")?;
    let body = body.trim().trim_end_matches(';').trim_end();
    let closes = body.starts_with('}');
    let start = body.trim_start_matches('}').trim_start();
    let name = word(start).to_ascii_lowercase();
    if closes && start.is_empty() {
        return braces.pop().map(|name| format!("end{name}"));
    }
    let after = start[name.len()..].trim_start();
    let after = if after.starts_with('(') {
        after[balanced(after)?..].trim_start()
    } else {
        after
    };
    let is_start = ["if", "foreach", "for", "while"].contains(&name.as_str());
    let is_branch = ["else", "elseif"].contains(&name.as_str());
    match after {
        "" if name.starts_with("end") => Some(name),
        ":" if is_start || is_branch => Some(name),
        "{" if is_start && !closes => {
            braces.push(name.clone());
            Some(name)
        }
        "{" if is_branch && closes => Some(name),
        _ => None,
    }
}

/// 始まるものの位置ごとの、分ける所と終わりの位置。ブロックに属さないものは空。
fn blocks(tokens: &[Token]) -> Vec<Vec<usize>> {
    let mut blocks = vec![Vec::new(); tokens.len()];
    let mut open: Vec<(usize, &str, Vec<usize>)> = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        let Token::Directive(name, arguments) = token else {
            continue;
        };
        let closed = name
            .strip_prefix("end")
            .or(is_in(ENDS, name).then_some("section"));
        if let Some(closed) = closed {
            let is_same = |open: &str| match closed {
                "if" => ["if", "hassection", "sectionmissing", "hasstack"].contains(&open),
                "can" => ["can", "cannot", "canany"].contains(&open),
                _ => open == closed,
            };
            if let Some(position) = open.iter().rposition(|(_, open, _)| is_same(open)) {
                open.truncate(position + 1);
                if let Some((start, _, mut marks)) = open.pop() {
                    marks.push(at);
                    blocks[start] = marks;
                }
            }
        } else if name.starts_with("else") || name == "case" || name == "default" {
            let owner = open.iter_mut().rev().find(|(_, open, _)| {
                let is_switch = *open == "switch";
                is_switch != name.starts_with("else")
                    && !is_in(LOOPS, open)
                    && !is_in(ELSEWHERE, open)
            });
            if let Some((_, _, marks)) = owner {
                marks.push(at);
            }
        } else if name == "empty" && arguments.is_empty() {
            if let Some((_, _, marks)) = open.iter_mut().rev().find(|open| open.1 == "forelse") {
                marks.push(at);
            }
        } else {
            open.push((at, name, Vec::new()));
        }
    }
    blocks
}

/// 画面に出る文字を、空白をまとめながら足していく。
#[derive(Default)]
struct Screen {
    text: String,
    /// まだ出していない空白がある。
    has_space: bool,
    /// 後ろに文字がまだない、出した空白の位置。行の終わりなら画面に出ない。
    hanging: Option<usize>,
    /// 直前が行の始まりか空白で、次の空白は出ない。
    is_trimmed: bool,
}

impl Screen {
    fn space(&mut self) {
        if self.has_space && !self.is_trimmed {
            self.hanging = Some(self.text.len());
            self.text.push(' ');
            self.is_trimmed = true;
        }
        self.has_space = false;
    }

    fn glyph(&mut self, text: &str) {
        self.space();
        self.text.push_str(text);
        self.is_trimmed = false;
        self.hanging = None;
    }

    /// 空白がそのまま出る中身。式の書き方だけは変わってよい。
    fn exact(&mut self, text: &str) {
        let mut at = 0;
        while let Some(next) = text[at..].chars().next() {
            let length = if text[at..].starts_with("@{") {
                2
            } else if let Some(length) = island(&text[at..]) {
                self.text.push('□');
                at += length;
                continue;
            } else {
                next.len_utf8()
            };
            self.text.push_str(&text[at..at + length]);
            at += length;
        }
        self.is_trimmed = false;
        self.hanging = None;
    }

    fn edge(&mut self) {
        if let Some(at) = self.hanging.take() {
            self.text.remove(at);
        }
        self.has_space = false;
        self.is_trimmed = true;
    }

    fn tag(&mut self, name: &str, is_close: bool) {
        let slash = if is_close { "/" } else { "" };
        let is_block = is_in(BLOCK, name) || name.starts_with("x-slot:");
        if is_block || is_close && is_in(BOX, name) {
            self.edge();
        } else if !is_in(HIDDEN, name) {
            self.space();
        }
        write!(self.text, "<{slash}{name}>").unwrap();
        let is_replaced = ["img", "input", "textarea", "iframe", "canvas"].contains(&name);
        if is_in(BOX, name) {
            self.is_trimmed = !is_close;
            self.hanging = None;
        } else if is_replaced {
            self.is_trimmed = false;
            self.hanging = None;
        }
    }

    /// `round` 回目の枝だけを出す。繰り返しは 2 周する。
    fn render(
        &mut self,
        tokens: &[Token],
        blocks: &[Vec<usize>],
        range: std::ops::Range<usize>,
        round: usize,
    ) {
        let mut at = range.start;
        while at < range.end {
            match &tokens[at] {
                Token::Text(text) => self.glyph(text),
                Token::Space => self.has_space = true,
                Token::Value => self.glyph("□"),
                Token::Nothing => {}
                Token::Open(name) => self.tag(name, false),
                Token::Close(name) => self.tag(name, true),
                Token::Exact(text) => {
                    self.exact(text);
                }
                Token::Directive(name, _) => {
                    if let Some(&end) = blocks[at].last() {
                        // 選ばなかった枝の中も数え、前後で同じ番号にする。
                        let ordinal = blocks[..at]
                            .iter()
                            .filter(|marks| !marks.is_empty())
                            .count();
                        let picked = pick(round, ordinal, blocks[at].len());
                        let is_elsewhere = is_in(ELSEWHERE, name);
                        if is_elsewhere {
                            self.edge();
                        }
                        let mut start = at + 1;
                        for (branch, &mark) in blocks[at].iter().enumerate() {
                            let rounds = if is_in(LOOPS, name) && branch == 0 {
                                2
                            } else {
                                1
                            };
                            for _ in 0..rounds {
                                if branch == picked {
                                    self.render(tokens, blocks, start..mark, round);
                                }
                            }
                            start = mark + 1;
                        }
                        if is_elsewhere {
                            self.edge();
                        }
                        at = end;
                    } else if !["break", "continue"].contains(&name.as_str())
                        && !name.starts_with("end")
                    {
                        self.glyph(&format!("@{name}"));
                    }
                }
            }
            at += 1;
        }
    }
}
