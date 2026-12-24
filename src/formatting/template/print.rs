//! 木の節を並べる。節の種類ごとの並べ方は、それぞれのファイルにある。
//!
//! ここでは、隣り合う節の間だけを決める。表示に影響する空白は、足しも除きもしない。

mod attribute;
mod block;
mod comment;
mod element;
mod php;
pub(super) mod raw;
mod space;

use super::display;
use super::layout::Layout;
use super::tree::{Child, Children, Gap, Node};

/// ファイルの全体。
pub fn document<'a>(layout: &mut Layout<'a>, root: &Children<'a>) {
    children(layout, root, Edges::LINE);
}

/// 並んだ節の、両端の外側。
#[derive(Clone, Copy)]
struct Edges {
    /// 行の始まりと終わりになる。
    is_line: bool,
    /// 前と後ろに空白を足しても、表示が変わらない。
    start: bool,
    end: bool,
}

impl Edges {
    const LINE: Self = Self {
        is_line: true,
        start: true,
        end: true,
    };
}

fn children<'a>(layout: &mut Layout<'a>, children: &Children<'a>, edges: Edges) {
    let nodes = &children.nodes;
    let mut at = 0;
    let mut is_separated = true;
    while let Some(child) = nodes.get(at) {
        if matches!(child.node, Node::Block(_)) {
            at = block::run(layout, children, at, edges, is_separated);
            is_separated = true;
            continue;
        }
        if !is_separated {
            let is_line = |at| stands_alone(children, at, edges.is_line);
            let mut around = nodes[at - 1..=at].iter();
            // 改行を足すもの。
            let is_apart =
                around.any(|child| is_tall(&child.node) || space::is_hidden(&child.node));
            if !is_apart || space::is_free(children, at, edges) {
                let is_line = is_line(at - 1) || is_line(at);
                separate(layout, &nodes[at - 1], child, is_line);
            }
        }
        node(layout, &child.node);
        is_separated = false;
        at += 1;
    }
}

fn node<'a>(layout: &mut Layout<'a>, node: &Node<'a>) {
    match node {
        Node::Word(text) => layout.text(*text),
        Node::Declaration(text) | Node::Verbatim(text) => layout.verbatim(*text),
        Node::BladeComment(comment) | Node::HtmlComment(comment) => {
            comment::comment(layout, *comment);
        }
        Node::Echo(echo) => php::echo(layout, *echo),
        Node::Php(island) => php::island(layout, *island),
        Node::PhpBlock(body) => php::block(layout, body),
        Node::Directive(directive) => block::directive(layout, *directive),
        // `children` が、前後の空白と合わせて並べる。
        Node::Block(_) => {}
        Node::Element(element) => element::element(layout, element),
        Node::Opening(tag) => element::opening(layout, tag),
        Node::Closing(name) => element::closing(layout, name),
    }
}

/// `before` と `after` の間。`is_line` なら、どちらかが 1 つの行を占める。
fn separate<'a>(layout: &mut Layout<'a>, before: &Child<'a>, after: &Child<'a>, is_line: bool) {
    let is_free = is_block(&before.node) || is_block(&after.node);
    let is_directive = is_tall(&before.node) || is_tall(&after.node);
    if is_echo_tag(&before.node) && after.gap >= Gap::Space && !is_free && !is_directive {
        layout.keep_space();
    }
    match after.gap {
        Gap::Blank => layout.blank_line(),
        _ if is_directive => layout.hard_line(),
        Gap::Line | Gap::Eaten if is_free => layout.hard_line(),
        Gap::None | Gap::Space if is_free => layout.soft_line(),
        Gap::None => {}
        Gap::Eaten => layout.eaten_line(),
        Gap::Line if is_line || ends_line(&before.node) || takes_arguments(before, after) => {
            layout.hard_line();
        }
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

/// `<?= … ?>` か。すぐ後の改行は、PHP が消す。
fn is_echo_tag(node: &Node) -> bool {
    matches!(node, Node::Echo(echo) if echo.close == "?>")
}

/// いつも 1 つの行から始まり、行の終わりで終わるか。
fn is_tall(node: &Node) -> bool {
    matches!(
        node,
        Node::Block(_) | Node::PhpBlock(_) | Node::Verbatim(_) | Node::BladeComment(_)
    )
}

/// `@csrf` の次の行の `(…)` のように、同じ行に置くと引数になるか。
fn takes_arguments(before: &Child, after: &Child) -> bool {
    matches!(&before.node, Node::Directive(directive) if directive.arguments.is_none())
        && matches!(after.node, Node::Word(text) if text.starts_with('('))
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
