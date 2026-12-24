//! 空白のない所に、改行を置いてよいか。
//!
//! 画面に出る空白が増えないのは、隣にもう空白があるか、ブロック要素の端のとき。`@if` の中の端は、通る枝に
//! よって隣り合うものが変わるので、すべての枝で確かめる。

use crate::formatting::template::display;
use crate::formatting::template::tree::{Block, Children, Gap, Head, Node};

/// 並んだ節の外側に、空白を足してよいか。
#[derive(Clone, Copy, Debug)]
pub struct Sides {
    pub before: bool,
    pub after: bool,
    /// 後ろがブロック要素の端で、終わりの空白は画面に出ない。
    pub ends_line: bool,
}

impl Sides {
    /// ブロック要素の中。
    pub const FREE: Self = Self {
        before: true,
        after: true,
        ends_line: true,
    };
    /// 前後に改行のある所。後ろに何が続くかは分からない。
    pub const LINES: Self = Self {
        before: true,
        after: true,
        ends_line: false,
    };
}

/// 中身の端にあるもの。
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// 空白か、ブロック要素。
    Free,
    /// 画面に出るもの。
    Shown,
    /// 画面に出るものがない。
    Nothing,
}

#[derive(Clone, Copy)]
enum From {
    Start,
    End,
}

pub fn is_space(gap: Gap) -> bool {
    gap > Gap::Eaten
}

/// `nodes` のそれぞれの前から後ろを見て、空白を足してよいか。最後は、終わりから見たもの。
pub fn after(children: &Children, sides: Sides) -> Vec<bool> {
    let mut is_free = is_space(children.end) || sides.after;
    let mut free = vec![is_free];
    for child in children.nodes.iter().rev() {
        is_free = is_space(child.gap) || passes(&child.node, From::Start, is_free);
        free.push(is_free);
    }
    free.reverse();
    free
}

/// `node` の後ろから前を見て、空白を足してよいか。`is_free` は、`node` の前から見たもの。
pub fn before(node: &Node, is_free: bool) -> bool {
    passes(node, From::End, is_free)
}

/// 前の空白が、いつも行の終わりになるか。
pub fn is_line_end(node: &Node) -> bool {
    kind(node, From::Start) == End::Free
}

/// `from` の側から `node` を見て、空白を足してよいか。`beyond` は、その向こうのもの。
fn passes(node: &Node, from: From, beyond: bool) -> bool {
    match kind(node, from) {
        End::Free => true,
        End::Shown => false,
        End::Nothing => beyond,
    }
}

fn kind(node: &Node, from: From) -> End {
    let by_name = |name: &str| {
        if display::is_hidden(name) {
            End::Nothing
        } else if display::is_block(name) || name.eq_ignore_ascii_case("br") {
            End::Free
        } else {
            End::Shown
        }
    };
    match node {
        Node::Word(_) | Node::Echo(_) | Node::Directive(_) => End::Shown,
        Node::BladeComment(_) | Node::HtmlComment(_) | Node::Php(_) | Node::PhpBlock(_) => {
            End::Nothing
        }
        Node::Declaration(_) => End::Free,
        // 中を読まないので、端に何があるか分からない。
        Node::Verbatim(_) => End::Shown,
        Node::Element(element) => by_name(element.tag.name),
        Node::Opening(tag) => by_name(tag.name),
        Node::Closing(name) => by_name(name),
        // どの枝も通らないことがあるので、向こうも見る。
        Node::Block(block) => {
            let mut branches = block.branches.iter();
            if branches.any(|branch| end(&branch.children, from) == End::Shown) {
                End::Shown
            } else {
                End::Nothing
            }
        }
    }
}

/// 中身の `from` の側の端。
fn end(children: &Children, from: From) -> End {
    let nodes = &children.nodes;
    let gap_after = |at: usize| nodes.get(at + 1).map_or(children.end, |next| next.gap);
    let mut order: Box<dyn Iterator<Item = usize>> = match from {
        From::Start => Box::new(0..nodes.len()),
        From::End => Box::new((0..nodes.len()).rev()),
    };
    let found = order.find_map(|at| {
        let gap = match from {
            From::Start => nodes[at].gap,
            From::End => gap_after(at),
        };
        let kind = if is_space(gap) {
            End::Free
        } else {
            kind(&nodes[at].node, from)
        };
        (kind != End::Nothing).then_some(kind)
    });
    let beyond = match from {
        From::Start => children.end,
        From::End => nodes.first().map_or(children.end, |first| first.gap),
    };
    let rest = if is_space(beyond) {
        End::Free
    } else {
        End::Nothing
    };
    found.unwrap_or(rest)
}

/// ブロックの枝ごとの、中身の両端に空白を足してよいか。`sides` は、ブロックの外側。
pub fn branches(block: &Block, sides: Sides) -> Vec<Sides> {
    let is_loop = is_loop(block);
    let branch = |children: &Children| {
        let (start, finish) = (end(children, From::Start), end(children, From::End));
        if start == End::Nothing {
            let is_free = sides.before || sides.after;
            return Sides {
                before: is_free,
                after: is_free,
                ends_line: false,
            };
        }
        // 繰り返しでは、終わりの次に始まりが来る。
        let is_joined = is_loop && start == End::Shown && finish == End::Shown;
        Sides {
            before: start == End::Free || sides.before && !is_joined,
            after: finish == End::Free || sides.after && !is_joined,
            ends_line: false,
        }
    };
    let branches = block.branches.iter();
    branches.map(|part| branch(&part.children)).collect()
}

fn is_loop(block: &Block) -> bool {
    let name = match block.branches.first().map(|branch| branch.head) {
        Some(Head::Blade(directive)) => directive.name,
        Some(Head::Php(island)) => island.body.trim_start(),
        None => return false,
    };
    let name = name.split(|next: char| !next.is_ascii_alphabetic()).next();
    ["for", "foreach", "forelse", "while"]
        .iter()
        .any(|known| name.is_some_and(|name| name.eq_ignore_ascii_case(known)))
}
