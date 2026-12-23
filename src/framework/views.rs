//! ビュー（テンプレート）に値を渡すファイル。
//!
//! 渡す値の型は、書いた所を推論しないと分からない。要約のときは、名前をそのまま書いた呼び出しがあれば
//! ソースを残すだけにし、テンプレートを推論するときに評価する。索引より下に置く。

use mago_database::file::FileId;
use mago_syntax::cst::{
    ClassLikeMemberSelector, Expression, Literal, LiteralString, Node, Program,
};

use crate::blade::view;
use crate::names::text;
use crate::parse::Syntax;

/// ビューに値を渡すファイル。
#[derive(Debug, PartialEq)]
pub struct Renderer {
    /// 渡す相手（[`view`]）。
    pub views: Vec<FileId>,
    pub syntax: Syntax,
    pub source: Box<[u8]>,
}

/// `program` が値を渡すビュー。なければ `None`。
pub fn collect(program: &Program) -> Option<Renderer> {
    let mut views = Vec::new();
    // 長い式でスタックを使い切らないように、再帰しないでたどる。
    let mut rest = vec![Node::Program(program)];
    while let Some(node) = rest.pop() {
        let arguments = match node {
            Node::FunctionCall(call) => match call.function {
                Expression::Identifier(name) if is_view_function(name.last_segment()) => {
                    Some(&call.argument_list)
                }
                _ => None,
            },
            Node::MethodCall(call) => is_view_method(&call.method).then_some(&call.argument_list),
            Node::StaticMethodCall(call) => {
                is_view_method(&call.method).then_some(&call.argument_list)
            }
            // メールの本文。
            Node::Instantiation(new) => match new.class {
                Expression::Identifier(name) if name.last_segment() == b"Content" => {
                    new.argument_list.as_ref()
                }
                _ => None,
            },
            _ => None,
        };
        if let Node::FunctionCall(call) = node
            && let Expression::Identifier(name) = call.function
            && let Some(component) = name.value().strip_prefix(b"x-")
        {
            let named = component_views(&text(component));
            views.extend(named.iter().map(|name| view(name)));
        }
        // 名前の位置は、呼ぶものによって違う。ビューの名前でないものが混ざっても、評価するときに分かる。
        let written = arguments.into_iter().flat_map(|list| &list.arguments);
        views.extend(written.filter_map(|argument| match argument.value() {
            Expression::Literal(Literal::String(LiteralString {
                value: Some(name), ..
            })) => Some(view(&text(name))),
            _ => None,
        }));
        node.visit_children(|child| rest.push(child));
    }
    views.sort_unstable();
    views.dedup();
    (!views.is_empty()).then(|| Renderer {
        views,
        syntax: Syntax::written(program),
        source: program.source_text.into(),
    })
}

/// クラスのないコンポーネント `<x-…>` のテンプレートになる名前。どれか 1 つがある。
pub fn component_views(name: &str) -> [String; 3] {
    let last = name.rsplit('.').next().unwrap_or(name);
    let view = format!("components.{name}");
    [format!("{view}.index"), format!("{view}.{last}"), view]
}

/// `view(…)` と、別のテンプレートを使う Blade のディレクティブ。
fn is_view_function(name: &[u8]) -> bool {
    let name = name.to_ascii_lowercase();
    name == b"view"
        || name.starts_with(b"@include")
        || [&b"@component"[..], b"@each", b"@extends"].contains(&&*name)
}

/// 名前だけで選ぶ。`make` は、ビューのほかのものを作ることも多い。
fn is_view_method(method: &ClassLikeMemberSelector) -> bool {
    let names = [&b"view"[..], b"make", b"markdown", b"loadView"];
    matches!(method, ClassLikeMemberSelector::Identifier(name) if names.contains(&name.value))
}
