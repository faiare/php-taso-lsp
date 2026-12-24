//! 空白を足しても、表示が変わらない所。

use super::Edges;
use crate::formatting::template::display;
use crate::formatting::template::tree::{Block, Branch, Child, Children, Gap, Node};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Start,
    End,
}

/// `at` の節の前（節の数と同じなら、最後の節の後ろ）に、空白を足せるか。もうあるときも含む。
pub fn is_free(children: &Children, at: usize, edges: Edges) -> bool {
    if gap(children, at) >= Gap::Space {
        return true;
    }
    let before = at.checked_sub(1).map(|at| &children.nodes[at].node);
    let after = children.nodes.get(at).map(|child| &child.node);
    if ignores(before, Side::End, edges) || ignores(after, Side::Start, edges) {
        return true;
    }
    // 何も出さないことのあるものは、反対側にも空白があれば、前後の空白が 1 つにまとまる。
    let is_open = |node: Option<&Node>, side| {
        node.is_some_and(|node| may_vanish(node) && !touches(node, side))
    };
    let is_free_beyond = |at: usize, beyond: Option<&Node>, side| {
        gap(children, at) >= Gap::Space || ignores(beyond, side, edges)
    };
    let beyond = |at: Option<usize>| {
        at.and_then(|at| children.nodes.get(at))
            .map(|child| &child.node)
    };
    is_open(after, Side::Start) && is_free_beyond(at + 1, beyond(Some(at + 1)), Side::Start)
        || is_open(before, Side::End)
            && is_free_beyond(at - 1, beyond(at.checked_sub(2)), Side::End)
}

/// `at` の節の前の空白。節の数と同じなら、最後の節の後ろ。
fn gap(children: &Children, at: usize) -> Gap {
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
        Node::Word(_) | Node::Echo(_) | Node::Directive(_) | Node::Php(_) => true,
        Node::BladeComment(_) | Node::HtmlComment(_) | Node::PhpBlock(_) => false,
        Node::Declaration(_) | Node::Verbatim(_) => false,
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
