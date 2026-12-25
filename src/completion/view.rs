//! 書きかけの位置で分かる型と変数。
//!
//! 位置に印の名前を差し込んだソースを評価する。印があれば、`$foo->` の次の行とつながらない。

use std::sync::Arc;

use mago_allocator::LocalArena;
use mago_span::HasSpan;
use mago_syntax::cst::{ArgumentList, Expression, Node, Program};

use super::frame::Frames;
use super::place::{Place, place};
use crate::framework::Framework;
use crate::header::Header;
use crate::index::Index;
use crate::infer::{KeyKind, Observer, Role, Symbol, analyze};
use crate::names::NameScope;
use crate::parse::{Syntax, TextRange};
use crate::types::Type;

/// 差し込む名前。
const MARK: &str = "taso_cursor_";

/// 印を差し込んだソース。
pub struct Marked {
    syntax: Syntax,
    source: String,
    /// 印の始まり。もとのソースでの位置と同じ。
    offset: usize,
}

impl Marked {
    /// `offset` が文字の途中なら `None`。
    pub fn new(syntax: Syntax, source: &str, offset: usize) -> Option<Self> {
        let (before, after) = source.split_at_checked(offset)?;
        Some(Self {
            syntax,
            source: format!("{before}{MARK}{after}"),
            offset,
        })
    }

    pub fn place(&self) -> Place<'_> {
        place(self.syntax, self.source.as_bytes(), self.offset)
    }

    pub fn header(&self) -> Header {
        let arena = LocalArena::new();
        let program = self.syntax.parse(&arena, self.source.as_bytes());
        Header::at(program, self.offset)
    }

    /// 印のソースを `find` で調べる。何も見つからなければ、位置より後ろを捨てて閉じたもので調べ直す。
    fn find<T>(&self, frames: &Frames, find: impl Fn(&Program) -> Option<T>) -> Option<T> {
        let look = |source: &str| find(self.syntax.parse(&LocalArena::new(), source.as_bytes()));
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

    /// 印のある文字列に書く名前。
    pub fn text(&self, index: &Index, frames: &Frames) -> Option<Text> {
        let look = |program: &Program| {
            let mut seen = Texts {
                offset: self.offset,
                found: None,
            };
            analyze(program, index, &mut seen);
            seen.found
        };
        self.find(frames, look).or_else(|| {
            // 閉じていない引用符。
            let written = &self.source[..self.offset + MARK.len()];
            let closers = frames.closers()?;
            ["'", "\""].iter().find_map(|quote| {
                let source = format!("{written}{quote}{closers}");
                look(self.syntax.parse(&LocalArena::new(), source.as_bytes()))
            })
        })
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
    pub fn callee(&self, index: &Index, frames: &Frames, start: usize) -> Option<Callee> {
        self.find(frames, |program| {
            let written = written_callee(Node::Program(program), start, &mut NameScope::default())?;
            let class = match written {
                Written::Named { object, name } => {
                    let mut seen = Named {
                        name,
                        symbol: None,
                        object: object.map(|range| Typed {
                            range,
                            r#type: None,
                        }),
                    };
                    analyze(program, index, &mut seen);
                    let object = seen.object.and_then(|object| object.r#type);
                    let object = object.unwrap_or_default();
                    // 位置より前にある名前なので、後ろを捨てたソースでも同じ場所にある。
                    let name = self.source.get(name.start as usize..name.end as usize)?;
                    let from = frames.class();
                    return Some(Callee {
                        symbol: seen.symbol?,
                        supplied: supplied(index, object, name, from.as_deref()),
                    });
                }
                Written::New(class) => {
                    let mut seen = Typed {
                        range: class,
                        r#type: None,
                    };
                    analyze(program, index, &mut seen);
                    seen.r#type?.named_class().class_name()?.clone()
                }
                Written::Attribute(name) => name.into(),
            };
            let found = index.method(&class, "__construct")?;
            Some(Callee {
                symbol: Symbol::Method {
                    class: found.owner.name.clone(),
                    name: found.member.name.clone(),
                },
                supplied: 0,
            })
        })
    }
}

/// 呼び出しの行き先。
pub struct Callee {
    pub symbol: Symbol,
    /// フレームワークが渡すので書かない、先頭の引数の数。
    pub supplied: usize,
}

/// クラス `from` の中で `object` の `name` を呼ぶときの、[`Callee::supplied`]。
fn supplied(index: &Index, object: Type, name: &str, from: Option<&str>) -> usize {
    let object = object.named_class().strip_null();
    let Some(class) = object.class_name() else {
        return 0;
    };
    let found = index.method(class, name);
    let framework = Framework::of(index);
    let method = framework.method((class, name), &object, from, found);
    method.map_or(0, |method| method.supplied)
}

/// 文字列に書く名前。範囲は、書かれた名前の全体。
pub enum Text {
    /// 設定やビューの名前。
    Key(TextRange, KeyKind),
    /// クラスのメンバーの名前。
    Member(TextRange, Role, Arc<str>),
}

struct Texts {
    offset: usize,
    found: Option<Text>,
}

impl Observer for Texts {
    fn key(&mut self, range: TextRange, kind: KeyKind, _: &str, _: bool) {
        if contains(range, self.offset) {
            self.found = Some(Text::Key(range, kind));
        }
    }

    fn member_name(&mut self, range: TextRange, role: Role, class: &Arc<str>) {
        if contains(range, self.offset) {
            self.found = Some(Text::Member(range, role, class.clone()));
        }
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
    name: TextRange,
    symbol: Option<Symbol>,
    /// メソッドを呼ぶ相手。
    object: Option<Typed>,
}

impl Observer for Named {
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        if let Some(object) = &mut self.object {
            object.expression(range, r#type);
        }
    }

    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        // `A\foo` の指すものは、最後の `foo` の範囲で知らせてくる。
        if range.end == self.name.end && range.start >= self.name.start {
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

/// 書かれた呼び出し。
enum Written {
    /// 関数かメソッドの名前。`object` は、メソッドの `->` か `::` の左。
    Named {
        object: Option<TextRange>,
        name: TextRange,
    },
    /// `new` の後の式。
    New(TextRange),
    /// 属性のクラスの完全な名前。
    Attribute(String),
}

fn written_callee(node: Node, start: usize, names: &mut NameScope) -> Option<Written> {
    let starts = |list: &ArgumentList| list.left_parenthesis.start.offset as usize == start;
    let named = |object: Option<&Expression>, name| {
        let object = object.map(TextRange::of);
        Some(Written::Named { object, name })
    };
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
            named(None, TextRange::of(call.function))
        }
        Node::MethodCall(call) if starts(&call.argument_list) => {
            named(Some(call.object), TextRange::of(&call.method))
        }
        Node::NullSafeMethodCall(call) if starts(&call.argument_list) => {
            named(Some(call.object), TextRange::of(&call.method))
        }
        Node::StaticMethodCall(call) if starts(&call.argument_list) => {
            named(Some(call.class), TextRange::of(&call.method))
        }
        Node::Instantiation(new) if new.argument_list.as_ref().is_some_and(starts) => {
            Some(Written::New(TextRange::of(new.class)))
        }
        Node::Attribute(attribute) => attribute
            .argument_list
            .as_ref()
            .filter(|list| list.span().start.offset as usize == start)
            .map(|_| Written::Attribute(names.class(&attribute.name))),
        _ => None,
    };
    found.or_else(|| {
        let mut found = None;
        node.visit_children(|child| {
            // `use` は、前にあるものをすべて読む。
            let is_before = TextRange::of(&child).start as usize <= start;
            if found.is_none() && is_before {
                found = written_callee(child, start, names);
            }
        });
        found
    })
}
