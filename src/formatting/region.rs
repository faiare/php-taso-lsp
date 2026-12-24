//! 選んだ範囲に収まる行と、整形したテンプレートの同じ所。
//!
//! 整形で変わるのは空白と記号だけなので、行の前にある文字と数字の数で、行の境目を対応させる。

use std::collections::HashMap;
use std::ops::Range;

use crate::parse::TextRange;

/// 空でない行。
struct Line {
    /// 行の始まりと、最初の空白でない文字の位置。
    start: usize,
    content: usize,
    /// 最後の空白でない文字の後と、改行の前。
    end: usize,
    newline: usize,
    /// この行の前までと、この行までの、文字と数字の数。
    before: usize,
    after: usize,
}

fn lines(text: &str) -> Vec<Line> {
    let (mut lines, mut start, mut count) = (Vec::new(), 0, 0);
    for written in text.split_inclusive('\n') {
        let line = written.trim_end_matches(['\n', '\r']);
        let content = line.trim();
        if !content.is_empty() {
            let before = count;
            count += content
                .chars()
                .filter(|next| next.is_alphanumeric())
                .count();
            let indent = line.len() - line.trim_start().len();
            lines.push(Line {
                start,
                content: start + indent,
                end: start + indent + content.len(),
                newline: start + line.len(),
                before,
                after: count,
            });
        }
        start += written.len();
    }
    lines
}

/// `range` に丸ごと収まる `source` の行と、それに当たる `output` の行。なければ `None`。
pub fn matching(
    source: &str,
    output: &str,
    range: TextRange,
) -> Option<(Range<usize>, Range<usize>)> {
    let selected = range.start as usize..range.end as usize;
    let (old, new) = (lines(source), lines(output));
    // 文字も数字もない行（`}` など）は数が同じになるので、始まりは最初の行、終わりは最後の行を使う。
    let mut starts: HashMap<usize, &Line> = HashMap::new();
    let mut ends: HashMap<usize, &Line> = HashMap::new();
    for line in &new {
        starts.entry(line.before).or_insert(line);
        ends.insert(line.after, line);
    }
    let is_first = |at: usize| at == 0 || old[at - 1].before != old[at].before;
    let is_last = |at: usize| {
        old.get(at + 1)
            .is_none_or(|next| next.after != old[at].after)
    };
    let first = |text: &str, line: &Line| text[line.content..].chars().next();
    let last = |text: &str, line: &Line| text[..line.end].chars().next_back();
    let (from, first_old, first_new) = old.iter().enumerate().find_map(|(at, line)| {
        let same = *starts.get(&line.before)?;
        let is_found = selected.start <= line.content
            && is_first(at)
            && first(source, line) == first(output, same);
        is_found.then_some((at, line, same))
    })?;
    let (last_old, last_new) = old
        .iter()
        .enumerate()
        .skip(from)
        .rev()
        .find_map(|(at, line)| {
            let same = *ends.get(&line.after)?;
            let is_found =
                line.end <= selected.end && is_last(at) && last(source, line) == last(output, same);
            is_found.then_some((line, same))
        })?;
    // 行の途中から選んでいれば、字下げは変えない。
    let (before, after) = if selected.start <= first_old.start {
        (first_old.start, first_new.start)
    } else {
        (first_old.content, first_new.content)
    };
    let end = if last_old.newline <= selected.end {
        last_old.newline
    } else {
        last_old.end
    };
    (after <= last_new.end).then_some((before..end, after..last_new.end))
}
