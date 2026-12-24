//! 整形の前後で、意味が変わっていないこと。

use std::ops::Range;

use super::display;
use super::kind::{Kind, Language, kind};
use super::print::raw;
use super::tokens::is_same_program;
use super::tree::{
    self, Attribute, Child, Children, Content, Directive, Echo, Head, Island, Node, Raw, Tag, Value,
};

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
            (Self::Php(one), Self::Php(other)) => is_same_program(one, other),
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
        Node::Echo(written) => echo(parts, *written),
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

fn echo<'a>(parts: &mut Vec<Part<'a>>, echo: Echo<'a>) {
    parts.extend([Part::Exact(echo.open), Part::Php(echo.body)]);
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
                if let Some(written) = value {
                    value_parts(parts, kind(tag, name, written), written);
                }
            }
            Attribute::Echo(written) => echo(parts, *written),
            Attribute::Comment(text) => parts.push(Part::Loose(text)),
            Attribute::Directive(written) => directive(parts, *written),
            Attribute::Php(written) => island(parts, *written),
        }
    }
    parts.push(Part::End);
}

fn value_parts<'a>(parts: &mut Vec<Part<'a>>, kind: Kind, value: &Value<'a>) {
    let last = value.parts.len().saturating_sub(1);
    for (at, part) in value.parts.iter().enumerate() {
        match *part {
            tree::Part::Text(text) => match kind {
                Kind::Text => parts.push(Part::Exact(text)),
                Kind::Code(_) if text.trim().is_empty() => {}
                Kind::Code(Language::Php) if last == 0 => parts.push(Part::Php(text)),
                Kind::Code(_) => parts.push(Part::Loose(text)),
                Kind::Names => {
                    let is_space = |next: char| next.is_ascii_whitespace();
                    // 端の空白は、あってもなくてもよい。
                    if at > 0 && !(at == last && text.trim_ascii().is_empty()) {
                        parts.push(Part::Space(text.starts_with(is_space)));
                    }
                    parts.extend(text.split_ascii_whitespace().map(Part::Exact));
                    if at < last && !(at == 0 && text.trim_ascii().is_empty()) {
                        parts.push(Part::Space(text.ends_with(is_space)));
                    }
                }
            },
            tree::Part::Echo(written) => echo(parts, written),
            tree::Part::Directive(written) => directive(parts, written),
            tree::Part::Other(text) => parts.push(Part::Exact(text)),
        }
    }
    parts.push(Part::End);
}
