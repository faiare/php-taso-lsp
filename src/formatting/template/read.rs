//! ソースを [`tree`](super::tree) にする。
//!
//! 先に前から順に区切り（[`Piece`]）、ディレクティブと `<?php if (…): ?>` の対応を決めてから、その内側で
//! タグの対応を決める。逆にすると、`@if` の中で開いて別の `@if` で閉じるタグが、ブロックをまたぐ。

mod pairs;
mod pieces;
mod tags;

use super::tree::{Block, Branch, Child, Children, Content, Element, Gap, Head, Node, Tag};
use super::{cover, display};
use pairs::Pairs;
pub use pairs::closes;
use pieces::Piece;
use tags::End;

/// 要素とブロックの入れ子の上限。木は再帰でたどる。対のないタグは数えない。
const MAX_DEPTH: usize = 200;

/// `source` の木。閉じていないものがあって読めなければ `None`。
///
/// `is_blade` でなければ、`{{ … }}` やディレクティブを地の文とみなす。
pub fn read(source: &str, is_blade: bool) -> Option<Children<'_>> {
    let mut pieces = pieces::split(source, is_blade)?;
    let end = pieces.end;
    let pairs = Pairs::of(&pieces.list);
    let mut builder = Builder {
        pieces: pieces
            .list
            .iter_mut()
            .map(|(gap, piece)| (*gap, piece.take()))
            .collect(),
        pairs,
    };
    let length = builder.pieces.len();
    builder.scope(0, length, end, 0)
}

struct Builder<'a> {
    /// 木に移したものは `None`。
    pieces: Vec<(Gap, Option<Piece<'a>>)>,
    pairs: Pairs,
}

/// 終わりを待っている要素。
struct Open<'a> {
    gap: Gap,
    tag: Tag<'a>,
    end: End,
    /// 外側の節の数。この後ろが、この要素の中身。
    outside: usize,
}

impl<'a> Open<'a> {
    /// 要素にして、`nodes` の後ろにある中身を移す。`gap` は、終わりの前の空白。
    fn finish(self, nodes: &mut Vec<Child<'a>>, gap: Gap, close: &'a str) {
        let children = Children::new(nodes.split_off(self.outside), gap);
        let content = Content::Children { children, close };
        let tag = self.tag;
        nodes.push(Child {
            gap: self.gap,
            node: Node::Element(Element { tag, content }),
        });
    }
}

impl<'a> Builder<'a> {
    /// `start` から `end` の手前まで。タグの対応は、この中だけで決める。
    fn scope(&mut self, start: usize, end: usize, last: Gap, depth: usize) -> Option<Children<'a>> {
        let mut nodes: Vec<Child<'a>> = Vec::new();
        let mut open: Vec<Open<'a>> = Vec::new();
        let ends = tags::ends(&self.pieces, &self.pairs, start, end, depth > 0);
        let mut at = start;
        loop {
            let gap = if at < end { self.pieces[at].0 } else { last };
            while let Some(left) =
                open.pop_if(|open| matches!(open.end, End::Omitted(end) if end == at))
            {
                left.finish(&mut nodes, gap, "");
            }
            if at >= end {
                break;
            }
            let depth = depth + open.len();
            if depth > MAX_DEPTH {
                return None;
            }
            let node = match self.pieces[at].1.take()? {
                Piece::Leaf(node) => node,
                Piece::Control(head, _) => match self.pairs.marks(at) {
                    Some(marks) => {
                        let (block, next) = self.block(head, at, &marks, depth + 1)?;
                        nodes.push(Child {
                            gap,
                            node: Node::Block(block),
                        });
                        at = next;
                        continue;
                    }
                    None => alone(head),
                },
                Piece::Raw(tag, raw) => Node::Element(Element {
                    tag,
                    content: Content::Raw(raw),
                }),
                Piece::Open(tag) if tag.is_closed || display::is_void(tag.name) => {
                    Node::Element(Element {
                        tag,
                        content: Content::Void,
                    })
                }
                Piece::Open(tag) => match ends.get(&at) {
                    Some(&end) => {
                        open.push(Open {
                            gap,
                            tag,
                            end,
                            outside: nodes.len(),
                        });
                        at += 1;
                        continue;
                    }
                    None => Node::Opening(tag),
                },
                Piece::Close(name) => {
                    match open.pop_if(|open| matches!(open.end, End::Closed(end) if end == at)) {
                        Some(closed) => {
                            closed.finish(&mut nodes, gap, name);
                            at += 1;
                            continue;
                        }
                        None => Node::Closing(name),
                    }
                }
            };
            nodes.push(Child { gap, node });
            at += 1;
        }
        Some(Children::new(nodes, last))
    }

    /// `at` から始まるブロックと、その次の位置。`marks` は、分ける所と終わりの位置。
    fn block(
        &mut self,
        mut head: Head<'a>,
        at: usize,
        marks: &[usize],
        depth: usize,
    ) -> Option<(Block<'a>, usize)> {
        let is_switch = pairs::is_switch(&head);
        let mut branches = Vec::with_capacity(marks.len());
        let mut start = at + 1;
        for &mark in marks {
            let children = self.scope(start, mark, self.pieces[mark].0, depth)?;
            branches.push(Branch { head, children });
            let Piece::Control(next, _) = self.pieces[mark].1.take()? else {
                return None;
            };
            head = next;
            start = mark + 1;
        }
        Some((
            Block {
                touches: cover::touching(&branches),
                branches,
                end: head,
                is_switch,
            },
            start,
        ))
    }
}

/// 対になるもののない、ディレクティブか `<?php … ?>`。
fn alone(head: Head) -> Node {
    match head {
        Head::Blade(directive) => Node::Directive(directive),
        Head::Php(island) => Node::Php(island),
    }
}
