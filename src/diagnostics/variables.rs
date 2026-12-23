//! どこでも値を入れていない変数。構文だけから決める。
//!
//! 順番は見ない。関数の中のどこかで値を入れるか、入れるかもしれなければ、誤りとしない。Phpactor は推論した
//! 変数の表にないものをすべて挙げるので、`include` や参照渡しで入る変数も誤りにする。

use foldhash::{HashMap, HashSet};
use mago_syntax::cst::{
    Argument, ArrayElement, BinaryOperator, Construct, DirectVariable, Expression, Node, Program,
    UnaryPrefixOperator, Variable,
};

use crate::index::is_word_byte;
use crate::infer::SUPERGLOBALS;
use crate::names::variable_name;
use crate::parse::TextRange;

/// 値の入っていない変数を読む所の、`$` を含む範囲。位置の順。
///
/// `by_value` は、値で渡すと分かっている引数の始まり。ほかの引数は、参照で渡して値が入るかもしれないとする。
pub(super) fn undefined(program: &Program, by_value: &HashSet<u32>) -> Vec<TextRange> {
    let mut reader = Reader {
        program,
        by_value,
        scopes: vec![Scope::default()],
        found: Vec::new(),
    };
    // 関数の外の変数は、ほかのファイルが入れていることがあるので、調べない。
    Node::Program(program).visit_children(|child| reader.visit(child));
    reader.found.sort_unstable();
    reader.found
}

/// 1 つの関数の中の変数。
#[derive(Default)]
struct Scope {
    /// 変数の名前（`$` は付けない）から、読む所。
    read: HashMap<String, Vec<TextRange>>,
    /// 値を入れるか、値がないかもしれないと分かって使っている変数。
    defined: HashSet<String>,
    /// `include` や `$$name` などで、名前の分からない変数ができる。
    has_unknown_names: bool,
}

struct Reader<'a> {
    program: &'a Program<'a>,
    by_value: &'a HashSet<u32>,
    /// 囲んでいる関数。先頭は関数の外。
    scopes: Vec<Scope>,
    found: Vec<TextRange>,
}

impl<'a> Reader<'a> {
    fn scope(&mut self) -> &mut Scope {
        self.scopes.last_mut().expect("関数の外の範囲は閉じない")
    }

    fn define(&mut self, variable: &DirectVariable) {
        self.scope().defined.insert(variable_name(variable));
    }

    fn read(&mut self, variable: &DirectVariable) {
        let reads = self.scope().read.entry(variable_name(variable));
        reads.or_default().push(TextRange::of(variable));
    }

    /// `node` の中の変数すべてに、値が入るかもしれないとする。
    fn define_all(&mut self, node: Node<'a, 'a>) {
        if let Node::DirectVariable(variable) = node {
            self.define(variable);
        }
        node.visit_children(|child| self.define_all(child));
    }

    fn children(&mut self, node: Node<'a, 'a>) {
        node.visit_children(|child| self.visit(child));
    }

    fn visit(&mut self, node: Node<'a, 'a>) {
        match node {
            Node::Function(_) | Node::Method(_) | Node::PropertyHook(_) => {
                let mut scope = Scope::default();
                if matches!(node, Node::PropertyHook(_)) {
                    // `set` に引数を書かなければ、`$value` で受け取る。
                    scope.defined.insert("value".into());
                }
                self.function(node, scope);
            }
            Node::Closure(closure) => {
                let mut scope = Scope::default();
                for used in closure.use_clause.iter().flat_map(|c| c.variables.iter()) {
                    scope.defined.insert(variable_name(&used.variable));
                    if used.ampersand.is_some() {
                        self.define(&used.variable);
                    } else {
                        self.read(&used.variable);
                    }
                }
                self.function(node, scope);
            }
            // `use` の変数は、外側で読んだものとして入れてある。
            Node::ClosureUseClause(_) => {}
            Node::ArrowFunction(_) => {
                self.scopes.push(Scope::default());
                self.children(node);
                let inner = self.scopes.pop().unwrap_or_default();
                let outer = self.scope();
                outer.has_unknown_names |= inner.has_unknown_names;
                for (name, ranges) in inner.read {
                    if !inner.defined.contains(&name) {
                        outer.read.entry(name).or_default().extend(ranges);
                    }
                }
            }
            Node::DirectVariable(variable) => self.read(variable),
            Node::IndirectVariable(_) | Node::NestedVariable(_) => {
                self.scope().has_unknown_names = true;
                self.children(node);
            }
            Node::FunctionLikeParameter(parameter) => {
                self.define(&parameter.variable);
                if let Some(default) = &parameter.default_value {
                    self.visit(Node::Expression(default.value));
                }
                parameter
                    .hooks
                    .iter()
                    .for_each(|hooks| self.visit(Node::PropertyHookList(hooks)));
            }
            // プロパティの名前は、変数ではない。
            Node::PropertyAbstractItem(_) => {}
            Node::PropertyConcreteItem(item) => self.visit(Node::Expression(item.value)),
            Node::StaticPropertyAccess(access)
                if matches!(access.property, Variable::Direct(_)) =>
            {
                self.visit(Node::Expression(access.class));
            }
            Node::Assignment(assignment) => {
                self.target(assignment.lhs);
                self.visit(Node::Expression(assignment.rhs));
            }
            Node::ForeachTarget(target) => {
                target.key().into_iter().for_each(|key| self.target(key));
                self.target(target.value());
            }
            Node::TryCatchClause(clause) => {
                clause.variable.iter().for_each(|v| self.define(v));
                self.visit(Node::Block(&clause.block));
            }
            Node::UnaryPostfix(unary) => self.target(unary.operand),
            Node::UnaryPrefix(unary) => match unary.operator {
                UnaryPrefixOperator::Reference(_)
                | UnaryPrefixOperator::PreIncrement(_)
                | UnaryPrefixOperator::PreDecrement(_) => self.target(unary.operand),
                // 警告を消しているので、値がなくてもよい。
                UnaryPrefixOperator::ErrorControl(_) => {
                    self.define_all(Node::Expression(unary.operand));
                    self.children(node);
                }
                _ => self.children(node),
            },
            Node::Binary(binary) => {
                if matches!(binary.operator, BinaryOperator::NullCoalesce(_)) {
                    self.define_all(Node::Expression(binary.lhs));
                }
                self.children(node);
            }
            Node::Static(_)
            | Node::Global(_)
            | Node::Unset(_)
            | Node::IssetConstruct(_)
            | Node::EmptyConstruct(_)
            | Node::PartialArgument(_) => {
                self.define_all(node);
                self.children(node);
            }
            Node::Construct(
                Construct::Eval(_)
                | Construct::Include(_)
                | Construct::IncludeOnce(_)
                | Construct::Require(_)
                | Construct::RequireOnce(_),
            ) => {
                self.scope().has_unknown_names = true;
                self.children(node);
            }
            Node::FunctionCall(call) => {
                if let Expression::Identifier(name) = call.function
                    && name.last_segment().eq_ignore_ascii_case(b"extract")
                {
                    self.scope().has_unknown_names = true;
                }
                self.children(node);
            }
            Node::Argument(argument) => self.argument(argument),
            _ => self.children(node),
        }
    }

    fn argument(&mut self, argument: &'a Argument<'a>) {
        let value = argument.value();
        if self.by_value.contains(&TextRange::of(value).start) {
            self.visit(Node::Expression(value));
        } else {
            self.target(value);
        }
    }

    /// 値を入れる式。
    fn target(&mut self, target: &'a Expression<'a>) {
        match target {
            Expression::Variable(Variable::Direct(variable)) => self.define(variable),
            Expression::Parenthesized(inner) => self.target(inner.expression),
            Expression::ArrayAccess(access) => {
                self.target(access.array);
                self.visit(Node::Expression(access.index));
            }
            Expression::ArrayAppend(append) => self.target(append.array),
            Expression::Array(array) => self.targets(array.elements.iter()),
            Expression::List(list) => self.targets(list.elements.iter()),
            _ => self.visit(Node::Expression(target)),
        }
    }

    fn targets(&mut self, elements: impl Iterator<Item = &'a ArrayElement<'a>>) {
        for element in elements {
            if let ArrayElement::KeyValue(element) = element {
                self.visit(Node::Expression(element.key));
            }
            if let Some(value) = element.get_value() {
                self.target(value);
            }
        }
    }

    fn function(&mut self, node: Node<'a, 'a>, scope: Scope) {
        self.scopes.push(scope);
        self.children(node);
        let scope = self.scopes.pop().unwrap_or_default();
        if scope.has_unknown_names {
            return;
        }
        let around = TextRange::of(&node);
        for (name, ranges) in scope.read {
            let is_known = scope.defined.contains(&name)
                || name == "this"
                || SUPERGLOBALS.contains(&name.as_str())
                || PREDEFINED.contains(&name.as_str());
            if !is_known && !self.is_documented(around, &name) {
                self.found.extend(ranges);
            }
        }
    }

    /// `around` の中の docblock に、`$name` と書いてあるか。ほかで入れた値の型を `@var` で伝えることがある。
    fn is_documented(&self, around: TextRange, name: &str) -> bool {
        let trivia = self.program.trivia.iter();
        let mut inside = trivia.filter(|trivia| {
            let range = TextRange::of(*trivia);
            trivia.kind.is_docblock() && around.start <= range.start && range.end <= around.end
        });
        inside.any(|docblock| {
            let mut parts = docblock.value.split(|byte| *byte == b'$').skip(1);
            parts.any(|part| {
                let rest = part.strip_prefix(name.as_bytes());
                rest.is_some_and(|rest| rest.first().is_none_or(|byte| !is_word_byte(*byte)))
            })
        })
    }
}

/// PHP が値を入れる、スーパーグローバルでない変数。
const PREDEFINED: [&str; 2] = ["http_response_header", "php_errormsg"];
