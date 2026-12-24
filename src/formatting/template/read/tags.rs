//! 開始タグと閉じタグの対応。

use std::collections::HashMap;

use super::pairs::Pairs;
use super::pieces::Piece;
use crate::formatting::template::display;
use crate::formatting::template::tree::Gap;

/// 要素の終わり。
#[derive(Clone, Copy)]
pub enum End {
    /// 閉じタグの位置。
    Closed(usize),
    /// 閉じタグを省いてあり、この位置のものの前で終わる。
    Omitted(usize),
}

/// 閉じタグを待っているもの。
struct Open<'p> {
    at: usize,
    name: &'p str,
    /// 閉じタグがなければ、ここで終わる。
    cut: Option<usize>,
    /// 囲むもの。終わったものは飛ばす。
    parent: Option<usize>,
    /// 前のもの（`<li>` の前の `<li>` など）を終わらせた。
    follows: bool,
}

/// `start` から `end` の手前までの、要素になる開始タグの位置と、その終わり。対のないタグは入らない。
///
/// さらに内側のブロックの中は見ない。`is_block` なら、全体がブロックの枝。
pub fn ends(
    pieces: &[(Gap, Option<Piece>)],
    pairs: &Pairs,
    start: usize,
    end: usize,
    is_block: bool,
) -> HashMap<usize, End> {
    let mut ends = HashMap::new();
    let mut open: Vec<Open> = Vec::new();
    // 閉じる名前から、開いているものの位置を引く。もう開いていないものは、引いたときに捨てる。
    let mut waiting: HashMap<String, Vec<usize>> = HashMap::new();
    let mut at = start;
    while at < end {
        match &pieces[at].1 {
            Some(Piece::Control(..)) => {
                if let Some(last) = pairs.last_mark(at) {
                    at = last;
                }
            }
            Some(Piece::Raw(tag, _)) => {
                enter(&mut open, tag.name, at);
            }
            Some(Piece::Open(tag)) => {
                let (parent, follows) = enter(&mut open, tag.name, at);
                if !tag.is_closed && !display::is_void(tag.name) {
                    for name in display::closing_names(tag.name) {
                        waiting.entry(name).or_default().push(at);
                    }
                    open.push(Open {
                        at,
                        name: tag.name,
                        cut: None,
                        parent,
                        follows,
                    });
                }
            }
            Some(Piece::Close(name)) => {
                let mut starts = waiting.get_mut(&name.to_ascii_lowercase());
                let position = std::iter::from_fn(|| starts.as_mut()?.pop())
                    .find_map(|start| open.binary_search_by_key(&start, |open| open.at).ok());
                if let Some(position) = position {
                    for left in open.drain(position + 1..) {
                        if display::omits_close(left.name) {
                            ends.insert(left.at, End::Omitted(left.cut.unwrap_or(at)));
                        }
                    }
                    if let Some(closed) = open.pop() {
                        ends.insert(closed.at, End::Closed(at));
                        // いま閉じたものの中にあるタグは、外側のものを終わらせない。
                        for outside in open.iter_mut().rev() {
                            if outside.cut.is_none_or(|cut| cut <= closed.at) {
                                break;
                            }
                            outside.cut = None;
                        }
                    }
                }
            }
            Some(Piece::Leaf(_)) | None => {}
        }
        at += 1;
    }
    for left in open {
        // 終わりのないものは、開始タグだけを書いたのかもしれない。`@foreach (…) <li>a @endforeach` のように、
        // 枝の中に中身があるか、前のものに続くものだけを、要素とみなす。
        let has_content = is_block && left.at + 1 < end && display::omits_close(left.name);
        if let Some(cut) = left.cut.or((has_content || left.follows).then_some(end)) {
            ends.insert(left.at, End::Omitted(cut));
        }
    }
    ends
}

/// `<name>` を囲むものと、`<name>` が前のものを終わらせるか。終わるものに印を付ける。
fn enter(open: &mut [Open], name: &str, at: usize) -> (Option<usize>, bool) {
    let mut follows = false;
    let mut parent = open.len().checked_sub(1);
    while let Some(position) = parent {
        let before = &mut open[position];
        if before.cut.is_none() {
            if !display::is_ended_by(before.name, name) {
                break;
            }
            before.cut = Some(at);
            follows = true;
        }
        parent = before.parent;
    }
    (parent, follows)
}
