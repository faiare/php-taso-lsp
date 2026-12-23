//! 書きかけの位置で分かる型と変数。
//!
//! 位置に印の名前を差し込んだソースを評価する。印があれば、`$foo->` の次の行とつながらない。

use mago_allocator::LocalArena;
use mago_span::HasSpan;
use mago_syntax::cst::{ArgumentList, Expression, Node, Program};

use super::frame::Frames;
use super::header::Header;
use super::place::{Place, place};
use crate::index::Index;
use crate::infer::{Observer, Symbol, analyze};
use crate::names::NameScope;
use crate::parse::{TextRange, parse};
use crate::types::Type;

/// 差し込む名前。
const MARK: &str = "taso_cursor_";

/// 印を差し込んだソース。
pub struct Marked {
    source: String,
    /// 印の始まり。もとのソースでの位置と同じ。
    offset: usize,
}

impl Marked {
    /// `offset` が文字の途中なら `None`。
    pub fn new(source: &str, offset: usize) -> Option<Self> {
        let (before, after) = source.split_at_checked(offset)?;
        Some(Self {
            source: format!("{before}{MARK}{after}"),
            offset,
        })
    }

    pub fn place(&self) -> Place<'_> {
        place(self.source.as_bytes(), self.offset)
    }

    pub fn header(&self) -> Header {
        let arena = LocalArena::new();
        let program = parse(&arena, self.source.as_bytes());
        Header::at(program, self.offset)
    }

    /// 印のソースを `find` で調べる。何も見つからなければ、位置より後ろを捨てて閉じたもので調べ直す。
    fn find<T>(&self, frames: &Frames, find: impl Fn(&Program) -> Option<T>) -> Option<T> {
        let look = |source: &str| find(parse(&LocalArena::new(), source.as_bytes()));
        look(&self.source).or_else(|| {
            let end = self.offset + MARK.len();
            look(&format!("{}{}", &self.source[..end], frames.closers()?))
        })
    }

    /// 印のメンバーの、持ち主の型。
    pub fn owner(&self, index: &Index, frames: &Frames) -> Type {
        let offset = self.offset;
        let owner = self.find(frames, |program| {
            let object = object(Node::Program(program), offset)?;
            let mut seen = Typed {
                range: TextRange::of(object),
                r#type: None,
            };
            analyze(program, index, &mut seen);
            // `::` の左の文字列は、クラスの名前。
            seen.r#type.map(Type::named_class)
        });
        owner.unwrap_or_default()
    }

    /// 印の場所で見える変数。後に宣言したものから順に並べる。
    pub fn variables(&self, index: &Index, frames: &Frames) -> Vec<(String, Type)> {
        let variables = self.find(frames, |program| {
            let mut seen = Variables {
                offset: self.offset,
                visible: None,
            };
            analyze(program, index, &mut seen);
            seen.visible
        });
        variables.unwrap_or_default()
    }

    /// 引数の並びが `start` で始まる呼び出しの、呼ぶもの。
    pub fn callee(&self, index: &Index, frames: &Frames, start: usize) -> Option<Symbol> {
        self.find(frames, |program| {
            let callee = callee(Node::Program(program), start, &mut NameScope::default())?;
            let class = match callee {
                Callee::Named(range) => {
                    let mut seen = Named {
                        range,
                        symbol: None,
                    };
                    analyze(program, index, &mut seen);
                    return seen.symbol;
                }
                Callee::New(range) => {
                    let mut seen = Typed {
                        range,
                        r#type: None,
                    };
                    analyze(program, index, &mut seen);
                    seen.r#type?.named_class().class_name()?.clone()
                }
                Callee::Attribute(name) => name.into(),
            };
            let found = index.method(&class, "__construct")?;
            Some(Symbol::Method {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            })
        })
    }
}

struct Typed {
    range: TextRange,
    r#type: Option<Type>,
}

impl Observer for Typed {
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        if range == self.range {
            self.r#type = Some(r#type.clone());
        }
    }
}

struct Named {
    range: TextRange,
    symbol: Option<Symbol>,
}

impl Observer for Named {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        // `A\foo` の指すものは、最後の `foo` の範囲で知らせてくる。
        if range.end == self.range.end && range.start >= self.range.start {
            self.symbol = symbol.cloned();
        }
    }
}

struct Variables {
    offset: usize,
    visible: Option<Vec<(String, Type)>>,
}

impl Observer for Variables {
    fn scope(&mut self, variable: TextRange, visible: &dyn Fn() -> Vec<(String, Type)>) {
        if contains(variable, self.offset) {
            self.visible = Some(visible());
        }
    }
}

fn contains(range: TextRange, offset: usize) -> bool {
    (range.start as usize..range.end as usize).contains(&offset)
}

/// メンバーの名前が `offset` を含む式の、`->` か `::` の左。
fn object<'a>(node: Node<'a, 'a>, offset: usize) -> Option<&'a Expression<'a>> {
    let named = |object, name: TextRange| contains(name, offset).then_some(object);
    let found = match node {
        Node::PropertyAccess(node) => named(node.object, TextRange::of(&node.property)),
        Node::NullSafePropertyAccess(node) => named(node.object, TextRange::of(&node.property)),
        Node::StaticPropertyAccess(node) => named(node.class, TextRange::of(&node.property)),
        Node::ClassConstantAccess(node) => named(node.class, TextRange::of(&node.constant)),
        Node::MethodCall(node) => named(node.object, TextRange::of(&node.method)),
        Node::NullSafeMethodCall(node) => named(node.object, TextRange::of(&node.method)),
        Node::StaticMethodCall(node) => named(node.class, TextRange::of(&node.method)),
        Node::MethodPartialApplication(node) => named(node.object, TextRange::of(&node.method)),
        Node::StaticMethodPartialApplication(node) => {
            named(node.class, TextRange::of(&node.method))
        }
        _ => None,
    };
    found.or_else(|| {
        let mut found = None;
        node.visit_children(|child| {
            if found.is_none() && contains(TextRange::of(&child), offset) {
                found = object(child, offset);
            }
        });
        found
    })
}

enum Callee {
    /// 関数かメソッドの名前。
    Named(TextRange),
    /// `new` の後の式。
    New(TextRange),
    /// 属性のクラスの完全な名前。
    Attribute(String),
}

fn callee(node: Node, start: usize, names: &mut NameScope) -> Option<Callee> {
    let starts = |list: &ArgumentList| list.left_parenthesis.start.offset as usize == start;
    let found = match node {
        Node::Namespace(namespace) => {
            *names = NameScope::of(namespace);
            None
        }
        Node::Use(r#use) => {
            names.import(r#use);
            None
        }
        Node::FunctionCall(call) if starts(&call.argument_list) => {
            Some(Callee::Named(TextRange::of(call.function)))
        }
        Node::MethodCall(call) if starts(&call.argument_list) => {
            Some(Callee::Named(TextRange::of(&call.method)))
        }
        Node::NullSafeMethodCall(call) if starts(&call.argument_list) => {
            Some(Callee::Named(TextRange::of(&call.method)))
        }
        Node::StaticMethodCall(call) if starts(&call.argument_list) => {
            Some(Callee::Named(TextRange::of(&call.method)))
        }
        Node::Instantiation(new) if new.argument_list.as_ref().is_some_and(starts) => {
            Some(Callee::New(TextRange::of(new.class)))
        }
        Node::Attribute(attribute) => attribute
            .argument_list
            .as_ref()
            .filter(|list| list.span().start.offset as usize == start)
            .map(|_| Callee::Attribute(names.class(&attribute.name))),
        _ => None,
    };
    found.or_else(|| {
        let mut found = None;
        node.visit_children(|child| {
            // `use` は、前にあるものをすべて読む。
            let is_before = TextRange::of(&child).start as usize <= start;
            if found.is_none() && is_before {
                found = callee(child, start, names);
            }
        });
        found
    })
}
