//! 1 つのファイルの宣言を、書かれた入れ子のまま集める。
//!
//! 索引を使わず、構文木だけを読む。関数の中の宣言も、書きかけで閉じていないものの中の宣言も集める。

use mago_span::HasSpan;
use mago_syntax::comments::docblock::get_docblock_before_position;
use mago_syntax::cst::{
    AttributeList, Call, ClassLikeMember, Expression, LocalIdentifier, Method, Node, Program,
    Property, Statement, Trivia,
};

use super::Kind;
use crate::index::defined;
use crate::names::{namespace_body, text, written};
use crate::parse::TextRange;
use crate::references::name_of_constant;

/// 宣言 1 つ。
#[derive(Debug, PartialEq, Eq)]
pub struct Item {
    /// 書かれたとおりの名前。プロパティは `$` を付け、`define` の定数は名前空間も含む。
    pub name: String,
    pub kind: Kind,
    /// 宣言の全体。属性と、すぐ前の docblock を含む。
    pub range: TextRange,
    /// 名前だけの範囲。いつも [`Self::range`] の中にある。
    pub name_range: TextRange,
    pub children: Vec<Item>,
}

/// `program` の宣言。名前のまだないものは除き、その中の宣言は外側に入れる。
#[must_use]
pub fn outline(program: &Program) -> Vec<Item> {
    let outliner = Outliner {
        source: program.source_text,
        trivia: program.trivia.as_slice(),
    };
    let mut found = Vec::new();
    outliner.inside(Node::Program(program), &mut found);
    found
}

struct Outliner<'a> {
    source: &'a [u8],
    trivia: &'a [Trivia<'a>],
}

impl Outliner<'_> {
    /// `node` の中の宣言。式の中（無名のクラスなど）は見ない。
    fn inside(&self, node: Node, found: &mut Vec<Item>) {
        node.visit_children(|child| match child {
            Node::Statement(statement) => self.statement(statement, found),
            Node::Expression(_) => {}
            child => self.inside(child, found),
        });
    }

    fn statements(&self, statements: &[Statement]) -> Vec<Item> {
        let mut found = Vec::new();
        for statement in statements {
            self.statement(statement, &mut found);
        }
        found
    }

    fn statement(&self, statement: &Statement, found: &mut Vec<Item>) {
        let whole = TextRange::of(statement);
        let (kind, name, members) = match statement {
            Statement::Namespace(namespace) => {
                let children = self.statements(namespace_body(namespace));
                let name = namespace.name.as_ref();
                let (name, range) = name.map_or_else(
                    || (String::new(), whole),
                    |name| (written(name), TextRange::of(name)),
                );
                return self.add(found, Kind::Namespace, (name, range), whole, children);
            }
            Statement::Function(function) => {
                let children = self.statements(function.body.statements.as_slice());
                let name = named(&function.name);
                let whole = self.documented(whole, &[]);
                return self.add(found, Kind::Function, name, whole, children);
            }
            Statement::Constant(constant) => {
                let whole = self.documented(whole, constant.attribute_lists.as_slice());
                let items = constant.items.iter();
                let items = items.map(|item| (named(&item.name), TextRange::of(item)));
                return self.list(found, Kind::Constant, whole, items.collect());
            }
            Statement::Expression(written) => {
                if let Expression::Call(Call::Function(call)) = written.expression
                    && let Some((name, range, _)) = defined(call)
                {
                    let range = name_of_constant(&name, range);
                    let whole = self.documented(whole, &[]);
                    self.add(found, Kind::Constant, (name, range), whole, Vec::new());
                }
                return;
            }
            Statement::Class(class) => (Kind::Class, &class.name, &class.members),
            Statement::Interface(class) => (Kind::Interface, &class.name, &class.members),
            Statement::Trait(class) => (Kind::Trait, &class.name, &class.members),
            Statement::Enum(class) => (Kind::Enum, &class.name, &class.members),
            _ => return self.inside(Node::Statement(statement), found),
        };
        let mut children = Vec::new();
        for member in members {
            self.member(member, &mut children);
        }
        let whole = self.documented(whole, &[]);
        self.add(found, kind, named(name), whole, children);
    }

    fn member(&self, member: &ClassLikeMember, found: &mut Vec<Item>) {
        let whole = TextRange::of(member);
        match member {
            ClassLikeMember::TraitUse(_) => {}
            ClassLikeMember::Constant(constant) => {
                let whole = self.documented(whole, constant.attribute_lists.as_slice());
                let items = constant.items.iter();
                let items = items.map(|item| (named(&item.name), TextRange::of(item)));
                self.list(found, Kind::Constant, whole, items.collect());
            }
            ClassLikeMember::EnumCase(case) => {
                let whole = self.documented(whole, &[]);
                self.add(found, Kind::Case, named(case.item.name()), whole, vec![]);
            }
            ClassLikeMember::Property(property) => {
                let whole = self.documented(whole, &[]);
                let items = match property {
                    Property::Plain(property) => property.items.as_slice(),
                    Property::Hooked(property) => std::slice::from_ref(&property.item),
                };
                let items = items.iter().map(|item| {
                    let variable = item.variable();
                    let name = (text(variable.name), TextRange::of(variable));
                    (name, TextRange::of(item))
                });
                self.list(found, Kind::Property, whole, items.collect());
            }
            ClassLikeMember::Method(method) => self.method(method, whole, found),
        }
    }

    fn method(&self, method: &Method, whole: TextRange, found: &mut Vec<Item>) {
        let mut children = Vec::new();
        self.inside(Node::MethodBody(&method.body), &mut children);
        let name = named(&method.name);
        let kind = Kind::of_method(&name.0);
        self.add(found, kind, name, self.documented(whole, &[]), children);
        // コンストラクターの引数で宣言したプロパティは、クラスのもの。
        let parameters = method.parameter_list.parameters.iter();
        for parameter in parameters.filter(|parameter| parameter.is_promoted_property()) {
            let variable = &parameter.variable;
            let name = (text(variable.name), TextRange::of(variable));
            let whole = self.documented(TextRange::of(parameter), &[]);
            self.add(found, Kind::Property, name, whole, Vec::new());
        }
    }

    /// `const A = 1, B = 2;` のように、1 つの文に並べた宣言。2 つ以上あれば、それぞれの範囲は自分の分だけ。
    fn list(
        &self,
        found: &mut Vec<Item>,
        kind: Kind,
        whole: TextRange,
        items: Vec<((String, TextRange), TextRange)>,
    ) {
        let is_alone = items.len() == 1;
        for (name, own) in items {
            let range = if is_alone { whole } else { own };
            self.add(found, kind, name, range, Vec::new());
        }
    }

    fn add(
        &self,
        found: &mut Vec<Item>,
        kind: Kind,
        (name, name_range): (String, TextRange),
        whole: TextRange,
        children: Vec<Item>,
    ) {
        if name.trim_start_matches('$').trim().is_empty() {
            return found.extend(children);
        }
        // 書きかけの宣言は、次の字句の手前までのことがある。後ろの空白は除く。
        let written = &self.source[name_range.end as usize..whole.end.max(name_range.end) as usize];
        let range = TextRange {
            start: whole.start.min(name_range.start),
            end: TextRange::at(name_range.end as usize, written.trim_ascii_end().len()).end,
        };
        found.push(Item {
            name,
            kind,
            range,
            name_range,
            children,
        });
    }

    /// `range` に、構文木の範囲に入らない属性と、すぐ前の docblock を加えたもの。
    fn documented(&self, range: TextRange, attributes: &[AttributeList]) -> TextRange {
        let attribute = attributes.first().map(|list| list.span().start.offset);
        let start = attribute.map_or(range.start, |attribute| attribute.min(range.start));
        let docblock = get_docblock_before_position(self.trivia, start);
        TextRange {
            start: docblock.map_or(start, |docblock| docblock.span.start.offset),
            ..range
        }
    }
}

fn named(name: &LocalIdentifier) -> (String, TextRange) {
    (text(name.value), TextRange::of(name))
}
