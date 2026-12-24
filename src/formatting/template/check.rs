//! 整形の前後で、意味が変わっていないこと。

use std::borrow::Cow;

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
    /// 整形すると決まった形になる、`<style>` の中身の一部。
    Style(Cow<'a, str>),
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
        Node::Element(element) => {
            !display::is_block(element.tag.name) && !element.tag.name.eq_ignore_ascii_case("br")
        }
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
    } else if let Some(sheet) = raw::sheet(tag, inside) {
        parts.extend(sheet.parts().into_iter().map(Part::Style));
    } else if let Some(lines) = raw::lines(tag, inside) {
        // 変えてよいのは、行の両端の空白だけ。
        parts.extend(lines.into_iter().map(|line| Part::Exact(line.trim())));
    } else {
        parts.push(Part::Exact(inside.text));
    }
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

#[cfg(test)]
mod tests {
    use super::super::read::read;
    use super::is_same;

    #[track_caller]
    fn style_is_same(before: &str, after: &str) -> bool {
        let [before, after] = [before, after].map(|css| format!("<style>\n{css}\n</style>"));
        is_same(&read(&before, true).unwrap(), &read(&after, true).unwrap())
    }

    #[test]
    fn whitespace_that_css_ignores_may_change() {
        for (before, after) in [
            ("a{top:0}", "a {\n    top: 0;\n}"),
            ("a , b{top :0 ;left:0}", "a,\nb {\n top: 0;\n left: 0;\n}"),
            ("a{top:0; /* b */}", "a {\n top: 0;\n /* b */\n}"),
            ("a{b:\nc,\nd}", "a {\n b:\n  c,\n  d;\n}"),
            ("a{content:\"b  c\"}", "a {\n content: 'b  c';\n}"),
            (
                "@media print{a:hover{top:0}}",
                "@media print {\n a:hover {\n top: 0;\n }\n}",
            ),
        ] {
            assert!(style_is_same(before, after), "{before}");
        }
    }

    #[test]
    fn whitespace_that_changes_css_is_found() {
        for (before, after) in [
            // 子孫のセレクターになる。
            ("a:hover{top:0}", "a :hover{top:0}"),
            ("a{b:hover{top:0}}", "a{b :hover{top:0}}"),
            ("a.b{top:0}", "a .b{top:0}"),
            ("a[b]{top:0}", "a [b]{top:0}"),
            ("a:is(b :c){top:0}", "a:is(b:c){top:0}"),
            ("a/**/b{top:0}", "a /**/b{top:0}"),
            ("a/**/b{top:0}", "a/**/ b{top:0}"),
            ("a{{ $b }}{top:0}", "a {{ $b }}{top:0}"),
            ("{{ $a }}:hover{top:0}", "{{ $a }} :hover{top:0}"),
            ("{{ $a }}.b{top:0}", "{{ $a }} .b{top:0}"),
            // 条件や値が変わる。
            (
                "@media print and (a:b){c{top:0}}",
                "@media print and(a:b){c{top:0}}",
            ),
            ("a{margin:0 -1px}", "a{margin:0-1px}"),
            ("a{width:calc(1px - 2px)}", "a{width:calc(1px -2px)}"),
            ("a{width:{{ $a }} {{ $b }}}", "a{width:{{ $a }}{{ $b }}}"),
            ("a{b:c /d}", "a{b:c/ d}"),
            // 文字列の中。
            ("a{content:\"b, c\"}", "a{content:\"b,c\"}"),
            ("a{content:\"{{ $b }}: c\"}", "a{content:\"{{ $b }}:c\"}"),
            ("a{content:\"it's / b\"}", "a{content:\"it's/b\"}"),
            ("a{content:\"it's\"}", "a{content:\"its\"}"),
            // 空白のほか。
            ("a{top:0;left:0}", "a{top:0 left:0}"),
            ("a,b{top:0}", "a b{top:0}"),
            ("a{top:0}b{top:0}", "a{top:0 b{top:0}}"),
        ] {
            assert!(!style_is_same(before, after), "{before}");
        }
    }
}
