//! 選んだ範囲に収まる文とメンバーを、整形したソースの同じものと組にする。

use std::ops::Range;

use mago_span::HasSpan;
use mago_syntax::cst::{ClassLikeMember, Node, NodeKind, Program, Statement};

use super::comments::{Content, comments};
use crate::parse::TextRange;

/// ソースと、その構文木から分かること。
pub struct Side<'a> {
    text: &'a str,
    program: &'a Program<'a>,
    comments: Vec<(Range<usize>, Content)>,
}

/// 並んだ文かメンバー。
struct Unit<'ast, 'arena> {
    kind: NodeKind,
    range: Range<usize>,
    node: Node<'ast, 'arena>,
}

/// `range` の中で置き換える、`source` の範囲と、それに当たる `output` の範囲。前から順に並ぶ。
///
/// 範囲に一部だけがかかるか、整形でコメントが崩れる文は、その中の文とメンバーを見る。
pub fn replaced(
    source: &Side,
    output: &Side,
    range: TextRange,
) -> Vec<(Range<usize>, Range<usize>)> {
    let selected = range.start as usize..range.end as usize;
    let mut found = Vec::new();
    // 残りの組と、その中で変えてよい範囲。
    let mut rest = vec![(
        Node::Program(source.program),
        Node::Program(output.program),
        selected,
    )];
    while let Some((before, after, selected)) = rest.pop() {
        let (before, after) = (units(before), units(after));
        // 整形で文の数や種類が変わった所は、どれがどれに当たるか分からない。
        let kinds = |units: &[Unit]| units.iter().map(|unit| unit.kind).collect::<Vec<_>>();
        if kinds(&before) != kinds(&after) {
            continue;
        }
        let is_inside =
            |unit: &Unit| selected.start <= unit.range.start && unit.range.end <= selected.end;
        let is_sound =
            |old: &Range<usize>, new: &Range<usize>| source.contents(old).eq(output.contents(new));
        let mut at = 0;
        while at < before.len() {
            let count = before[at..]
                .iter()
                .take_while(|unit| is_inside(unit))
                .count();
            if let Some(more) = count.checked_sub(1) {
                let whole = |units: &[Unit]| units[at].range.start..units[at + more].range.end;
                let (old, new) = (whole(&before), whole(&after));
                if is_sound(&old, &new) {
                    found.push(widened(source, output, old, new, &selected));
                    at += count;
                    continue;
                }
            }
            let (old, new) = (&before[at], &after[at]);
            // 前後の文と、間のコメントを取り合わない。
            let start = at.checked_sub(1).map_or(0, |last| before[last].range.end);
            let bounds = start.max(selected.start)..old.range.end.min(selected.end);
            if is_inside(old) && is_sound(&old.range, &new.range) {
                let (old, new) = (old.range.clone(), new.range.clone());
                found.push(widened(source, output, old, new, &bounds));
            } else if old.range.start < selected.end && selected.start < old.range.end {
                rest.push((old.node, new.node, bounds));
            }
            at += 1;
        }
    }
    found.sort_unstable_by_key(|(before, _)| before.start);
    found
}

/// `parent` の中で、最も外側の文とメンバー。
///
/// 続けて書いた `use` は、整形で並べ替えたり分けたりするので、1 つとみなす。
fn units<'ast, 'arena>(parent: Node<'ast, 'arena>) -> Vec<Unit<'ast, 'arena>> {
    fn collect<'ast, 'arena>(parent: Node<'ast, 'arena>, units: &mut Vec<Unit<'ast, 'arena>>) {
        parent.visit_children(|child| {
            let is_use = match child {
                // 整形で、増えたり消えたりする。
                Node::Statement(
                    Statement::OpeningTag(_) | Statement::ClosingTag(_) | Statement::Noop(_),
                ) => return,
                Node::Statement(statement) => matches!(statement, Statement::Use(_)),
                Node::ClassLikeMember(member) => matches!(member, ClassLikeMember::TraitUse(_)),
                _ => return collect(child, units),
            };
            let mut kind = child.kind();
            child.visit_children(|inner| kind = inner.kind());
            let span = child.span();
            let range = span.start.offset as usize..span.end.offset as usize;
            match units.last_mut() {
                Some(last) if is_use && last.kind == kind => last.range.end = range.end,
                _ => units.push(Unit {
                    kind,
                    range,
                    node: child,
                }),
            }
        });
    }
    let mut units = Vec::new();
    collect(parent, &mut units);
    units
}

/// `before` と `after` に、範囲に入っている前後のコメントと、行の始まりと終わりの空白を加える。
fn widened(
    source: &Side,
    output: &Side,
    mut before: Range<usize>,
    mut after: Range<usize>,
    selected: &Range<usize>,
) -> (Range<usize>, Range<usize>) {
    while let (Some((old, written)), Some((new, content))) =
        (source.above(before.start), output.above(after.start))
        && selected.start <= old.start
        && written == content
    {
        (before.start, after.start) = (old.start, new.start);
    }
    while let (Some((old, written)), Some((new, content))) =
        (source.below(before.end), output.below(after.end))
        && old.end <= selected.end
        && written == content
    {
        (before.end, after.end) = (old.end, new.end);
    }
    if let (Some(old), Some(new)) = (source.indented(before.start), output.indented(after.start))
        && selected.start <= old
    {
        (before.start, after.start) = (old, new);
    }
    let rest = &source.text[before.end..selected.end.max(before.end)];
    let blank = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    if source.text[before.end + blank..].starts_with(['\r', '\n']) {
        before.end += blank;
    }
    (before, after)
}

impl<'a> Side<'a> {
    pub fn new(text: &'a str, program: &'a Program<'a>) -> Self {
        Self {
            text,
            program,
            comments: comments(text, program),
        }
    }

    /// `range` の中のコメントの中身。
    pub fn contents(&self, range: &Range<usize>) -> impl Iterator<Item = &Content> {
        let first = self
            .comments
            .partition_point(|(comment, _)| comment.start < range.start);
        let last = self
            .comments
            .partition_point(|(comment, _)| comment.end <= range.end);
        self.comments[first..last.max(first)]
            .iter()
            .map(|(_, content)| content)
    }

    /// `at` のすぐ前のコメント。間には空白しかない。
    fn above(&self, at: usize) -> Option<&(Range<usize>, Content)> {
        let after = self
            .comments
            .partition_point(|(comment, _)| comment.end <= at);
        let found = self.comments[..after].last()?;
        self.text[found.0.end..at]
            .trim()
            .is_empty()
            .then_some(found)
    }

    /// `at` のすぐ後のコメント。間には空白しかない。
    fn below(&self, at: usize) -> Option<&(Range<usize>, Content)> {
        let before = self
            .comments
            .partition_point(|(comment, _)| comment.start < at);
        let found = self.comments.get(before)?;
        self.text[at..found.0.start]
            .trim()
            .is_empty()
            .then_some(found)
    }

    /// `at` の前が字下げだけなら、行の始まり。
    fn indented(&self, at: usize) -> Option<usize> {
        let start = self.text[..at].rfind('\n').map_or(0, |newline| newline + 1);
        let is_blank = self.text[start..at].trim().is_empty();
        is_blank.then_some(start)
    }
}
