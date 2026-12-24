//! 要素。

use super::edge::Sides;
use super::{attribute, between, is_inline, is_tall, raw};
use crate::formatting::template::display;
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Children, Content, Element, Gap, Node, Tag};

pub fn element<'a>(layout: &mut Layout<'a>, element: &Element<'a>, outside: Sides) {
    let tag = &element.tag;
    match &element.content {
        Content::Void => opening(layout, tag),
        Content::Raw(text) => raw::raw(layout, tag, text),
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
            layout.group(|layout| filled(layout, tag, inside, close, outside));
        }),
    }
}

/// 中身のある要素。
fn filled<'a>(
    layout: &mut Layout<'a>,
    tag: &Tag<'a>,
    inside: &Children<'a>,
    close: &'a str,
    outside: Sides,
) {
    opening(layout, tag);
    if must_break(tag, inside) {
        layout.break_open();
    }
    let trims = display::trims_inside(tag.name);
    // 行の中の要素では、外の後ろにある空白を、中に移さない。
    let sides = if trims {
        Sides::FREE
    } else {
        Sides {
            after: outside.ends_line,
            ..outside
        }
    };
    let edge = |layout: &mut Layout<'a>, gap: Gap, is_line: bool| match gap {
        _ if trims => layout.soft_line(),
        Gap::None | Gap::Eaten if is_line => layout.soft_line(),
        Gap::None | Gap::Eaten => {}
        _ => layout.line(),
    };
    // いつも行を占めるものが端にあれば、画面に出ない所に改行を足す。
    let last = inside.nodes.last();
    let starts_line = sides.before && is_tall(&inside.nodes[0].node);
    let ends_line = sides.after && last.is_some_and(|last| is_tall(&last.node));
    let content = |layout: &mut Layout<'a>| {
        edge(layout, inside.nodes[0].gap, starts_line);
        layout.start();
        between(layout, inside, false, sides);
    };
    let content = |layout: &mut Layout<'a>| {
        if display::indents_children(tag.name) {
            layout.indent(content);
        } else {
            content(layout);
        }
        if !close.is_empty() {
            edge(layout, inside.end, ends_line);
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

/// 1 行に収まっても折るか。
fn must_break(tag: &Tag, inside: &Children) -> bool {
    if display::breaks_children(tag.name) || inside.nodes.iter().any(|child| is_tall(&child.node)) {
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
    let is_apart = inside.nodes[0].gap >= Gap::Line && inside.end >= Gap::Line;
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
            attribute::attributes(layout, &tag.attributes, is_closed);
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
