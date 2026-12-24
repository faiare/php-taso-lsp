//! ディレクティブと、中身を持つブロック。

use super::{Edges, children, element, is_phrase, php, space};
use crate::formatting::template::cover::{self, Side};
use crate::formatting::template::display;
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Block, Children, Content, Directive, Gap, Head, Node};

/// PHP の文と同じに、名前と `(` の間に空白を置くもの。
const SPACED: [&str; 9] = [
    "case", "elseif", "for", "foreach", "forelse", "if", "switch", "unless", "while",
];

pub fn directive<'a>(layout: &mut Layout<'a>, directive: Directive<'a>) {
    layout.text("@");
    layout.text(directive.name);
    if let Some(arguments) = directive.arguments {
        let is_spaced = SPACED
            .iter()
            .any(|name| name.eq_ignore_ascii_case(directive.name));
        layout.text(if is_spaced { " (" } else { "(" });
        php::arguments(layout, arguments);
        layout.text(")");
    }
}

fn head<'a>(layout: &mut Layout<'a>, head: Head<'a>) {
    match head {
        Head::Blade(written) => directive(layout, written),
        Head::Php(island) => php::island(layout, island),
    }
}

/// 隣り合うブロック。`start` から、間に改行のないものを続けて並べ、次の節の位置を返す。
///
/// 前後の区切りも置く。`is_separated` なら、前の区切りはもうある。
pub fn run<'a>(
    layout: &mut Layout<'a>,
    inside: &Children<'a>,
    start: usize,
    edges: Edges,
    is_separated: bool,
) -> usize {
    let nodes = &inside.nodes;
    let end = end_of_run(inside, start, edges);
    let is_text = is_in_text(inside, start, end, edges);
    let separate = |layout: &mut Layout<'a>, at: usize| {
        if space::must_keep(inside, at, edges) {
            layout.keep_space();
        }
        match space::gap(inside, at, edges) {
            Gap::Blank => layout.blank_line(),
            Gap::Line => layout.hard_line(),
            Gap::Eaten if !space::is_free(inside, at, edges) => layout.eaten_line(),
            _ if !space::is_free(inside, at, edges) => {}
            _ if !is_text => layout.hard_line(),
            Gap::Space => layout.line(),
            Gap::None | Gap::Eaten => layout.soft_line(),
        }
    };
    // 書かれた改行は、まとまりの外に置く。ブロックが 1 行に収まるかには、関わらない。
    let is_outside = |at: usize| space::gap(inside, at, edges) >= Gap::Line;
    let (has_before, has_after) = (start > 0 && !is_separated, end < nodes.len());
    if has_before && is_outside(start) {
        separate(layout, start);
    }
    let blocks = |layout: &mut Layout<'a>, range: std::ops::Range<usize>| {
        for at in range {
            if at > start || has_before && !is_outside(start) {
                separate(layout, at);
            }
            if let Node::Block(written) = &nodes[at].node {
                let edges = around(inside, at, edges);
                layout.group(|layout| block(layout, written, edges, is_text));
            }
        }
    };
    if is_text {
        layout.group(|layout| {
            blocks(layout, start..end);
            if has_after && !is_outside(end) {
                separate(layout, end);
            }
        });
    } else {
        blocks(layout, start..end);
    }
    if has_after && (!is_text || is_outside(end)) {
        separate(layout, end);
    }
    end
}

fn end_of_run(inside: &Children, start: usize, edges: Edges) -> usize {
    let is_next = |at: &usize| {
        matches!(inside.nodes[*at].node, Node::Block(_))
            && space::gap(inside, *at, edges) < Gap::Line
    };
    start + 1 + (start + 1..inside.nodes.len()).take_while(is_next).count()
}

/// `start` から `end` の手前までのブロックが、地の文と同じ行にあるか。
fn is_in_text(inside: &Children, start: usize, end: usize, edges: Edges) -> bool {
    let is_text = |at: Option<usize>, side, is_edge_free: bool| {
        let node = at.and_then(|at| inside.nodes.get(at));
        node.map_or(!is_edge_free, |child| cover::touches(&child.node, side))
    };
    space::gap(inside, start, edges) < Gap::Line
        && is_text(start.checked_sub(1), Side::End, edges.start)
        || space::gap(inside, end, edges) < Gap::Line && is_text(Some(end), Side::Start, edges.end)
}

/// 囲む要素を折るブロックがあるか。
pub fn breaks_around(inside: &Children, edges: Edges) -> bool {
    let mut at = 0;
    while at < inside.nodes.len() {
        if !matches!(inside.nodes[at].node, Node::Block(_)) {
            at += 1;
            continue;
        }
        let end = end_of_run(inside, at, edges);
        let is_text = is_in_text(inside, at, end, edges);
        if !is_text || (at..end).any(|at| !is_flowing(inside, at, edges)) {
            return true;
        }
        at = end;
    }
    false
}

/// まとまりの中に、ブロックを 1 つ並べる。`edges` は、前後に空白を足せるか。
fn block<'a>(layout: &mut Layout<'a>, block: &Block<'a>, edges: Edges, is_text: bool) {
    let edges = inner_edges(block, edges);
    if must_break(block, is_text, edges) {
        layout.break_open();
    }
    // 中身と、次のものの前の改行。
    let inside = |layout: &mut Layout<'a>, inside: &Children<'a>| {
        if inside.nodes.is_empty() {
            if inside.end >= Gap::Space || edges.start || edges.end {
                layout.line();
            }
            return;
        }
        let (start, end) = (
            space::is_free(inside, 0, edges),
            space::is_free(inside, inside.nodes.len(), edges),
        );
        let is_line = start && end;
        layout.indent(|layout| {
            if start {
                layout.line();
            }
            children(
                layout,
                inside,
                Edges {
                    is_line,
                    start,
                    end,
                    ..edges
                },
            );
        });
        if space::must_keep(inside, inside.nodes.len(), edges) {
            layout.keep_space();
        }
        if end {
            layout.line();
        } else if inside.end == Gap::Eaten {
            layout.eaten_line();
        }
    };
    let Some((first, cases)) = block.branches.split_first() else {
        return;
    };
    head(layout, first.head);
    if !block.is_switch {
        inside(layout, &first.children);
        for branch in cases {
            head(layout, branch.head);
            inside(layout, &branch.children);
        }
        head(layout, block.end);
        return;
    }
    let mut is_glued = false;
    layout.indent(|layout| {
        if !first.children.nodes.is_empty() {
            layout.hard_line();
            children(layout, &first.children, Edges::LINE);
        } else if matches!(first.head, Head::Php(_)) {
            // `switch` と最初の `case` の間に空白があると、PHP の構文の誤りになる。
            is_glued = true;
        }
        for branch in cases {
            if !std::mem::take(&mut is_glued) {
                layout.hard_line();
            }
            head(layout, branch.head);
            if !branch.children.nodes.is_empty() {
                layout.indent(|layout| {
                    layout.hard_line();
                    children(layout, &branch.children, Edges::LINE);
                });
            }
        }
    });
    layout.hard_line();
    head(layout, block.end);
}

/// 1 行に収まっても、行を分けるか。
///
/// 地の文の途中のものは、行の中の要素を含んでいてもよい。そのほかは、文だけのものを 1 行に残す。
fn must_break(block: &Block, is_text: bool, edges: Edges) -> bool {
    block.is_switch
        || block.branches.iter().any(|branch| {
            let inside = &branch.children;
            let count = inside.nodes.len();
            let is_kept = |at: usize| {
                space::gap(inside, at, edges) < Gap::Line
                    && (is_phrase(&inside.nodes[at].node)
                        || is_text && is_flowing(inside, at, edges))
            };
            count == 0 && !is_text
                || space::gap(inside, count, edges) >= Gap::Line
                || !(0..count).all(is_kept)
        })
}

/// ブロックの中身の両端に、空白を足せるか。`edges` は、ブロックの前後のもの。
fn inner_edges(block: &Block, edges: Edges) -> Edges {
    if is_loop(block) && !space::is_free_between_turns(block) {
        Edges {
            start: false,
            end: false,
            ..edges
        }
    } else {
        edges
    }
}

/// `at` のブロックの前後に、空白を足せるか。
fn around(inside: &Children, at: usize, edges: Edges) -> Edges {
    Edges {
        is_line: true,
        start: space::is_free(inside, at, edges),
        end: space::is_free(inside, at + 1, edges),
        is_top: false,
        ends_at_top: edges.is_top,
    }
}

/// 地の文と同じ行に、改行なしで書かれているか。
fn is_flowing(inside: &Children, at: usize, edges: Edges) -> bool {
    let node = &inside.nodes[at].node;
    match node {
        Node::Block(block) => {
            !must_break(block, true, inner_edges(block, around(inside, at, edges)))
        }
        Node::Element(element) if !display::is_block(element.tag.name) => match &element.content {
            Content::Void => true,
            Content::Raw(_) => false,
            Content::Children { children, .. } => {
                let edges = element::inner_edges(element.tag.name, edges.is_top);
                let count = children.nodes.len();
                (0..=count).all(|at| space::gap(children, at, edges) < Gap::Line)
                    && (0..count).all(|at| is_flowing(children, at, edges))
            }
        },
        _ => is_phrase(node),
    }
}

/// 中身を何度も出すか。
fn is_loop(block: &Block) -> bool {
    let name = match block.branches.first().map(|branch| branch.head) {
        Some(Head::Blade(directive)) => directive.name,
        Some(Head::Php(island)) => island.body.trim_start(),
        None => return false,
    };
    let is_start = |known: &str| {
        name.get(..known.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(known))
    };
    is_start("for") || is_start("while")
}
