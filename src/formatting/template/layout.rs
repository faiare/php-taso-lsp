//! 幅に収まるように折って、文字列にする。
//!
//! 並べ方を木でなく 1 本の列（[`Step`]）で持ち、前から 1 度だけたどる。まとまりが 1 行に収まるかは、幅の分だけ
//! 先を見れば分かる。

use std::borrow::Cow;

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
    /// いつも改行する。`true` なら空行も置く。
    Break(bool),
    /// まとまりの始まり。`true` なら、必ず折る。
    Open(bool),
    Close,
    Indent,
    Dedent,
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
#[derive(Debug, Default)]
pub struct Layout<'a> {
    steps: Vec<Step<'a>>,
    /// 閉じていないまとまりの、始まりの位置。
    open: Vec<usize>,
    tab_width: usize,
}

/// 字下げと幅。
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub width: usize,
    pub tab_width: usize,
    pub uses_tabs: bool,
}

impl<'a> Layout<'a> {
    pub fn new(tab_width: usize) -> Self {
        Self {
            tab_width,
            ..Self::default()
        }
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

    /// `capacity` は、できる文字列の長さの見込み。
    pub fn print(&self, shape: Shape, capacity: usize) -> String {
        let mut output = Output {
            text: String::with_capacity(capacity),
            column: 0,
            indent: 0,
            line_indent: 0,
            has_started: false,
            shape,
        };
        // 開いているまとまりを折るか。
        let mut broken: Vec<bool> = Vec::new();
        for (at, step) in self.steps.iter().enumerate() {
            let is_broken = broken.last().copied().unwrap_or(true);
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
                Step::Fill if is_broken && !self.fits(at + 1, output.left().saturating_sub(1)) => {
                    output.newline(false);
                }
                Step::Fill => output.write(" "),
                Step::Break(is_blank) => output.newline(*is_blank),
                Step::Open(must_break) => {
                    let breaks = is_broken && (*must_break || !self.fits(at, output.left()));
                    broken.push(breaks);
                }
                Step::Close => {
                    broken.pop();
                }
                Step::Indent => output.indent += 1,
                Step::Dedent => output.indent -= 1,
            }
        }
        output.text
    }

    /// `from` から、折れる所までが `left` 桁に収まるか。`from` のまとまりは、折らないとする。
    fn fits(&self, from: usize, mut left: usize) -> bool {
        // 折らないまとまりの深さ。0 なら、囲むまとまりは折ると決まっている。
        let mut depth = 0_usize;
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
                Step::Open(false) => {
                    depth += 1;
                    0
                }
                Step::Close => {
                    depth = depth.saturating_sub(1);
                    0
                }
                Step::Line(false) | Step::Indent | Step::Dedent => 0,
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
        text.chars().count()
    }
}

struct Output {
    text: String,
    column: usize,
    indent: usize,
    /// 書いている行の字下げ。
    line_indent: usize,
    /// 書いている行に、字下げか文字を置いたか。
    has_started: bool,
    shape: Shape,
}

impl Output {
    fn left(&self) -> usize {
        let column = if self.is_at_start() {
            self.indent * self.shape.tab_width
        } else {
            self.column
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
        // 字下げは、書くものがあるときに置く。空の行に空白を残さない。
        if self.is_at_start() && !text.starts_with('\n') {
            self.start();
        }
        self.text.push_str(text);
        self.has_started = !text.ends_with('\n');
        match text.rsplit_once('\n') {
            Some((_, last)) => self.column = width(last),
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
        self.text.push('\n');
        if is_blank {
            self.text.push('\n');
        }
        self.has_started = false;
        self.column = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(width: usize, build: impl FnOnce(&mut Layout<'static>)) -> String {
        let mut layout = Layout::default();
        build(&mut layout);
        layout.print(
            Shape {
                width,
                tab_width: 2,
                uses_tabs: false,
            },
            0,
        )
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
