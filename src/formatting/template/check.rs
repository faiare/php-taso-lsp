//! 整形の前後で、意味が変わっていないこと。

use super::display;
use super::tokens::is_same_program;
use super::tree::{Attribute, Child, Children, Content, Directive, Head, Island, Node, Tag};

/// 空白と、決まった書き直し（引用符、`<br>` の `/`、[`is_same_program`] の許すもの）のほかが同じか。
pub fn is_same(before: &Children, after: &Children) -> bool {
    parts(before) == parts(after)
}

/// 木を、比べるものだけの列にする。
fn parts<'a>(root: &Children<'a>) -> Vec<Part<'a>> {
    let mut parts = Vec::new();
    children(&mut parts, root);
    parts
}

#[derive(Debug)]
enum Part<'a> {
    /// 中の空白も含めて同じでなければならない。
    Exact(&'a str),
    /// 空白のほかが同じならよい。
    Loose(&'a str),
    /// 同じプログラムならよい。
    Php(&'a str),
    /// 表示に影響する空白があるか。
    Space(bool),
    End,
}

impl PartialEq for Part<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Exact(one), Self::Exact(other)) => one == other,
            (Self::Loose(one), Self::Loose(other)) => {
                let solid = |text: &str| -> Vec<char> {
                    text.split_whitespace().flat_map(str::chars).collect()
                };
                one == other || solid(one) == solid(other)
            }
            (Self::Php(one), Self::Php(other)) => is_same_program(one, other),
            (Self::Space(one), Self::Space(other)) => one == other,
            (Self::End, Self::End) => true,
            _ => false,
        }
    }
}

fn children<'a>(parts: &mut Vec<Part<'a>>, inside: &Children<'a>) {
    let mut before: Option<&Child> = None;
    for child in &inside.nodes {
        if let Some(before) = before
            && is_phrasing(&before.node)
            && is_phrasing(&child.node)
        {
            parts.push(Part::Space(child.gap > super::tree::Gap::Eaten));
        }
        node(parts, &child.node);
        before = Some(child);
    }
    parts.push(Part::End);
}

/// 前後の空白が、表示に影響するか。
fn is_phrasing(node: &Node) -> bool {
    match node {
        Node::Word(_) | Node::Echo(_) => true,
        Node::Element(element) => !display::is_block(element.tag.name),
        _ => false,
    }
}

fn node<'a>(parts: &mut Vec<Part<'a>>, node: &Node<'a>) {
    match node {
        Node::Word(text) | Node::Verbatim(text) => parts.push(Part::Exact(text)),
        Node::BladeComment(comment) | Node::HtmlComment(comment) => {
            parts.push(Part::Loose(comment.text));
        }
        Node::Declaration(text) => parts.push(Part::Loose(text)),
        Node::Echo(echo) => {
            parts.extend([Part::Exact(echo.open), Part::Php(echo.body)]);
        }
        Node::Php(written) => island(parts, *written),
        Node::PhpBlock(body) => parts.push(Part::Php(body)),
        Node::Directive(written) => directive(parts, *written),
        Node::Block(block) => {
            for branch in &block.branches {
                head(parts, branch.head);
                children(parts, &branch.children);
            }
            head(parts, block.end);
        }
        Node::Element(element) => {
            tag(parts, &element.tag);
            match &element.content {
                Content::Void => {}
                Content::Raw(text) if display::is_preformatted(element.tag.name) => {
                    parts.push(Part::Exact(text));
                }
                Content::Raw(text) => parts.push(Part::Loose(text)),
                Content::Children {
                    children: inside,
                    close,
                } => {
                    children(parts, inside);
                    parts.push(Part::Exact(close));
                }
            }
        }
        Node::Opening(written) => tag(parts, written),
        Node::Closing(name) => parts.extend([Part::Exact("/"), Part::Exact(name)]),
    }
}

fn island<'a>(parts: &mut Vec<Part<'a>>, island: Island<'a>) {
    parts.extend([Part::Exact("<?php"), Part::Php(island.body)]);
}

fn directive<'a>(parts: &mut Vec<Part<'a>>, directive: Directive<'a>) {
    parts.extend([Part::Exact("@"), Part::Exact(directive.name)]);
    parts.extend(directive.arguments.map(Part::Php));
}

fn head<'a>(parts: &mut Vec<Part<'a>>, head: Head<'a>) {
    match head {
        Head::Blade(written) => directive(parts, written),
        Head::Php(written) => island(parts, written),
    }
}

fn tag<'a>(parts: &mut Vec<Part<'a>>, tag: &Tag<'a>) {
    parts.push(Part::Exact(tag.name));
    for attribute in &tag.attributes {
        match attribute {
            Attribute::Plain { name, value } => {
                parts.push(Part::Loose(name));
                parts.extend(value.map(|value| Part::Loose(value.text)));
            }
            Attribute::Echo(echo) => parts.extend([Part::Exact(echo.open), Part::Php(echo.body)]),
            Attribute::Comment(text) => parts.push(Part::Loose(text)),
            Attribute::Directive(written) => directive(parts, *written),
            Attribute::Php(written) => island(parts, *written),
        }
    }
    parts.push(Part::End);
}
