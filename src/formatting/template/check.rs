//! 整形の前後で、意味が変わっていないこと。

use std::ops::Range;

use super::display;
use super::print::raw;
use super::tree::{Attribute, Child, Children, Content, Directive, Head, Island, Node, Raw, Tag};

/// 空白と、決まった書き直し（引用符、`<br>` の `/`）のほかが同じか。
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
    /// `<style>` の中身から、[`style`] で違いを除いたもの。
    Style(String),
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
            (Self::Style(one), Self::Style(other)) => one == other,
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
            parts.extend([Part::Exact(echo.open), Part::Loose(echo.body)]);
        }
        Node::Php(written) => island(parts, *written),
        Node::PhpBlock(body) => parts.push(Part::Loose(body)),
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
                Content::Raw(inside) => raw(parts, &element.tag, *inside),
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

fn raw<'a>(parts: &mut Vec<Part<'a>>, tag: &Tag<'a>, inside: Raw<'a>) {
    if display::is_preformatted(tag.name) {
        parts.push(Part::Exact(inside.text));
    } else if raw::is_style(tag)
        && let Some(strings) = raw::strings(inside)
    {
        parts.push(Part::Style(style(inside.text, &strings)));
    } else if let Some(lines) = raw::lines(tag, inside) {
        // 変えてよいのは、行の両端の空白だけ。
        parts.extend(lines.into_iter().map(|line| Part::Exact(line.trim())));
    } else {
        parts.push(Part::Exact(inside.text));
    }
}

/// CSS のうち、意味のある文字だけ。記号の隣の空白、最後の宣言の `;` と、中に特別な文字のない文字列の引用符の
/// 違いを除く。
fn style(text: &str, strings: &[Range<usize>]) -> String {
    let mut solid = String::with_capacity(text.len());
    let mut from = 0;
    for string in strings {
        let inside = &text[string.start + 1..string.end - 1];
        if raw::is_plain(inside) {
            squeeze(&mut solid, &text[from..string.start]);
            solid.extend(["'", inside, "'"]);
            from = string.end;
        }
    }
    squeeze(&mut solid, &text[from..]);
    solid.truncate(solid.trim_end().len());
    solid
}

/// `text` を、続く空白を 1 つにし、記号の隣の空白を除いて足す。
fn squeeze(solid: &mut String, text: &str) {
    for next in text.chars() {
        let before = solid.chars().next_back();
        if next.is_whitespace() {
            if before.is_some_and(|before| before != ' ' && !is_mark(before)) {
                solid.push(' ');
            }
            continue;
        }
        if is_mark(next) && before == Some(' ') {
            solid.pop();
        }
        if next == '}' && solid.ends_with(';') {
            solid.pop();
        }
        solid.push(next);
    }
}

/// 前後の空白を足したり、除いたりする記号。`/` は、コメントの端。
fn is_mark(next: char) -> bool {
    "{};,:/".contains(next)
}

fn island<'a>(parts: &mut Vec<Part<'a>>, island: Island<'a>) {
    parts.extend([Part::Exact("<?php"), Part::Loose(island.body)]);
}

fn directive<'a>(parts: &mut Vec<Part<'a>>, directive: Directive<'a>) {
    parts.extend([Part::Exact("@"), Part::Exact(directive.name)]);
    parts.extend(directive.arguments.map(Part::Loose));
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
            Attribute::Echo(echo) => parts.extend([Part::Exact(echo.open), Part::Loose(echo.body)]),
            Attribute::Comment(text) => parts.push(Part::Loose(text)),
            Attribute::Directive(written) => directive(parts, *written),
            Attribute::Php(written) => island(parts, *written),
        }
    }
    parts.push(Part::End);
}
