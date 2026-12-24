//! 要素。

use super::{Edges, attribute, block, children, is_inline, is_tall, raw, space};
use crate::formatting::template::display;
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Children, Content, Element, Gap, Node, Tag};

/// `is_top` なら、字下げのない所から始まる。
pub fn element<'a>(layout: &mut Layout<'a>, element: &Element<'a>, is_top: bool) {
    let tag = &element.tag;
    match &element.content {
        Content::Void => opening(layout, tag),
        Content::Raw(inside) => raw::raw(layout, tag, *inside),
        Content::Children {
            children: inside,
            close,
        } if inside.nodes.is_empty() => {
            opening(layout, tag);
            // 行の中の要素では、空白だけの中身にも幅がある。
            if inside.end != Gap::None && !display::trims_inside(tag.name) {
                layout.text(" ");
            }
            closing(layout, close);
        }
        Content::Children {
            children: inside,
            close,
        } => layout.anchored(|layout| {
            layout.group(|layout| filled(layout, tag, inside, close, is_top));
        }),
    }
}

/// 中身のある要素。
fn filled<'a>(
    layout: &mut Layout<'a>,
    tag: &Tag<'a>,
    inside: &Children<'a>,
    close: &'a str,
    is_top: bool,
) {
    opening(layout, tag);
    let trims = display::trims_inside(tag.name);
    let edges = inner_edges(tag.name, is_top);
    if must_break(tag, inside, edges) {
        layout.break_open();
    }
    // `at` は、端の節の前（後ろの端では、節の数）。
    let edge = |layout: &mut Layout<'a>, gap: Gap, node: &Node, at: usize| match gap {
        _ if trims => layout.soft_line(),
        Gap::None | Gap::Eaten => {
            if is_tall(node) && space::is_free(inside, at, edges) {
                layout.soft_line();
            }
        }
        _ => layout.line(),
    };
    let (count, last) = (inside.nodes.len(), &inside.nodes[inside.nodes.len() - 1]);
    let content = |layout: &mut Layout<'a>| {
        edge(
            layout,
            space::gap(inside, 0, edges),
            &inside.nodes[0].node,
            0,
        );
        layout.start();
        children(layout, inside, edges);
    };
    let content = |layout: &mut Layout<'a>| {
        if display::indents_children(tag.name) {
            layout.indent(content);
        } else {
            content(layout);
        }
        if !close.is_empty() {
            if space::must_keep(inside, count, edges) {
                layout.keep_space();
            }
            edge(layout, space::gap(inside, count, edges), &last.node, count);
            closing(layout, close);
        }
    };
    // 1 つだけの属性は折れないので、後ろの文を途中で折っても、長い行は収まらない。
    if tag.attributes.len() == 1 {
        layout.after_long(content);
    } else {
        content(layout);
    }
}

/// 要素の中身の両端。
pub fn inner_edges(name: &str, is_top: bool) -> Edges {
    let trims = display::trims_inside(name);
    Edges {
        is_line: false,
        start: trims,
        end: trims,
        is_top: is_top && !display::indents_children(name),
        ends_at_top: is_top,
    }
}

/// 1 行に収まっても折るか。
fn must_break(tag: &Tag, inside: &Children, edges: Edges) -> bool {
    let is_always_tall = |node: &Node| is_tall(node) && !matches!(node, Node::Block(_));
    if display::breaks_children(tag.name)
        || inside.nodes.iter().any(|child| is_always_tall(&child.node))
        || block::breaks_around(inside, edges)
    {
        return true;
    }
    let has_deep_child = inside.nodes.iter().any(|child| match &child.node {
        Node::Element(Element {
            content: Content::Children {
                children: inside, ..
            },
            ..
        }) => !is_inline(inside),
        _ => false,
    });
    // 別の行に書いてあるものが、1 つだけの要素か、要素を含むスロットの中身なら、そのまま残す。
    let is_apart = space::gap(inside, 0, edges) >= Gap::Line
        && space::gap(inside, inside.nodes.len(), edges) >= Gap::Line;
    let is_kept = display::is_slot(tag.name) || inside.nodes.len() == 1;
    has_deep_child || is_apart && is_kept && !is_inline(inside)
}

/// `<name …>` か `<name … />`。
pub fn opening<'a>(layout: &mut Layout<'a>, tag: &Tag<'a>) {
    let is_closed = tag.is_closed || display::is_void(tag.name);
    layout.anchored(|layout| {
        layout.group(|layout| {
            layout.text("<");
            layout.text(tag.name);
            attribute::attributes(layout, tag, is_closed);
            layout.text(if is_closed { "/>" } else { ">" });
        });
    });
}

/// `</name>`。省いてあれば、何も書かない。
pub fn closing<'a>(layout: &mut Layout<'a>, name: &'a str) {
    if name.is_empty() {
        return;
    }
    layout.text("</");
    layout.text(name);
    layout.text(">");
}
