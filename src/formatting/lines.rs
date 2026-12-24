//! 2 つの文章の、違う行。

use std::collections::HashMap;
use std::ops::Range;

use super::Edit;
use crate::parse::TextRange;

/// 行の対応を総当たりで調べる、行の数の積の上限。
const MAX_COMPARED: usize = 1 << 20;

/// ファイルの改行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Newlines {
    /// 足す行に付けるもの。
    usual: &'static str,
}

impl Newlines {
    /// 多く使われている方に合わせる。単独の `\r` で区切るファイルは扱わず、`None`。
    pub fn of(source: &str) -> Option<Self> {
        let count = |newline| source.matches(newline).count();
        let (all, windows) = (count("\n"), count("\r\n"));
        (count("\r") == windows).then_some(Self {
            usual: if windows * 2 > all { "\r\n" } else { "\n" },
        })
    }

    /// `before` を `after` にする編集。`before` は、ソースの `start` から始まる。
    ///
    /// 改行の種類だけが違う行は変えない。`after` の改行は `\n`。
    pub fn edits(self, before: &str, start: usize, after: &str) -> Vec<Edit> {
        let old: Vec<Line> = before.split_inclusive('\n').map(Line::new).collect();
        let new: Vec<Line> = after.split_inclusive('\n').map(Line::new).collect();
        // 各行の始まりと、最後の行の終わり。
        let mut starts = vec![start];
        for line in &old {
            starts.push(starts[starts.len() - 1] + line.length());
        }
        let edit = |(old_lines, new_lines): (Range<usize>, Range<usize>)| {
            let mut text = String::new();
            for (at, line) in new[new_lines].iter().enumerate() {
                text.push_str(line.content);
                if line.newline.is_some() {
                    // 種類の混ざったファイルでは、置き換える行のものを使う。
                    let replaced = old[old_lines.clone()].get(at);
                    let newline = replaced.and_then(|line| line.newline);
                    text.push_str(newline.unwrap_or(self.usual));
                }
            }
            let start = starts[old_lines.start];
            Edit {
                range: TextRange::at(start, starts[old_lines.end] - start),
                text,
            }
        };
        differences(&old, &new).into_iter().map(edit).collect()
    }
}

#[derive(Clone, Copy, Debug)]
struct Line<'a> {
    content: &'a str,
    /// 最後の行にはないことがある。
    newline: Option<&'a str>,
}

impl<'a> Line<'a> {
    fn new(text: &'a str) -> Self {
        let content = text.strip_suffix('\n').unwrap_or(text);
        let content = if content.len() < text.len() {
            content.strip_suffix('\r').unwrap_or(content)
        } else {
            content
        };
        let newline = &text[content.len()..];
        Self {
            content,
            newline: (!newline.is_empty()).then_some(newline),
        }
    }

    fn length(self) -> usize {
        self.content.len() + self.newline.map_or(0, str::len)
    }

    fn key(self) -> (&'a str, bool) {
        (self.content, self.newline.is_some())
    }
}

type Difference = (Range<usize>, Range<usize>);

/// 違う行の、それぞれの範囲。前から順に並ぶ。
fn differences(old: &[Line], new: &[Line]) -> Vec<Difference> {
    let old: Vec<_> = old.iter().map(|line| line.key()).collect();
    let new: Vec<_> = new.iter().map(|line| line.key()).collect();
    let mut found = Vec::new();
    // 残りの範囲。後ろのものほど先に積む。
    let mut rest = vec![(0..old.len(), 0..new.len())];
    while let Some((mut a, mut b)) = rest.pop() {
        while !a.is_empty() && !b.is_empty() && old[a.start] == new[b.start] {
            a.start += 1;
            b.start += 1;
        }
        while !a.is_empty() && !b.is_empty() && old[a.end - 1] == new[b.end - 1] {
            a.end -= 1;
            b.end -= 1;
        }
        if a.is_empty() && b.is_empty() {
            continue;
        }
        let (left, right) = (&old[a.clone()], &new[b.clone()]);
        let same = if left.len().saturating_mul(right.len()) <= MAX_COMPARED {
            longest(left, right)
        } else {
            landmarks(left, right)
        };
        if same.is_empty() {
            found.push((a, b));
            continue;
        }
        // 同じ行の間を、それぞれ調べ直す。
        let mut between = Vec::with_capacity(same.len() + 1);
        let (mut from_a, mut from_b) = (a.start, b.start);
        for (in_a, in_b) in same {
            between.push((from_a..a.start + in_a, from_b..b.start + in_b));
            (from_a, from_b) = (a.start + in_a + 1, b.start + in_b + 1);
        }
        between.push((from_a..a.end, from_b..b.end));
        rest.extend(between.into_iter().rev());
    }
    found
}

/// 同じ行の組の、最も長い並び。
fn longest<T: PartialEq>(old: &[T], new: &[T]) -> Vec<(usize, usize)> {
    // `lengths[a][b]` は、`old[a..]` と `new[b..]` の並びの長さ。
    let width = new.len() + 1;
    let mut lengths = vec![0_u32; (old.len() + 1) * width];
    for a in (0..old.len()).rev() {
        for b in (0..new.len()).rev() {
            lengths[a * width + b] = if old[a] == new[b] {
                lengths[(a + 1) * width + b + 1] + 1
            } else {
                lengths[(a + 1) * width + b].max(lengths[a * width + b + 1])
            };
        }
    }
    let (mut a, mut b) = (0, 0);
    let mut same = Vec::new();
    while a < old.len() && b < new.len() {
        if old[a] == new[b] {
            same.push((a, b));
            (a, b) = (a + 1, b + 1);
        } else if lengths[(a + 1) * width + b] >= lengths[a * width + b + 1] {
            a += 1;
        } else {
            b += 1;
        }
    }
    same
}

/// どちらにも 1 度だけ現れる行の組の、最も長い並び。
fn landmarks(old: &[(&str, bool)], new: &[(&str, bool)]) -> Vec<(usize, usize)> {
    let once = |lines: &[(&str, bool)]| {
        let mut places = HashMap::new();
        for (at, (content, _)) in lines.iter().enumerate() {
            let place = places.entry((*content).to_owned());
            place.and_modify(|place| *place = None).or_insert(Some(at));
        }
        places
    };
    let places = once(new);
    let mut pairs: Vec<(usize, usize)> = once(old)
        .into_iter()
        .filter_map(|(line, a)| Some((a?, (*places.get(&line)?)?)))
        .filter(|(a, b)| old[*a] == new[*b])
        .collect();
    pairs.sort_unstable();
    // `ends[n]` は、長さ `n + 1` の並びのうち、終わりが最も前のもの。
    let mut ends: Vec<usize> = Vec::new();
    let mut previous = vec![None; pairs.len()];
    for (at, (_, b)) in pairs.iter().enumerate() {
        let length = ends.partition_point(|end| pairs[*end].1 < *b);
        previous[at] = length.checked_sub(1).map(|before| ends[before]);
        if length == ends.len() {
            ends.push(at);
        } else {
            ends[length] = at;
        }
    }
    let mut same = Vec::new();
    let mut at = ends.last().copied();
    while let Some(pair) = at {
        same.push(pairs[pair]);
        at = previous[pair];
    }
    same.reverse();
    same
}
