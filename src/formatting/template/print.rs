//! 木の節を並べる。節の種類ごとの並べ方は、それぞれのファイルにある。
//!
//! ここでは、隣り合う節の間だけを決める。表示に影響する空白は、足しも除きもしない。

mod attribute;
mod block;
mod comment;
mod element;
mod php;
pub(super) mod raw;

use super::display;
use super::layout::Layout;
use super::tree::{Child, Children, Gap, Node};

/// ファイルの全体。
pub fn document<'a>(layout: &mut Layout<'a>, root: &Children<'a>) {
    children(layout, root, true);
}

/// 並んだ節。`is_edge_line` なら、両端は行の始まりと終わりになる。
fn children<'a>(layout: &mut Layout<'a>, children: &Children<'a>, is_edge_line: bool) {
    let nodes = &children.nodes;
    for (at, child) in nodes.iter().enumerate() {
        if let Some(before) = at.checked_sub(1) {
            let is_line = |at| stands_alone(children, at, is_edge_line);
            separate(
                layout,
                &nodes[before],
                child,
                is_line(before) || is_line(at),
            );
        }
        node(layout, &child.node);
    }
}

fn node<'a>(layout: &mut Layout<'a>, node: &Node<'a>) {
    match node {
        Node::Word(text) => layout.text(*text),
        Node::Declaration(text) | Node::Verbatim(text) => layout.verbatim(*text),
        Node::BladeComment(text) | Node::HtmlComment(text) => comment::comment(layout, text),
        Node::Echo(echo) => php::echo(layout, *echo),
        Node::Php(island) => php::island(layout, *island),
        Node::PhpBlock(body) => php::block(layout, body),
        Node::Directive(directive) => block::directive(layout, *directive),
        Node::Block(block) => block::block(layout, block),
        Node::Element(element) => element::element(layout, element),
        Node::Opening(tag) => element::opening(layout, tag),
        Node::Closing(name) => element::closing(layout, name),
    }
}

/// `before` と `after` の間。`is_line` なら、どちらかが 1 つの行を占める。
fn separate<'a>(layout: &mut Layout<'a>, before: &Child<'a>, after: &Child<'a>, is_line: bool) {
    let is_free = is_block(&before.node) || is_block(&after.node);
    let is_directive = is_tall(&before.node) || is_tall(&after.node);
    match after.gap {
        Gap::Blank => layout.blank_line(),
        _ if is_directive => layout.hard_line(),
        Gap::Line | Gap::Eaten if is_free => layout.hard_line(),
        Gap::None | Gap::Space if is_free => layout.soft_line(),
        Gap::None | Gap::Eaten => {}
        Gap::Line if is_line || ends_line(&before.node) => layout.hard_line(),
        Gap::Space | Gap::Line => layout.fill(),
    }
}

/// `at` の節が、書かれた行に 1 つだけあるか。地の文は、行をまたいで詰め直すので除く。
fn stands_alone(children: &Children, at: usize, is_edge_line: bool) -> bool {
    let nodes = &children.nodes;
    let is_line = |gap: Gap, is_edge: bool| gap >= Gap::Line || is_edge && is_edge_line;
    let after = nodes.get(at + 1).map_or(children.end, |next| next.gap);
    !matches!(nodes[at].node, Node::Word(_))
        && is_line(nodes[at].gap, at == 0)
        && is_line(after, at + 1 == nodes.len())
}

/// 前後に空白を足したり、除いたりできるか。
fn is_block(node: &Node) -> bool {
    match node {
        Node::Element(element) => display::is_block(element.tag.name),
        Node::Opening(tag) => display::is_block(tag.name),
        Node::Closing(name) => display::is_block(name),
        Node::Declaration(_) | Node::BladeComment(_) | Node::PhpBlock(_) => true,
        Node::Block(_) | Node::Verbatim(_) => true,
        Node::Word(_)
        | Node::Echo(_)
        | Node::HtmlComment(_)
        | Node::Php(_)
        | Node::Directive(_) => false,
    }
}

/// いつも 1 つの行から始まり、行の終わりで終わるか。
fn is_tall(node: &Node) -> bool {
    matches!(
        node,
        Node::Block(_) | Node::PhpBlock(_) | Node::Verbatim(_) | Node::BladeComment(_)
    )
}

/// 後ろの改行を残すか。
fn ends_line(node: &Node) -> bool {
    matches!(node, Node::Element(element) if element.tag.name.eq_ignore_ascii_case("br"))
}

/// 地の文のように、行の中に並ぶものだけか。
fn is_inline(children: &Children) -> bool {
    children.nodes.iter().all(|child| is_phrase(&child.node))
}

/// 中身を持たず、地の文と同じに扱うもの。
fn is_phrase(node: &Node) -> bool {
    matches!(node, Node::Word(_) | Node::Echo(_) | Node::Directive(_))
}
