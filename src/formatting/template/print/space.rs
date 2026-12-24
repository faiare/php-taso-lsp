//! 空白を足しても、表示が変わらない所。

use super::Edges;
use crate::formatting::template::display;
use crate::formatting::template::tree::{Block, Branch, Child, Children, Gap, Head, Node};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Start,
    End,
}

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

/// 続けて見る節の数。何も出さないものが何万も続いても、遅くならないようにする。
const MAX_RUN: usize = 100;

/// `at` の前の空白が、後ろ（[`Side::Start`]）か前（[`Side::End`]）のものとまとまって、表示されないか。
///
/// 何も出さないことのあるものは、その向こうにも空白があれば、前後の空白が 1 つにまとまる。
fn is_free_beside(children: &Children, at: usize, side: Side, edges: Edges) -> bool {
    let mut at = at;
    for _ in 0..MAX_RUN {
        let index = match side {
            Side::Start => Some(at),
            Side::End => at.checked_sub(1),
        };
        let node = index.and_then(|index| children.nodes.get(index));
        let node = node.map(|child| &child.node);
        if ignores(node, side, edges) {
            return true;
        }
        if node.is_none_or(|node| !may_vanish(node) || touches(node, side)) {
            return false;
        }
        at = match side {
            Side::Start => at + 1,
            Side::End => at - 1,
        };
        if written(children, at) >= Gap::Space {
            return true;
        }
    }
    false
}

/// `at` の節の前の空白。節の数と同じなら、最後の節の後ろ。
fn written(children: &Children, at: usize) -> Gap {
    children.nodes.get(at).map_or(children.end, |next| next.gap)
}

/// `node` の `side` の側の空白が、いつも表示に影響しないか。`None` は、並びの外。
fn ignores(node: Option<&Node>, side: Side, edges: Edges) -> bool {
    match (node, side) {
        (Some(node), _) => !may_vanish(node) && !touches(node, side),
        // 後ろの端の外側は、始まりの側。
        (None, Side::Start) => edges.end,
        (None, Side::End) => edges.start,
    }
}

/// 何も出さないことのあるものか。
fn may_vanish(node: &Node) -> bool {
    is_hidden(node)
        || matches!(
            node,
            Node::Block(_) | Node::BladeComment(_) | Node::HtmlComment(_) | Node::PhpBlock(_)
        )
        || matches!(node, Node::Php(island) if island.is_silent)
}

/// `<script>` のように、画面に出ない要素か。
pub fn is_hidden(node: &Node) -> bool {
    match node {
        Node::Element(element) => display::is_hidden(element.tag.name),
        Node::Opening(tag) => display::is_hidden(tag.name),
        Node::Closing(name) => display::is_hidden(name),
        _ => false,
    }
}

/// `side` の端に、隣の空白が表示に影響するものがあるか。
pub fn touches(node: &Node, side: Side) -> bool {
    // 改行の前後の空白は、表示されない。
    let is_inline = |name: &str| {
        !display::is_block(name) && !display::is_hidden(name) && !name.eq_ignore_ascii_case("br")
    };
    match node {
        Node::Word(_) | Node::Echo(_) | Node::Directive(_) => true,
        Node::Php(island) => !island.is_silent,
        Node::BladeComment(_) | Node::HtmlComment(_) | Node::PhpBlock(_) => false,
        Node::Declaration(_) => false,
        Node::Verbatim(text) => {
            let inside = text.get("@verbatim".len()..text.len() - "@endverbatim".len());
            let is_space = |next: char| next.is_ascii_whitespace();
            inside.is_some_and(|inside| match side {
                Side::Start => !inside.starts_with(is_space),
                Side::End => !inside.ends_with(is_space),
            })
        }
        Node::Element(element) => is_inline(element.tag.name),
        Node::Opening(tag) => is_inline(tag.name),
        Node::Closing(name) => is_inline(name),
        Node::Block(block) => block.branches.iter().any(|branch| starts(branch, side)),
    }
}

/// 分けた中身の `side` の端が、空白なしで始まるか。
fn starts(branch: &Branch, side: Side) -> bool {
    let Children { nodes, end } = &branch.children;
    let touches_next = |gap: Gap, node: &Node| {
        if gap >= Gap::Space {
            return Some(false);
        }
        let is_seen = touches(node, side);
        (is_seen || !may_vanish(node)).then_some(is_seen)
    };
    let found = match side {
        Side::Start => nodes
            .iter()
            .find_map(|child| touches_next(child.gap, &child.node)),
        Side::End => {
            let gaps = nodes.iter().skip(1).map(|child| child.gap).chain([*end]);
            let gaps: Vec<_> = gaps.collect();
            let mut pairs = nodes.iter().zip(gaps).rev();
            pairs.find_map(|(Child { node, .. }, gap)| touches_next(gap, node))
        }
    };
    found.unwrap_or(false)
}

/// 繰り返しの前の回と次の回の間に、空白を足せるか。もうあるときも含む。
pub fn is_free_between_turns(block: &Block) -> bool {
    let all = |side| block.branches.iter().all(|branch| !starts(branch, side));
    all(Side::Start) || all(Side::End)
}
