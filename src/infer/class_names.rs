//! ソースに書かれたクラスの名前。
//!
//! 書かれた場所（継承・型・`use`・式・属性など）によらず同じ規則なので、評価とは別に、木を 1 回たどって
//! 集める。

use mago_syntax::cst::{Expression, Identifier, Node, Program, Use, UseItem, UseItems, UseType};

use super::{Observer, Symbol};
use crate::framework::Framework;
use crate::names::{NameScope, written};
use crate::parse::TextRange;

/// 書かれたクラスの名前を、すべて `observer` に知らせる。
///
/// 関数・定数の名前と、`self` などのキーワードは含まない。
pub(super) fn visit(program: &Program, framework: &Framework, observer: &mut dyn Observer) {
    let mut names = NameScope::default();
    Node::Program(program).visit_children(|child| node(child, &mut names, framework, observer));
}

fn node(node: Node, names: &mut NameScope, framework: &Framework, observer: &mut dyn Observer) {
    match node {
        Node::Namespace(namespace) => {
            let mut names = NameScope::of(namespace);
            Node::NamespaceBody(&namespace.body)
                .visit_children(|child| self::node(child, &mut names, framework, observer));
        }
        Node::Use(r#use) => {
            names.import(r#use);
            imports(r#use, framework, observer);
        }
        // 定数の名前は、クラスの名前ではない。
        Node::ConstantAccess(_) => {}
        Node::FunctionCall(call) => {
            if !matches!(call.function, Expression::Identifier(_)) {
                self::node(Node::Expression(call.function), names, framework, observer);
            }
            self::node(
                Node::ArgumentList(&call.argument_list),
                names,
                framework,
                observer,
            );
        }
        Node::FunctionPartialApplication(call) => {
            if !matches!(call.function, Expression::Identifier(_)) {
                self::node(Node::Expression(call.function), names, framework, observer);
            }
        }
        Node::Identifier(name) => report(name, &names.class(name), framework, observer),
        other => other.visit_children(|child| self::node(child, names, framework, observer)),
    }
}

fn imports(r#use: &Use, framework: &Framework, observer: &mut dyn Observer) {
    let mut import = |kind: Option<&UseType>, prefix: Option<&Identifier>, item: &UseItem| {
        if kind.is_none() {
            let name = written(&item.name);
            let full = prefix.map_or(name.clone(), |p| format!("{}\\{name}", written(p)));
            report(&item.name, &full, framework, observer);
        }
    };
    match &r#use.items {
        UseItems::Sequence(list) => list.items.iter().for_each(|item| import(None, None, item)),
        UseItems::MixedList(list) => list
            .items
            .iter()
            .for_each(|item| import(item.r#type.as_ref(), Some(&list.namespace), &item.item)),
        UseItems::TypedSequence(_) | UseItems::TypedList(_) => {}
    }
}

/// 名前空間を除いた、最後の部分の場所を知らせる。
fn report(name: &Identifier, full: &str, framework: &Framework, observer: &mut dyn Observer) {
    let written = written(name);
    let last = written.rsplit('\\').next().unwrap_or(&written);
    let range = TextRange::of(name).last(last.len());
    let symbol = framework
        .class(full)
        .map(|class| Symbol::Class(class.name.clone()));
    observer.reference(range, symbol.as_ref());
}
