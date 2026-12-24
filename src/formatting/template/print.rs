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

use super::layout::Layout;
use super::tree::{Child, Children, Gap, Node};
use super::{cover, display};

/// ファイルの全体。
pub fn document<'a>(layout: &mut Layout<'a>, root: &Children<'a>) {
    let edges = Edges {
        is_top: true,
        ends_at_top: true,
        ..Edges::LINE
    };
    children(layout, root, edges);
}

/// 並んだ節の、両端の外側。
#[derive(Clone, Copy)]
struct Edges {
    /// 行の始まりと終わりになる。
    is_line: bool,
    /// 前と後ろに空白を足しても、表示が変わらない。
    start: bool,
    end: bool,
    /// 並んだ節に字下げがない。
    is_top: bool,
    /// 後ろの端の外側に字下げがない。
    ends_at_top: bool,
}

impl Edges {
    const LINE: Self = Self {
        is_line: true,
        start: true,
        end: true,
        is_top: false,
        ends_at_top: false,
    };

    /// `count` 個の節のうち、`at` の節の前で改行すると、字下げがないか。
    fn is_unindented(self, at: usize, count: usize) -> bool {
        if at == count {
            self.ends_at_top
        } else {
            self.is_top
        }
    }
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
            let is_line = |at| stands_alone(children, at, edges);
            let mut around = nodes[at - 1..=at].iter();
            // 改行を足すもの。
            let is_apart =
                around.any(|child| is_tall(&child.node) || cover::is_hidden(&child.node));
            let is_free = space::is_free(children, at, edges);
            let gap = space::gap(children, at, edges);
            if gap == Gap::Eaten && !is_free {
                layout.eaten_line();
            } else if !is_apart || is_free {
                let is_line = is_line(at - 1) || is_line(at);
                if space::must_keep(children, at, edges) {
                    layout.keep_space();
                }
                separate(layout, &nodes[at - 1], child, gap, is_line);
            }
        }
        node(layout, &child.node, edges.is_top);
        is_separated = false;
        at += 1;
    }
}

fn node<'a>(layout: &mut Layout<'a>, node: &Node<'a>, is_top: bool) {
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
        Node::Element(element) => element::element(layout, element, is_top),
        Node::Opening(tag) => element::opening(layout, tag),
        Node::Closing(name) => element::closing(layout, name),
    }
}

/// `before` と `after` の間。`is_line` なら、どちらかが 1 つの行を占める。
fn separate<'a>(
    layout: &mut Layout<'a>,
    before: &Child<'a>,
    after: &Child<'a>,
    gap: Gap,
    is_line: bool,
) {
    let is_free = is_block(&before.node) || is_block(&after.node);
    let is_directive = is_tall(&before.node) || is_tall(&after.node);
    match gap {
        Gap::Blank => layout.blank_line(),
        _ if is_directive => layout.hard_line(),
        Gap::Line | Gap::Eaten if is_free => layout.hard_line(),
        // 画面に出ない要素の前後の空白は、その向こうの文字との間に出る。
        Gap::Space if cover::is_hidden(&before.node) || cover::is_hidden(&after.node) => {
            layout.line();
        }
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
fn stands_alone(children: &Children, at: usize, edges: Edges) -> bool {
    let nodes = &children.nodes;
    let is_line = |at: usize, is_edge: bool| {
        space::gap(children, at, edges) >= Gap::Line || is_edge && edges.is_line
    };
    !matches!(nodes[at].node, Node::Word(_))
        && is_line(at, at == 0)
        && is_line(at + 1, at + 1 == nodes.len())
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
