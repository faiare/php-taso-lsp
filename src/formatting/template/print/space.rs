//! 空白を足しても、表示が変わらない所。

use super::Edges;
use crate::formatting::template::cover::{Cover, Side};
use crate::formatting::template::tree::{Block, Children, Gap, Head, Node};

/// `at` の節の前（節の数と同じなら、最後の節の後ろ）に、空白を足せるか。もうあるときも含む。
pub fn is_free(children: &Children, at: usize, edges: Edges) -> bool {
    written(children, at) >= Gap::Space || !is_visible(children, at, edges)
}

/// `at` の節の前に空白があれば、表示されるか。
pub fn is_visible(children: &Children, at: usize, edges: Edges) -> bool {
    !is_free_beside(children, at, Side::Start, edges)
        && !is_free_beside(children, at, Side::End, edges)
}

/// `at` の節の前の空白の、並べるときの種類。
pub fn gap(children: &Children, at: usize, edges: Edges) -> Gap {
    match written(children, at) {
        Gap::Eaten if !is_visible(children, at, edges) => Gap::Line,
        // 字下げのない所では、同じ行に置くしかない。
        Gap::Line
            if edges.is_unindented(at, children.nodes.len()) && must_keep(children, at, edges) =>
        {
            Gap::Space
        }
        gap => gap,
    }
}

/// `at` の節の前に書かれた空白が、`?>` のすぐ後にあって、表示されるか。改行だけにすると、PHP が消してしまう。
pub fn must_keep(children: &Children, at: usize, edges: Edges) -> bool {
    let Some(before) = at.checked_sub(1).map(|at| &children.nodes[at].node) else {
        return false;
    };
    // ブロックの中の終わりの空白も、同じように消えることがあるので、頼らない。
    let is_covered =
        !matches!(before, Node::Block(_)) && is_free_beside(children, at, Side::End, edges);
    ends_in_php(before)
        && written(children, at) >= Gap::Space
        && !is_covered
        && !is_free_beside(children, at, Side::Start, edges)
}

/// `?>` で終わるか。すぐ後の改行は、PHP が消す。
fn ends_in_php(node: &Node) -> bool {
    match node {
        Node::Echo(echo) => echo.close == "?>",
        Node::Php(_) => true,
        Node::Block(block) => matches!(block.end, Head::Php(_)),
        _ => false,
    }
}

/// `at` の前の空白が、後ろ（[`Side::Start`]）か前（[`Side::End`]）のものとまとまって、表示されないか。
fn is_free_beside(children: &Children, at: usize, side: Side, edges: Edges) -> bool {
    match (children.covers[at][side as usize], side) {
        (Cover::Free, _) => true,
        (Cover::Visible, _) => false,
        // 後ろの端の外側は、始まりの側。
        (Cover::Edge, Side::Start) => edges.end,
        (Cover::Edge, Side::End) => edges.start,
    }
}

/// `at` の節の前の空白。節の数と同じなら、最後の節の後ろ。
fn written(children: &Children, at: usize) -> Gap {
    children.nodes.get(at).map_or(children.end, |next| next.gap)
}

/// 繰り返しの前の回と次の回の間に、空白を足せるか。もうあるときも含む。
pub fn is_free_between_turns(block: &Block) -> bool {
    !block.touches[Side::Start as usize] || !block.touches[Side::End as usize]
}
