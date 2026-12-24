//! 幅に収まるように折って、文字列にする。
//!
//! 並べ方を木でなく 1 本の列（[`Step`]）で持ち、前から 1 度だけたどる。まとまりが 1 行に収まるかは、幅の分だけ
//! 先を見れば分かる。

use std::borrow::Cow;

use crate::formatting::{Options, Style};

#[derive(Debug)]
enum Step<'a> {
    /// 改行を含まない。
    Text(Cow<'a, str>),
    /// 改行を含んでもよい。2 行目からは字下げしない。
    Verbatim(Cow<'a, str>),
    /// 字下げしてある行の並び。
    Lines(Vec<Line>),
    /// 改行で終わっても、後ろを字下げしない [`Self::Verbatim`]。
    Literal(&'a str),
    /// 改行を含む文字列。2 行目からの字下げを、最も浅いものが今の字下げになるように、同じだけ動かす。2 つ目が
    /// あれば、それも行の字下げの 1 つとみなす。
    Shifted(&'a str, Option<&'a str>),
    /// 囲むまとまりを折るときだけ改行し、折らないときは空白（`true`）か何もなし。
    Line(bool),
    /// 次の区切りまでが収まらないときだけ改行し、収まれば空白。
    Fill,
    /// `?>` のすぐ後の、PHP が消す改行。次の行に字下げが要るなら、空白が出てしまうので何も置かない。
    Eaten,
    /// 次の区切りの空白は、表示に影響する。`?>` のすぐ後の改行は PHP が消すので、字下げのない所では改行しない。
    Keep,
    /// いつも改行する。`true` なら空行も置く。
    Break(bool),
    /// まとまりの始まり。`true` なら、必ず折る。
    Open(bool),
    Close,
    Indent,
    Dedent,
    /// 字下げを、いまの行の始まりから数え直す。`Release` で戻す。
    Anchor,
    Release,
    /// 次の区切りまでが収まらないなら、ここまでの幅を数えない。`Recount` か改行で戻す。
    Discount,
    Recount,
    /// ここから中身が始まる。前にある何行もの開始タグを、中身の区切りで数えない。
    Start,
}

/// 整形してある 1 行。
#[derive(Debug, PartialEq, Eq)]
pub struct Line {
    /// 字下げの深さ。
    pub level: usize,
    /// 改行を含むなら、その後ろは文字列かコメントの中で、字下げしない。
    pub text: String,
}

/// 並べるものを、前から足していく。
#[derive(Debug)]
pub struct Layout<'a> {
    steps: Vec<Step<'a>>,
    /// 閉じていないまとまりの、始まりの位置。
    open: Vec<usize>,
    tab_width: usize,
    style: Style,
}

/// 字下げと幅。
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub width: usize,
    pub tab_width: usize,
    pub uses_tabs: bool,
}

impl<'a> Layout<'a> {
    pub fn new(options: Options) -> Self {
        Self {
            steps: Vec::new(),
            open: Vec::new(),
            tab_width: options.tab_width,
            style: options.style,
        }
    }

    /// PHP の書き方。
    pub fn style(&self) -> Style {
        self.style
    }

    /// 1 段の桁。
    pub fn tab_width(&self) -> usize {
        self.tab_width
    }

    /// 改行を含まない文字列。
    pub fn text(&mut self, text: impl Into<Cow<'a, str>>) {
        self.steps.push(Step::Text(text.into()));
    }

    /// 2 行目からを、書かれたとおりに残す文字列。改行があれば、囲むまとまりを折る。
    pub fn verbatim(&mut self, text: impl Into<Cow<'a, str>>) {
        let text = text.into();
        if text.contains('\n') {
            self.break_open();
        }
        self.steps.push(Step::Verbatim(text));
    }

    /// 相対的な字下げを保って、全体を今の字下げに合わせる文字列。最も浅い行が、今の字下げになる。`indent` も、
    /// 行の字下げの 1 つとみなす。
    pub fn shifted(&mut self, text: &'a str, indent: Option<&'a str>) {
        if text.contains('\n') {
            self.break_open();
            self.steps.push(Step::Shifted(text, indent));
        } else {
            self.text(text);
        }
    }

    /// 囲むまとまりを折らない [`Self::verbatim`]。
    pub fn hugged(&mut self, text: impl Into<Cow<'a, str>>) {
        self.steps.push(Step::Verbatim(text.into()));
    }

    /// 整形してある行。字下げは、最初の行を置いた行から数える。囲むまとまりを折らない。
    pub fn lines(&mut self, lines: Vec<Line>) {
        self.steps.push(Step::Lines(lines));
    }

    /// 前後も含めて、空白を足してはならない文字列。改行があれば、囲むまとまりを折る。
    pub fn literal(&mut self, text: &'a str) {
        if text.contains('\n') {
            self.break_open();
        }
        self.steps.push(Step::Literal(text));
    }

    /// 折るときは改行、折らないときは空白。
    pub fn line(&mut self) {
        self.steps.push(Step::Line(true));
    }

    /// 折るときは改行、折らないときは何もなし。
    pub fn soft_line(&mut self) {
        self.steps.push(Step::Line(false));
    }

    /// 次の区切りまでが収まらないときだけ改行する空白。
    pub fn fill(&mut self) {
        self.steps.push(Step::Fill);
    }

    /// `?>` のすぐ後の、PHP が消す改行。
    pub fn eaten_line(&mut self) {
        self.steps.push(Step::Eaten);
    }

    /// `?>` のすぐ後に置く次の区切りで、空白が出るようにする。
    pub fn keep_space(&mut self) {
        self.steps.push(Step::Keep);
    }

    pub fn hard_line(&mut self) {
        self.break_open();
        self.steps.push(Step::Break(false));
    }

    pub fn blank_line(&mut self) {
        self.break_open();
        self.steps.push(Step::Break(true));
    }

    /// 1 行に収まれば折らないまとまり。
    pub fn group(&mut self, inside: impl FnOnce(&mut Self)) {
        self.open.push(self.steps.len());
        self.steps.push(Step::Open(false));
        inside(self);
        self.open.pop();
        self.steps.push(Step::Close);
    }

    /// 囲むまとまりを、必ず折る。
    pub fn break_open(&mut self) {
        // 折ると決めたまとまりの外側は、もう決めてある。
        for &open in self.open.iter().rev() {
            if matches!(self.steps[open], Step::Open(true)) {
                break;
            }
            self.steps[open] = Step::Open(true);
        }
    }

    pub fn indent(&mut self, inside: impl FnOnce(&mut Self)) {
        self.steps.push(Step::Indent);
        inside(self);
        self.steps.push(Step::Dedent);
    }

    /// 行の途中から始まるもの。中の字下げは、外側の深さでなく、始まる行の字下げから数える。
    pub fn anchored(&mut self, inside: impl FnOnce(&mut Self)) {
        self.steps.push(Step::Anchor);
        inside(self);
        self.steps.push(Step::Release);
    }

    /// 折れない長いものに続く `inside`。すぐ後ろも収まらないなら、`inside` だけの幅で折る。
    pub fn after_long(&mut self, inside: impl FnOnce(&mut Self)) {
        self.steps.push(Step::Discount);
        inside(self);
        self.steps.push(Step::Recount);
    }

    /// 開始タグの後ろの、中身の始まり。
    pub fn start(&mut self) {
        self.steps.push(Step::Start);
    }

    /// 文字列と、空白を残すために行をつなげたか。`capacity` は、できる文字列の長さの見込み。
    pub fn print(&self, shape: Shape, capacity: usize) -> (String, bool) {
        let mut output = Output {
            text: String::with_capacity(capacity),
            column: 0,
            discount: 0,
            line: 0,
            indent: 0,
            line_indent: 0,
            has_started: false,
            keeps_space: false,
            is_joined: false,
            shape,
        };
        let mut anchored: Vec<usize> = Vec::new();
        // 最後に終わった、行の途中から始まるものの、終わった行と字下げ。
        let mut last_anchor = (usize::MAX, 0);
        // 開いているまとまりを折るかと、その中の最後の区切りのある行。
        let mut open: Vec<(bool, usize)> = vec![(true, 0)];
        for (at, step) in self.steps.iter().enumerate() {
            let (is_broken, line) = open.last().copied().unwrap_or((true, 0));
            match step {
                Step::Text(text) | Step::Verbatim(text) => output.write(text),
                Step::Lines(lines) => output.write_lines(lines),
                Step::Literal(text) => {
                    output.write(text);
                    output.has_started = true;
                }
                Step::Shifted(text, indent) => output.shifted(text, *indent),
                Step::Line(_) if is_broken => output.newline(false),
                Step::Line(true) => output.write(" "),
                Step::Line(false) => {}
                // 前の要素が何行にもなったら、その後ろに続けない。
                Step::Fill
                    if is_broken
                        && (output.line > line
                            || !self.fits(at + 1, output.left().saturating_sub(1))) =>
                {
                    output.newline(false);
                }
                Step::Fill => output.write(" "),
                Step::Eaten if is_broken && output.indent == 0 => output.newline(false),
                Step::Eaten => {}
                Step::Keep => output.keeps_space = true,
                Step::Break(is_blank) => output.newline(*is_blank),
                Step::Open(must_break) => {
                    let breaks = is_broken && (*must_break || !self.fits(at, output.left()));
                    open.push((breaks, output.line));
                }
                Step::Close => {
                    open.pop();
                }
                Step::Indent => output.indent += 1,
                Step::Dedent => output.indent -= 1,
                Step::Anchor => {
                    anchored.push(output.indent);
                    if !output.is_at_start() {
                        // 空白なしで続くものは、前のものと揃える。前のものが折った行から数えると、続くたびに深くなる。
                        let (line, indent) = last_anchor;
                        output.indent = if line == output.line {
                            indent
                        } else {
                            output.line_indent
                        };
                    }
                }
                Step::Release => {
                    last_anchor = (output.line, output.indent);
                    output.indent = anchored.pop().unwrap_or_default();
                }
                Step::Discount if is_broken && !self.fits(at + 1, output.left()) => {
                    let start = output.line_indent * shape.tab_width;
                    output.discount = output.column.saturating_sub(start);
                }
                Step::Discount => {}
                Step::Recount => output.discount = 0,
                Step::Start => {}
            }
            if matches!(
                step,
                Step::Line(_) | Step::Fill | Step::Break(_) | Step::Start
            ) && let Some((_, line)) = open.last_mut()
            {
                *line = output.line;
            }
        }
        (output.text, output.is_joined)
    }

    /// `from` から、折れる所までが `left` 桁に収まるか。`from` のまとまりは折らず、その後ろのまとまりは折れるとする。
    fn fits(&self, from: usize, mut left: usize) -> bool {
        // 折らないまとまりの深さ。0 なら、囲むまとまりは折ると決まっている。
        let mut depth = 0_usize;
        let starts_group = matches!(self.steps[from], Step::Open(_));
        let mut is_after = false;
        for step in &self.steps[from..] {
            let used = match step {
                Step::Literal(text) => match text.split_once('\n') {
                    Some((first, _)) => return width(first) <= left,
                    None => width(text),
                },
                Step::Text(text) => width(text),
                Step::Verbatim(text) => match text.split_once('\n') {
                    Some((first, _)) => return width(first) <= left,
                    None => width(text),
                },
                Step::Lines(lines) => {
                    let first = lines[0].text.split('\n').next().unwrap_or_default();
                    if lines.len() > 1 || first.len() < lines[0].text.len() {
                        return width(first) <= left;
                    }
                    width(first)
                }
                Step::Shifted(text, _) => {
                    return width(text.lines().next().unwrap_or_default()) <= left;
                }
                Step::Break(_) => return true,
                Step::Line(_) | Step::Fill if depth == 0 => return true,
                Step::Line(true) | Step::Fill => 1,
                Step::Open(true) => {
                    // 中の最初の改行までを見る。
                    depth = 0;
                    0
                }
                Step::Open(false) if is_after => 0,
                Step::Open(false) => {
                    depth += 1;
                    0
                }
                Step::Close => {
                    depth = depth.saturating_sub(1);
                    is_after |= starts_group && depth == 0;
                    0
                }
                Step::Line(false)
                | Step::Eaten
                | Step::Keep
                | Step::Indent
                | Step::Dedent
                | Step::Anchor
                | Step::Release
                | Step::Discount
                | Step::Recount
                | Step::Start => 0,
            };
            if used > left {
                return false;
            }
            left -= used;
        }
        true
    }
}

fn width(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.chars().map(columns).sum()
    }
}

/// 全角と絵文字は 2 桁、前の文字に重なるものは 0 桁。Prettier と同じ。
fn columns(next: char) -> usize {
    match next {
        '\u{300}'..='\u{36F}' | '\u{200B}'..='\u{200D}' | '\u{FE00}'..='\u{FE0F}' => 0,
        // ハングルの字母、CJK の記号・仮名・漢字・ハングル、互換漢字、全角の形、絵文字、追加の漢字。
        '\u{1100}'..='\u{115F}'
        | '\u{2E80}'..='\u{303E}'
        | '\u{3041}'..='\u{3247}'
        | '\u{3250}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{A4CF}'
        | '\u{A960}'..='\u{A97C}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE10}'..='\u{FE19}'
        | '\u{FE30}'..='\u{FE6B}'
        | '\u{FF01}'..='\u{FF60}'
        | '\u{FFE0}'..='\u{FFE6}'
        | '\u{1F300}'..='\u{1F64F}'
        | '\u{1F680}'..='\u{1F6FF}'
        | '\u{1F900}'..='\u{1F9FF}'
        | '\u{1FA70}'..='\u{1FAFF}'
        | '\u{20000}'..='\u{3FFFD}' => 2,
        _ => 1,
    }
}

struct Output {
    text: String,
    column: usize,
    /// 折る所を決めるときに、`column` から除く桁数。
    discount: usize,
    /// 改行した回数。
    line: usize,
    indent: usize,
    /// 書いている行の字下げ。
    line_indent: usize,
    /// 書いている行に、字下げか文字を置いたか。
    has_started: bool,
    /// 次の改行の代わりに、出力される空白を置くか。
    keeps_space: bool,
    /// 改行の代わりに空白を置いたことがあるか。
    is_joined: bool,
    shape: Shape,
}

impl Output {
    fn left(&self) -> usize {
        let column = if self.is_at_start() {
            self.indent * self.shape.tab_width
        } else {
            self.column - self.discount
        };
        self.shape.width.saturating_sub(column)
    }

    fn is_at_start(&self) -> bool {
        !self.has_started
    }

    fn write(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.keeps_space = false;
        // 字下げは、書くものがあるときに置く。空の行に空白を残さない。
        if self.is_at_start() && !text.starts_with('\n') {
            self.start();
        }
        self.text.push_str(text);
        self.has_started = !text.ends_with('\n');
        match text.rsplit_once('\n') {
            Some((_, last)) => {
                self.column = width(last);
                self.discount = 0;
            }
            None => self.column += width(text),
        }
    }

    /// 行の始まりに、字下げを置く。
    fn start(&mut self) {
        let (unit, count) = if self.shape.uses_tabs {
            ('\t', self.indent)
        } else {
            (' ', self.indent * self.shape.tab_width)
        };
        self.text.extend(std::iter::repeat_n(unit, count));
        self.column = self.indent * self.shape.tab_width;
        self.line_indent = self.indent;
        self.has_started = true;
    }

    fn write_lines(&mut self, lines: &[Line]) {
        let around = self.indent;
        let base = if self.is_at_start() {
            self.indent
        } else {
            self.line_indent
        };
        for (at, line) in lines.iter().enumerate() {
            if at > 0 {
                self.newline(false);
            }
            self.indent = base + line.level;
            self.write(&line.text);
            // 最後の行には、閉じる括弧が続く。
            if at > 0 && at + 1 == lines.len() && line.text.is_empty() {
                self.start();
            }
        }
        self.indent = around;
    }

    fn shifted(&mut self, text: &str, indent: Option<&str>) {
        let columns = |line: &str| -> usize {
            let spaces = line.chars().take_while(|next| next.is_whitespace());
            spaces
                .map(|next| {
                    if next == '\t' {
                        self.shape.tab_width
                    } else {
                        1
                    }
                })
                .sum()
        };
        let mut lines = text.split('\n');
        let first = lines.next().unwrap_or_default();
        let lines: Vec<_> = lines.map(|line| (columns(line), line.trim())).collect();
        let written = lines.iter().filter(|(_, line)| !line.is_empty());
        let shallowest = written
            .map(|(column, _)| *column)
            .chain(indent.map(columns))
            .min()
            .unwrap_or(0);
        self.write(first.trim_end());
        for (column, line) in lines {
            self.newline(false);
            if line.is_empty() {
                continue;
            }
            // 字下げの 1 段に満たない分は、空白で足す。
            let extra = column - shallowest;
            let (tabs, spaces) = if self.shape.uses_tabs {
                (extra / self.shape.tab_width, extra % self.shape.tab_width)
            } else {
                (0, extra)
            };
            self.write(&format!(
                "{}{}{line}",
                "\t".repeat(tabs),
                " ".repeat(spaces)
            ));
        }
    }

    fn newline(&mut self, is_blank: bool) {
        if self.text.is_empty() {
            return;
        }
        if std::mem::take(&mut self.keeps_space) && !is_blank && self.indent == 0 {
            self.write(" ");
            self.is_joined = true;
            return;
        }
        self.text.push('\n');
        if is_blank {
            self.text.push('\n');
        }
        self.has_started = false;
        self.line += 1;
        self.column = 0;
        self.discount = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(width: usize, build: impl FnOnce(&mut Layout<'static>)) -> String {
        let mut layout = Layout::new(Options {
            style: Style::Pint,
            tab_width: 4,
            uses_tabs: false,
        });
        build(&mut layout);
        layout
            .print(
                Shape {
                    width,
                    tab_width: 2,
                    uses_tabs: false,
                },
                0,
            )
            .0
    }

    fn tag(layout: &mut Layout<'static>) {
        layout.group(|layout| {
            layout.text("<p>");
            layout.indent(|layout| {
                layout.soft_line();
                layout.text("one");
                layout.fill();
                layout.text("two");
            });
            layout.soft_line();
            layout.text("</p>");
        });
    }

    #[test]
    fn a_group_breaks_only_when_it_does_not_fit() {
        assert_eq!(print(14, tag), "<p>one two</p>");
        assert_eq!(print(13, tag), "<p>\n  one two\n</p>");
        assert_eq!(print(8, tag), "<p>\n  one\n  two\n</p>");
    }

    #[test]
    fn a_hard_line_breaks_every_group_around_it() {
        let printed = print(80, |layout| {
            layout.group(|layout| {
                layout.text("a");
                layout.line();
                layout.group(|layout| {
                    layout.text("b");
                    layout.blank_line();
                    layout.text("c");
                });
            });
        });
        assert_eq!(printed, "a\nb\n\nc");
    }

    #[test]
    fn what_starts_in_a_line_is_indented_from_that_line() {
        let printed = print(80, |layout| {
            layout.indent(|layout| {
                layout.text("<b>");
                layout.anchored(|layout| {
                    layout.text("<i");
                    layout.indent(|layout| {
                        layout.hard_line();
                        layout.text("a");
                    });
                });
            });
        });
        assert_eq!(printed, "  <b><i\n    a");
    }

    #[test]
    fn wide_characters_take_two_columns() {
        assert_eq!(width("a日本。ー"), 9);
        assert_eq!(width("é—→"), 3);
        assert_eq!(width("e\u{301}🎉"), 3);
    }

    #[test]
    fn what_follows_a_group_must_fit_too() {
        let printed = print(8, |layout| {
            layout.group(|layout| {
                layout.text("aaa");
                layout.line();
                layout.text("bbb");
            });
            layout.text("cc");
        });
        assert_eq!(printed, "aaa\nbbbcc");
    }
}
