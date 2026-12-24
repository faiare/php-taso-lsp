//! ディレクティブと、中身を持つブロック。

use super::{children, is_inline, php};
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Block, Children, Directive, Gap, Head};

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

pub fn head<'a>(layout: &mut Layout<'a>, head: Head<'a>) {
    match head {
        Head::Blade(written) => directive(layout, written),
        Head::Php(island) => php::island(layout, island),
    }
}

pub fn block<'a>(layout: &mut Layout<'a>, block: &Block<'a>) {
    if is_one_line(block) {
        for branch in &block.branches {
            head(layout, branch.head);
            layout.text(" ");
            children(layout, &branch.children, false);
            layout.text(" ");
        }
        head(layout, block.end);
        return;
    }
    let inside = |layout: &mut Layout<'a>, inside: &Children<'a>| {
        if !inside.nodes.is_empty() {
            layout.indent(|layout| {
                layout.hard_line();
                children(layout, inside, true);
            });
        }
    };
    for (at, branch) in block.branches.iter().enumerate() {
        if block.is_switch && at > 0 {
            layout.indent(|layout| {
                layout.hard_line();
                head(layout, branch.head);
                inside(layout, &branch.children);
            });
        } else {
            if at > 0 {
                layout.hard_line();
            }
            head(layout, branch.head);
            inside(layout, &branch.children);
        }
    }
    layout.hard_line();
    head(layout, block.end);
}

/// `@if ($a) A @else B @endif` のように、1 行に書いた短いものか。
pub fn is_one_line(block: &Block) -> bool {
    !block.is_switch
        && block.branches.iter().all(|branch| {
            let nodes = &branch.children.nodes;
            let mut gaps = nodes
                .iter()
                .map(|child| child.gap)
                .chain([branch.children.end]);
            !nodes.is_empty() && is_inline(&branch.children) && gaps.all(|gap| gap < Gap::Line)
        })
}
