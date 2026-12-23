//! ソースに書かれたクラスの名前と、`use` に書かれた名前。
//!
//! 書かれた場所（継承・型・`use`・式・属性など）によらず同じ規則なので、評価とは別に、木を 1 回たどって
//! 集める。

use mago_syntax::cst::{
    AttributeList, ClassLikeMember, Expression, Extends, Hint, Identifier, LocalIdentifier, Node,
    Program, TraitUse, TraitUseAdaptation, TraitUseMethodReference, TraitUseSpecification, Use,
    UseItem, UseItems, UseType,
};

use super::{Absent, Observer, Symbol};
use crate::framework::Framework;
use crate::index::Index;
use crate::names::{NameScope, text, written};
use crate::parse::TextRange;

/// 書かれたクラスの名前を、すべて `observer` に知らせる。
///
/// `self`・`static` は囲んでいるクラスを、`parent` はその親を指すとする。使った関数・定数の名前は含まない。
pub(super) fn visit(
    program: &Program,
    index: &Index,
    framework: &Framework,
    observer: &mut dyn Observer,
) {
    let mut visitor = Visitor {
        names: NameScope::default(),
        class: None,
        parent: None,
        index,
        framework,
        observer,
    };
    Node::Program(program).visit_children(|child| visitor.visit(child));
}

struct Visitor<'a> {
    names: NameScope,
    /// 囲んでいるクラスと、その親の完全な名前。無名クラスの名前はない。
    class: Option<String>,
    parent: Option<String>,
    index: &'a Index,
    framework: &'a Framework<'a>,
    observer: &'a mut dyn Observer,
}

impl Visitor<'_> {
    fn visit(&mut self, node: Node) {
        match node {
            Node::Namespace(namespace) => {
                let outer = std::mem::replace(&mut self.names, NameScope::of(namespace));
                Node::NamespaceBody(&namespace.body).visit_children(|child| self.visit(child));
                self.names = outer;
            }
            Node::Use(r#use) => {
                self.names.import(r#use);
                self.imports(r#use);
            }
            Node::TraitUse(r#use) => {
                node.visit_children(|child| self.visit(child));
                self.adaptations(r#use);
            }
            // 定数の名前は、クラスの名前ではない。
            Node::ConstantAccess(_) => {}
            Node::FunctionCall(call) => {
                if !matches!(call.function, Expression::Identifier(_)) {
                    self.visit(Node::Expression(call.function));
                }
                self.visit(Node::ArgumentList(&call.argument_list));
            }
            Node::FunctionPartialApplication(call) => {
                if !matches!(call.function, Expression::Identifier(_)) {
                    self.visit(Node::Expression(call.function));
                }
            }
            Node::Identifier(name) => {
                let class = self.names.class(name);
                let symbol = self.class(&class);
                self.observer.reference(last(name), symbol.as_ref());
                if symbol.is_none() {
                    self.observer.absent(last(name), Absent::Class(&class));
                }
            }
            Node::Class(class) => {
                let name = self.names.qualify(&text(class.name.value));
                self.strings(
                    &name,
                    class.attribute_lists.as_slice(),
                    class.members.as_slice(),
                );
                self.members(node, Some(name), class.extends.as_ref());
            }
            Node::Interface(class) => {
                let name = self.names.qualify(&text(class.name.value));
                self.members(node, Some(name), None);
            }
            Node::Trait(class) => {
                let name = self.names.qualify(&text(class.name.value));
                self.strings(
                    &name,
                    class.attribute_lists.as_slice(),
                    class.members.as_slice(),
                );
                self.members(node, Some(name), None);
            }
            Node::Enum(class) => {
                let name = self.names.qualify(&text(class.name.value));
                self.members(node, Some(name), None);
            }
            Node::AnonymousClass(class) => {
                // 引数は、外側のクラスの中で書かれている。
                if let Some(arguments) = &class.argument_list {
                    self.visit(Node::PartialArgumentList(arguments));
                }
                self.members(node, None, class.extends.as_ref());
            }
            Node::Expression(Expression::Self_(keyword) | Expression::Static(keyword))
            | Node::Hint(Hint::Self_(keyword) | Hint::Static(keyword)) => {
                let class = self.class.clone();
                self.report(TextRange::of(keyword), class.as_deref());
            }
            Node::Expression(Expression::Parent(keyword)) | Node::Hint(Hint::Parent(keyword)) => {
                let parent = self.parent.clone();
                self.report(TextRange::of(keyword), parent.as_deref());
            }
            other => other.visit_children(|child| self.visit(child)),
        }
    }

    /// フレームワークが名前として読む、クラス `name` の属性などの文字列。
    fn strings(&mut self, name: &str, attributes: &[AttributeList], members: &[ClassLikeMember]) {
        let framework = self.framework;
        for (range, symbol) in framework.names_in_class(name, attributes, members, &self.names) {
            self.observer.reference(range, Some(&symbol));
        }
    }

    /// クラスの中。`name` と `extends` は、そのクラスのもの。
    fn members(&mut self, class: Node, name: Option<String>, extends: Option<&Extends>) {
        let parent = extends.and_then(|extends| extends.types.iter().next());
        let parent = parent.map(|parent| self.names.class(parent));
        let outer = (
            std::mem::replace(&mut self.class, name),
            std::mem::replace(&mut self.parent, parent),
        );
        class.visit_children(|child| {
            if !matches!(child, Node::PartialArgumentList(_)) {
                self.visit(child);
            }
        });
        (self.class, self.parent) = outer;
    }

    fn imports(&mut self, r#use: &Use) {
        match &r#use.items {
            UseItems::Sequence(list) => {
                list.items
                    .iter()
                    .for_each(|item| self.import(None, None, item));
            }
            UseItems::TypedSequence(list) => {
                list.items
                    .iter()
                    .for_each(|item| self.import(Some(&list.r#type), None, item));
            }
            UseItems::TypedList(list) => list
                .items
                .iter()
                .for_each(|item| self.import(Some(&list.r#type), Some(&list.namespace), item)),
            UseItems::MixedList(list) => list.items.iter().for_each(|item| {
                self.import(item.r#type.as_ref(), Some(&list.namespace), &item.item);
            }),
        }
    }

    fn import(&mut self, kind: Option<&UseType>, prefix: Option<&Identifier>, item: &UseItem) {
        let name = written(&item.name);
        let full = prefix.map_or(name.clone(), |p| format!("{}\\{name}", written(p)));
        let symbol = match kind {
            None => self.class(&full),
            Some(UseType::Function(_)) => {
                let function = self.index.function(&full);
                function.map(|function| Symbol::Function(function.name.clone()))
            }
            Some(UseType::Const(_)) => {
                let constant = self.index.constants(&full).next();
                constant.map(|(_, constant)| Symbol::GlobalConstant(constant.name.clone()))
            }
        };
        self.observer.reference(last(&item.name), symbol.as_ref());
        if let Some(alias) = &item.alias {
            let range = TextRange::of(&alias.identifier);
            self.observer.reference(range, symbol.as_ref());
        }
    }

    /// `use A, B { A::foo insteadof B; foo as bar; }` の、トレイトのメソッドの名前。
    fn adaptations(&mut self, r#use: &TraitUse) {
        let TraitUseSpecification::Concrete(body) = &r#use.specification else {
            return;
        };
        for adaptation in &body.adaptations {
            let absolute = match adaptation {
                TraitUseAdaptation::Precedence(rule) => &rule.method_reference,
                TraitUseAdaptation::Alias(rule) => match &rule.method_reference {
                    TraitUseMethodReference::Absolute(name) => name,
                    TraitUseMethodReference::Identifier(name) => {
                        let traits = r#use.trait_names.iter();
                        let traits = traits.map(|name| self.names.class(name)).collect();
                        self.adapted(name, traits);
                        continue;
                    }
                },
            };
            let r#trait = self.names.class(&absolute.trait_name);
            self.adapted(&absolute.method_name, vec![r#trait]);
        }
    }

    /// `traits` のどれかにあるメソッドの名前。2 つ以上にあれば、分からないとする。
    fn adapted(&mut self, name: &LocalIdentifier, traits: Vec<String>) {
        let method = text(name.value);
        let mut found = traits.iter().filter_map(|name| {
            let found = self.index.method(name, &method)?;
            found.is_declared.then(|| Symbol::Method {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            })
        });
        let symbol = found.next().filter(|_| found.next().is_none());
        self.observer
            .reference(TextRange::of(name), symbol.as_ref());
    }

    fn report(&mut self, range: TextRange, class: Option<&str>) {
        let symbol = class.and_then(|class| self.class(class));
        self.observer.reference(range, symbol.as_ref());
    }

    fn class(&self, full: &str) -> Option<Symbol> {
        let class = self.framework.class(full)?;
        Some(Symbol::Class(class.name.clone()))
    }
}

/// 名前空間を除いた、最後の部分の場所。
fn last(name: &Identifier) -> TextRange {
    let written = written(name);
    let last = written.rsplit('\\').next().unwrap_or(&written);
    TextRange::of(name).last(last.len())
}
