//! ブロックを始めるもの・分けるもの・終えるものの対応。

use std::collections::HashMap;

use super::pieces::{BRACED_SWITCH, Control, Piece, php_control};
use crate::formatting::template::tree::{Gap, Head};

/// 対応を探してさかのぼる、終わっていないものの数。閉じ忘れが続いても、時間がかかり続けないようにする。
const MAX_OPEN: usize = 1_000;

/// 始めるものの位置から、分けるものと終えるものの位置を引く表。
pub struct Pairs(HashMap<usize, Vec<usize>>);

/// まだ終わっていないもの。
struct Open<'p> {
    at: usize,
    name: &'p str,
    marks: Vec<usize>,
}

impl Pairs {
    pub fn of(pieces: &[(Gap, Option<Piece>)]) -> Self {
        let mut pairs = HashMap::new();
        let mut open: Vec<Open> = Vec::new();
        for (at, (_, piece)) in pieces.iter().enumerate() {
            let Some(Piece::Control(_, control)) = piece else {
                continue;
            };
            match control {
                Control::Open(name) => open.push(Open {
                    at,
                    name,
                    marks: Vec::new(),
                }),
                Control::Middle(name) => {
                    if let Some(owner) = open
                        .iter_mut()
                        .rev()
                        .take(MAX_OPEN)
                        .find(|open| splits(name, open.name))
                    {
                        owner.marks.push(at);
                    }
                }
                Control::Close(name) => {
                    let Some(position) = open
                        .iter()
                        .rev()
                        .take(MAX_OPEN)
                        .position(|open| closes(name, open.name))
                    else {
                        continue;
                    };
                    open.truncate(open.len() - position);
                    if let Some(mut owner) = open.pop() {
                        owner.marks.push(at);
                        pairs.insert(owner.at, owner.marks);
                    }
                }
            }
        }
        Self(pairs)
    }

    /// `at` から始まるブロックの、終わりの位置。
    pub fn last_mark(&self, at: usize) -> Option<usize> {
        self.0.get(&at)?.last().copied()
    }

    /// `at` から始まるブロックを分ける所と、最後に終わりの位置。ブロックでなければ `None`。
    pub fn marks(&mut self, at: usize) -> Option<Vec<usize>> {
        self.0.remove(&at)
    }
}

/// `@else` などの `middle` が、`open` を分けるか。
fn splits(middle: &str, open: &str) -> bool {
    let is_loop = ["for", "foreach", "while", "switch"].contains(&open);
    let is_section = [
        "section",
        "push",
        "prepend",
        "slot",
        "component",
        "fragment",
        "once",
    ];
    match middle {
        "empty" => open == "forelse",
        "case" | "default" => open == "switch" || open == BRACED_SWITCH,
        "}" => open == "{",
        _ if open == BRACED_SWITCH => false,
        _ => !is_loop && open != "forelse" && open != "{" && !is_section.contains(&open),
    }
}

/// `@end…` の `…` が `close` のものが、`open` を終えるか。
pub fn closes(close: &str, open: &str) -> bool {
    match close {
        "if" => ["if", "hassection", "sectionmissing", "hasstack"].contains(&open),
        "can" => ["can", "cannot", "canany"].contains(&open),
        "{" => open == "{" || open == BRACED_SWITCH,
        _ => close == open,
    }
}

pub fn is_switch(head: &Head) -> bool {
    match head {
        Head::Blade(directive) => directive.name.eq_ignore_ascii_case("switch"),
        Head::Php(island) => matches!(
            php_control(island.body),
            Some(Control::Open(name)) if name == "switch" || name == BRACED_SWITCH
        ),
    }
}
