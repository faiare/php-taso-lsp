//! 節の前後の空白が、表示に影響するか。
//!
//! 何も出さないものがいくつ続いても、入れ子がいくら深くても遅くならないように、木を作るときに 1 度だけ決める。

use super::display;
use super::tree::{Branch, Child, Children, Gap, Node};

/// 節の、始まりの側か終わりの側。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Start,
    End,
}

/// ある所の空白が、その片側のものとまとまるか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    /// まとまって、表示されない。
    Free,
    Visible,
    /// 並びの端まで何も出さないことがあり、その外側による。
    Edge,
}

impl<'a> Child<'a> {
    pub fn new(gap: Gap, node: Node<'a>) -> Self {
        Self {
            gap,
            node,
            covers: [Cover::Edge; 2],
        }
    }
}

impl<'a> Children<'a> {
    pub fn new(mut nodes: Vec<Child<'a>>, end: Gap) -> Self {
        // 何も出さないことのあるものは、その向こうにも空白があれば、前後の空白が 1 つにまとまる。
        let cover =
            |node: &Node, side, gap: Gap, beyond| match (may_vanish(node), touches(node, side)) {
                (_, true) => Cover::Visible,
                (false, false) => Cover::Free,
                (true, false) if gap >= Gap::Space => Cover::Free,
                (true, false) => beyond,
            };
        let mut before = Cover::Edge;
        for child in &mut nodes {
            child.covers[Side::End as usize] = before;
            before = cover(&child.node, Side::End, child.gap, before);
        }
        let (mut after, mut gap) = (Cover::Edge, end);
        for child in nodes.iter_mut().rev() {
            after = cover(&child.node, Side::Start, gap, after);
            child.covers[Side::Start as usize] = after;
            gap = child.gap;
        }
        Self {
            nodes,
            end,
            end_covers: [Cover::Edge, before],
        }
    }

    /// `at` の節の前（節の数と同じなら、最後の節の後ろ）の空白が、`side` の側のものとまとまるか。
    pub fn cover(&self, at: usize, side: Side) -> Cover {
        let covers = self
            .nodes
            .get(at)
            .map_or(self.end_covers, |child| child.covers);
        covers[side as usize]
    }
}

/// 分けた中身のどれかの端が、空白なしで始まるか。[`Side`] の順。
pub fn touching(branches: &[Branch]) -> [bool; 2] {
    [Side::Start, Side::End].map(|side| {
        let mut branches = branches.iter();
        branches.any(|branch| starts(&branch.children, side))
    })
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
        Node::Block(block) => block.touches[side as usize],
    }
}

/// 分けた中身の `side` の端が、空白なしで始まるか。
fn starts(children: &Children, side: Side) -> bool {
    let Children { nodes, end, .. } = children;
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
