//! 属性。

mod code;
mod value;

use super::{block, php};
use crate::formatting::template::layout::Layout;
use crate::formatting::template::read::closes;
use crate::formatting::template::tree::{Attribute, Tag};

/// タグの中のブロックの、入れ子の上限。並べるときに再帰でたどる。
const MAX_DEPTH: usize = 50;

/// 名前の後ろから、`>` か `/>` の手前まで。
pub fn attributes<'a>(layout: &mut Layout<'a>, tag: &Tag<'a>, is_closed: bool) {
    match &tag.attributes[..] {
        [] => {
            if is_closed {
                layout.text(" ");
            }
        }
        // 1 つだけなら、長くても名前と同じ行に置く。
        [only] if !is_tall(tag, only) => {
            layout.text(" ");
            attribute(layout, tag, only);
            if is_closed {
                layout.text(" ");
            }
        }
        _ => {
            let mut list = List {
                tag,
                roles: roles(&tag.attributes),
                at: 0,
            };
            layout.indent(|layout| {
                while list.at < tag.attributes.len() {
                    list.run(layout);
                }
            });
            if is_closed {
                layout.line();
            } else {
                layout.soft_line();
            }
        }
    }
}

/// `@if (…) … @else … @endif` の中の役目。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Plain,
    Open,
    Middle,
    Close,
}

/// それぞれの属性の役目。ブロックがなければ空。
fn roles(attributes: &[Attribute]) -> Vec<Role> {
    let name = |attribute: &Attribute| match attribute {
        Attribute::Directive(directive) => Some(directive.name.to_ascii_lowercase()),
        _ => None,
    };
    let is_end = |attribute| name(attribute).is_some_and(|name| name.starts_with("end"));
    if !attributes.iter().any(is_end) {
        return Vec::new();
    }
    let mut roles = vec![Role::Plain; attributes.len()];
    let mut open: Vec<(usize, String)> = Vec::new();
    let mut middles: Vec<usize> = Vec::new();
    for (at, attribute) in attributes.iter().enumerate() {
        let Some(name) = name(attribute) else {
            continue;
        };
        if name.starts_with("else") {
            middles.push(at);
        } else if let Some(closed) = name.strip_prefix("end") {
            let mut near = open.iter().rev().take(MAX_DEPTH);
            let Some(inside) = near.position(|(_, open)| closes(closed, open)) else {
                continue;
            };
            // 間にあるものは、`@checked(…)` のように、終わりのないもの。
            let start = open[open.len() - 1 - inside].0;
            open.truncate(open.len() - 1 - inside);
            (roles[start], roles[at]) = (Role::Open, Role::Close);
            while let Some(middle) = middles.pop_if(|middle| *middle > start) {
                roles[middle] = Role::Middle;
            }
        } else {
            open.push((at, name));
        }
    }
    let mut depth = 0_usize;
    let is_deep = roles.iter().any(|role| {
        match role {
            Role::Open => depth += 1,
            Role::Close => depth -= 1,
            Role::Plain | Role::Middle => {}
        }
        depth > MAX_DEPTH
    });
    if is_deep { Vec::new() } else { roles }
}

struct List<'t, 'a> {
    tag: &'t Tag<'a>,
    roles: Vec<Role>,
    /// 次に並べる属性。
    at: usize,
}

impl<'a> List<'_, 'a> {
    /// ブロックを分ける所か終わりの手前まで、1 つずつの行に並べる。
    fn run(&mut self, layout: &mut Layout<'a>) {
        while self.at < self.tag.attributes.len() {
            match self.role() {
                Role::Middle | Role::Close => return,
                Role::Open => {
                    layout.line();
                    layout.group(|layout| self.block(layout));
                }
                Role::Plain => {
                    layout.line();
                    self.next(layout);
                }
            }
        }
    }

    /// `@if (…) … @endif`。
    fn block(&mut self, layout: &mut Layout<'a>) {
        self.next(layout);
        loop {
            layout.indent(|layout| self.run(layout));
            layout.line();
            let is_end = self.role() == Role::Close;
            self.next(layout);
            if is_end {
                return;
            }
        }
    }

    fn role(&self) -> Role {
        self.roles.get(self.at).copied().unwrap_or(Role::Plain)
    }

    fn next(&mut self, layout: &mut Layout<'a>) {
        attribute(layout, self.tag, &self.tag.attributes[self.at]);
        self.at += 1;
    }
}

/// 名前と同じ行に続けると読みにくい、複数行のものか。`@class([…])` は、続けて書く。
fn is_tall(tag: &Tag, attribute: &Attribute) -> bool {
    match attribute {
        Attribute::Plain { name, value } => value
            .as_ref()
            .is_some_and(|value| value::is_tall(tag, name, value)),
        Attribute::Echo(echo) => echo.body.trim().contains('\n'),
        Attribute::Comment(text) => text.contains('\n'),
        Attribute::Directive(_) | Attribute::Php(_) => false,
    }
}

fn attribute<'a>(layout: &mut Layout<'a>, tag: &Tag<'a>, attribute: &Attribute<'a>) {
    match attribute {
        Attribute::Plain { name, value } => {
            layout.hugged(*name);
            if let Some(value) = value {
                layout.text("=");
                value::value(layout, tag, name, value);
            }
        }
        Attribute::Echo(echo) => php::echo(layout, *echo),
        Attribute::Comment(text) => layout.hugged(*text),
        Attribute::Directive(directive) => block::directive(layout, *directive),
        Attribute::Php(island) => php::island(layout, *island),
    }
}
