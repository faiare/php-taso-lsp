//! 型の推論。
//!
//! 文を前から 1 回だけ評価し、変数の型を [`Env`] に持つ。分岐とループの後は、通りうる経路の型を
//! 合わせる。途中までの結果は使い回さない。

mod expression;

use std::collections::HashMap;

use mago_span::{HasSpan, Span};
use mago_syntax::cst::{
    ClassLikeMember, DeclareBody, DirectVariable, ForBody, ForeachBody, ForeachTarget, Function,
    FunctionLikeParameterList, FunctionLikeReturnTypeHint, Hint, IfBody, MethodBody, Namespace,
    NamespaceBody, Program, Statement, StaticItem, SwitchBody, SwitchCase, WhileBody,
};

use crate::names::{NameScope, text};
use crate::types::Type;

/// 変数の名前（`$` は付けない）から型。
type Env = HashMap<String, Type>;

/// 評価した関数の呼び出し。
#[derive(Debug)]
pub struct FunctionCallSite<'a> {
    /// 書かれたとおりの名前（先頭の `\` は除く）。
    pub name: &'a str,
    pub span: Span,
    pub arguments: &'a [Type],
}

/// ファイルを評価し、関数の呼び出しごとに `on_call` を呼ぶ。
pub fn analyze(program: &Program, on_call: &mut dyn FnMut(&FunctionCallSite)) {
    let mut functions = HashMap::new();
    let mut classes = HashMap::new();
    collect(
        program.statements.as_slice(),
        &mut NameScope::default(),
        &mut functions,
        &mut classes,
    );
    let mut analyzer = Analyzer {
        names: NameScope::default(),
        functions,
        classes,
        class: None,
        env: Env::new(),
        loops: 0,
        on_call,
    };
    analyzer.statements(program.statements.as_slice());
}

struct Analyzer<'c> {
    names: NameScope,
    /// 小文字にした完全な名前から、戻り値の型。
    functions: HashMap<String, Type>,
    /// 小文字にした完全な名前から、宣言どおりの名前。
    classes: HashMap<String, String>,
    /// 評価しているクラス。
    class: Option<String>,
    env: Env,
    /// 囲んでいるループの数。
    loops: usize,
    on_call: &'c mut dyn FnMut(&FunctionCallSite),
}

/// 文の後に、続きが実行されるか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Next,
    Leaves,
}

fn collect(
    statements: &[Statement],
    names: &mut NameScope,
    functions: &mut HashMap<String, Type>,
    classes: &mut HashMap<String, String>,
) {
    for statement in statements {
        let class = match statement {
            Statement::Namespace(namespace) => {
                collect(body(namespace), &mut scope(namespace), functions, classes);
                continue;
            }
            Statement::Use(r#use) => {
                names.import(r#use);
                continue;
            }
            Statement::Block(block) => {
                collect(block.statements.as_slice(), names, functions, classes);
                continue;
            }
            Statement::If(r#if) => {
                if let IfBody::Statement(body) = &r#if.body {
                    collect(
                        std::slice::from_ref(body.statement),
                        names,
                        functions,
                        classes,
                    );
                }
                continue;
            }
            Statement::Function(function) => {
                let returned = return_type(function.return_type_hint.as_ref(), names, None);
                let name = names.qualify(&text(function.name.value));
                functions.insert(name.to_lowercase(), returned);
                continue;
            }
            Statement::Class(class) => &class.name,
            Statement::Interface(class) => &class.name,
            Statement::Trait(class) => &class.name,
            Statement::Enum(class) => &class.name,
            _ => continue,
        };
        let name = names.qualify(&text(class.value));
        classes.insert(name.to_lowercase(), name);
    }
}

fn scope(namespace: &Namespace) -> NameScope {
    NameScope::new(
        namespace
            .name
            .as_ref()
            .map(crate::names::written)
            .unwrap_or_default(),
    )
}

fn body<'a>(namespace: &'a Namespace<'a>) -> &'a [Statement<'a>] {
    match &namespace.body {
        NamespaceBody::Implicit(body) => body.statements.as_slice(),
        NamespaceBody::BraceDelimited(block) => block.statements.as_slice(),
    }
}

fn return_type(
    hint: Option<&FunctionLikeReturnTypeHint>,
    names: &NameScope,
    class: Option<&str>,
) -> Type {
    hint.map_or(Type::Missing, |hint| hint_type(&hint.hint, names, class))
}

/// 宣言に書かれた型。
fn hint_type(hint: &Hint, names: &NameScope, class: Option<&str>) -> Type {
    let of = |hint: &Hint| hint_type(hint, names, class);
    match hint {
        Hint::Identifier(name) => Type::class(&names.class(name)),
        Hint::Parenthesized(inner) => of(inner.hint),
        Hint::Nullable(inner) => Type::Nullable(Box::new(of(inner.hint))),
        Hint::Union(hint) => Type::union([of(hint.left), of(hint.right)]).reduce(),
        Hint::Intersection(hint) => Type::intersection([of(hint.left), of(hint.right)]).reduce(),
        Hint::Null(_) => Type::Null,
        Hint::True(_) => Type::BoolLiteral(true),
        Hint::False(_) => Type::BoolLiteral(false),
        Hint::Array(_) => Type::array_of(Type::Missing),
        Hint::Callable(_) => Type::Callable,
        Hint::Static(_) | Hint::Self_(_) => class.map_or(Type::Missing, Type::class),
        // 親クラスは、クラスの索引ができるまで分からない。
        Hint::Parent(_) => Type::Missing,
        Hint::Void(_) => Type::Void,
        Hint::Never(_) => Type::Never,
        Hint::Float(_) => Type::Float,
        Hint::Bool(_) => Type::Bool,
        Hint::Integer(_) => Type::Int,
        Hint::String(_) => Type::String,
        Hint::Object(_) => Type::Object,
        Hint::Mixed(_) => Type::Mixed,
        Hint::Iterable(_) => Type::Iterable,
    }
}

fn variable_name(variable: &DirectVariable) -> String {
    text(variable.name.strip_prefix(b"$").unwrap_or(variable.name))
}

/// 2 つの経路のどちらかを通った後の変数。
fn join(mut left: Env, right: Env) -> Env {
    for (name, r#type) in right {
        match left.remove(&name) {
            Some(before) if before != r#type => {
                left.insert(name, Type::join([before, r#type]));
            }
            _ => {
                left.insert(name, r#type);
            }
        }
    }
    left
}

impl Analyzer<'_> {
    fn statements(&mut self, statements: &[Statement]) -> Flow {
        let mut flow = Flow::Next;
        for statement in statements {
            // 届かない文も、編集中のことがあるので評価する。
            if self.statement(statement) == Flow::Leaves {
                flow = Flow::Leaves;
            }
        }
        flow
    }

    fn statement(&mut self, statement: &Statement) -> Flow {
        match statement {
            Statement::Namespace(namespace) => {
                let outer = std::mem::replace(&mut self.names, scope(namespace));
                self.statements(body(namespace));
                self.names = outer;
            }
            Statement::Use(r#use) => self.names.import(r#use),
            Statement::Class(class) => {
                self.class_like(&text(class.name.value), class.members.as_slice());
            }
            Statement::Interface(class) => {
                self.class_like(&text(class.name.value), class.members.as_slice());
            }
            Statement::Trait(class) => {
                self.class_like(&text(class.name.value), class.members.as_slice());
            }
            Statement::Enum(class) => {
                self.class_like(&text(class.name.value), class.members.as_slice());
            }
            Statement::Function(function) => self.function(function),
            Statement::Block(block) => return self.statements(block.statements.as_slice()),
            Statement::Expression(statement) => {
                if self.expression(statement.expression) == Type::Never {
                    return Flow::Leaves;
                }
            }
            Statement::Echo(echo) => {
                for value in &echo.values {
                    self.expression(value);
                }
            }
            Statement::EchoTag(echo) => {
                for value in &echo.values {
                    self.expression(value);
                }
            }
            Statement::Constant(constant) => {
                for item in &constant.items {
                    self.expression(item.value);
                }
            }
            Statement::Return(r#return) => {
                if let Some(value) = r#return.value {
                    self.expression(value);
                }
                return Flow::Leaves;
            }
            Statement::If(r#if) => return self.r#if(&r#if.body, r#if.condition),
            Statement::Foreach(foreach) => {
                let iterated = self.expression(foreach.expression);
                self.repeat(|this| {
                    match &foreach.target {
                        ForeachTarget::Value(target) => {
                            this.assign(target.value, iterated.value_type());
                        }
                        ForeachTarget::KeyValue(target) => {
                            this.assign(target.key, iterated.key_type());
                            this.assign(target.value, iterated.value_type());
                        }
                    }
                    match &foreach.body {
                        ForeachBody::Statement(body) => this.statement(body),
                        ForeachBody::ColonDelimited(body) => {
                            this.statements(body.statements.as_slice())
                        }
                    };
                });
            }
            Statement::For(r#for) => {
                for expression in &r#for.initializations {
                    self.expression(expression);
                }
                self.repeat(|this| {
                    for expression in &r#for.conditions {
                        this.expression(expression);
                    }
                    match &r#for.body {
                        ForBody::Statement(body) => this.statement(body),
                        ForBody::ColonDelimited(body) => {
                            this.statements(body.statements.as_slice())
                        }
                    };
                    for expression in &r#for.increments {
                        this.expression(expression);
                    }
                });
            }
            Statement::While(r#while) => self.repeat(|this| {
                this.expression(r#while.condition);
                match &r#while.body {
                    WhileBody::Statement(body) => this.statement(body),
                    WhileBody::ColonDelimited(body) => this.statements(body.statements.as_slice()),
                };
            }),
            Statement::DoWhile(r#do) => {
                self.loops += 1;
                self.statement(r#do.statement);
                self.expression(r#do.condition);
                self.loops -= 1;
            }
            Statement::Switch(switch) => {
                self.expression(switch.expression);
                let cases = match &switch.body {
                    SwitchBody::BraceDelimited(body) => body.cases.as_slice(),
                    SwitchBody::ColonDelimited(body) => body.cases.as_slice(),
                };
                self.switch(cases);
            }
            Statement::Try(r#try) => {
                let before = self.env.clone();
                let mut flow = self.statements(r#try.block.statements.as_slice());
                // 例外は、ブロックのどこからでも投げられうる。
                let thrown = join(before, self.env.clone());
                for clause in &r#try.catch_clauses {
                    let after = std::mem::replace(&mut self.env, thrown.clone());
                    if let Some(variable) = &clause.variable {
                        let caught = hint_type(&clause.hint, &self.names, self.class.as_deref());
                        self.env.insert(variable_name(variable), caught);
                    }
                    let caught = self.statements(clause.block.statements.as_slice());
                    flow = self.merge(after, flow, caught);
                }
                if let Some(clause) = &r#try.finally_clause
                    && self.statements(clause.block.statements.as_slice()) == Flow::Leaves
                {
                    return Flow::Leaves;
                }
                return flow;
            }
            Statement::Global(global) => {
                for variable in &global.variables {
                    self.assign_variable(variable, Type::Missing);
                }
            }
            Statement::Static(r#static) => {
                for item in &r#static.items {
                    let (variable, initial) = match item {
                        StaticItem::Abstract(item) => (&item.variable, Type::Null),
                        StaticItem::Concrete(item) => (&item.variable, self.expression(item.value)),
                    };
                    // 前の呼び出しで変わっていることがあるので、初期値そのものとはみなさない。
                    self.env
                        .insert(variable_name(variable), initial.generalize());
                }
            }
            Statement::Unset(unset) => {
                for value in &unset.values {
                    self.unset(value);
                }
            }
            Statement::Declare(declare) => match &declare.body {
                DeclareBody::Statement(body) => return self.statement(body),
                DeclareBody::ColonDelimited(body) => {
                    return self.statements(body.statements.as_slice());
                }
            },
            // `break` と `continue` の後の変数は、ループの前後を合わせるときに含める。
            Statement::Break(_) | Statement::Continue(_) | Statement::Goto(_) => {}
            Statement::HaltCompiler(_) => return Flow::Leaves,
            _ => {}
        }
        Flow::Next
    }

    /// 0 回以上くり返す。
    fn repeat(&mut self, body: impl FnOnce(&mut Self)) {
        let before = self.env.clone();
        self.loops += 1;
        body(self);
        self.loops -= 1;
        self.env = join(before, std::mem::take(&mut self.env));
    }

    /// いまの経路に、もう 1 つの経路（`other`）を合わせる。続きのない経路は含めない。
    fn merge(&mut self, other: Env, other_flow: Flow, flow: Flow) -> Flow {
        match (other_flow, flow) {
            (Flow::Next, Flow::Next) => {
                self.env = join(other, std::mem::take(&mut self.env));
                Flow::Next
            }
            (Flow::Next, Flow::Leaves) => {
                self.env = other;
                Flow::Next
            }
            (Flow::Leaves, flow) => flow,
        }
    }

    fn r#if(&mut self, body: &IfBody, condition: &mago_syntax::cst::Expression) -> Flow {
        use mago_syntax::cst::Expression;
        type Branch<'a> = (Option<&'a Expression<'a>>, &'a [Statement<'a>]);

        let mut branches: Vec<Branch> = Vec::new();
        let has_else = match body {
            IfBody::Statement(body) => {
                branches.push((Some(condition), std::slice::from_ref(body.statement)));
                for clause in &body.else_if_clauses {
                    branches.push((
                        Some(clause.condition),
                        std::slice::from_ref(clause.statement),
                    ));
                }
                if let Some(clause) = &body.else_clause {
                    branches.push((None, std::slice::from_ref(clause.statement)));
                }
                body.else_clause.is_some()
            }
            IfBody::ColonDelimited(body) => {
                branches.push((Some(condition), body.statements.as_slice()));
                for clause in &body.else_if_clauses {
                    branches.push((Some(clause.condition), clause.statements.as_slice()));
                }
                if let Some(clause) = &body.else_clause {
                    branches.push((None, clause.statements.as_slice()));
                }
                body.else_clause.is_some()
            }
        };

        // 条件を順に調べ、どれにも入らなかったときの変数。
        let mut skipped = std::mem::take(&mut self.env);
        let mut joined: Option<Env> = None;
        for (condition, statements) in branches {
            self.env = skipped;
            if let Some(condition) = condition {
                self.expression(condition);
            }
            skipped = self.env.clone();
            if self.statements(statements) == Flow::Next {
                let after = std::mem::take(&mut self.env);
                joined = Some(match joined {
                    Some(joined) => join(joined, after),
                    None => after,
                });
            }
        }
        match (joined, has_else) {
            (Some(joined), true) => self.env = joined,
            (Some(joined), false) => self.env = join(skipped, joined),
            (None, false) => self.env = skipped,
            (None, true) => {
                self.env = skipped;
                return Flow::Leaves;
            }
        }
        Flow::Next
    }

    fn switch(&mut self, cases: &[SwitchCase]) {
        let before = self.env.clone();
        let mut after = before.clone();
        for case in cases {
            let statements = match case {
                SwitchCase::Expression(case) => {
                    self.expression(case.expression);
                    case.statements.as_slice()
                }
                SwitchCase::Default(case) => case.statements.as_slice(),
            };
            let flow = self.statements(statements);
            if flow == Flow::Next {
                after = join(after, self.env.clone());
                // `break` がなければ、次の `case` に続く。
                self.env = join(before.clone(), std::mem::take(&mut self.env));
            } else {
                self.env = before.clone();
            }
        }
        self.env = after;
    }

    fn function(&mut self, function: &Function) {
        let env = self.parameters(&function.parameter_list);
        self.isolated(env, |this| {
            this.statements(function.body.statements.as_slice());
        });
    }

    fn class_like(&mut self, name: &str, members: &[ClassLikeMember]) {
        let name = self.names.qualify(name);
        let outer = self.class.replace(name.clone());
        for member in members {
            let ClassLikeMember::Method(method) = member else {
                continue;
            };
            let MethodBody::Concrete(body) = &method.body else {
                continue;
            };
            let mut env = self.parameters(&method.parameter_list);
            if !method
                .modifiers
                .iter()
                .any(mago_syntax::cst::Modifier::is_static)
            {
                env.insert("this".into(), Type::class(&name));
            }
            self.isolated(env, |this| {
                this.statements(body.statements.as_slice());
            });
        }
        self.class = outer;
    }

    /// 別の変数の範囲で評価する。
    fn isolated(&mut self, env: Env, evaluate: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.env, env);
        let loops = std::mem::take(&mut self.loops);
        evaluate(self);
        self.loops = loops;
        self.env = outer;
    }

    fn parameters(&self, list: &FunctionLikeParameterList) -> Env {
        let class = self.class.as_deref();
        list.parameters
            .iter()
            .map(|parameter| {
                let hint = parameter.hint.as_ref();
                let r#type = hint.map_or(Type::Missing, |hint| hint_type(hint, &self.names, class));
                let r#type = if parameter.ellipsis.is_some() {
                    Type::array_of(r#type)
                } else {
                    r#type
                };
                (variable_name(&parameter.variable), r#type)
            })
            .collect()
    }

    fn call(&mut self, name: &str, span: &impl HasSpan, arguments: &[Type]) {
        (self.on_call)(&FunctionCallSite {
            name,
            span: span.span(),
            arguments,
        });
    }
}
