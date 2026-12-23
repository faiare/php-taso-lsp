//! 型の推論。
//!
//! 文を前から 1 回だけ評価し、変数の型を [`Env`] に持つ。分岐とループの後は、通りうる経路の型を
//! 合わせる。途中までの結果は使い回さない。

mod array;
mod callable;
mod class_names;
mod deferred;
mod expression;
mod member;
mod observer;
mod operator;
mod outcome;

use std::collections::HashMap;
use std::sync::Arc;

use mago_syntax::cst::{
    Block, ClassLikeMember, DeclareBody, DirectVariable, EnumCaseItem, ForBody, ForeachBody,
    ForeachTarget, Function, FunctionLikeParameterList, IfBody, MethodBody, Program, Property,
    PropertyHookBody, PropertyHookConcreteBody, PropertyHookList, PropertyItem, Statement,
    StaticItem, SwitchBody, SwitchCase, WhileBody,
};

use crate::hint::{hint_type, parameter_type};
use crate::index::Index;
use crate::names::{NameScope, namespace_body, text, variable_name};
use crate::parse::TextRange;
use crate::types::Type;

use deferred::Deferred;
pub use observer::{Observer, Symbol};
use outcome::Outcome;

/// 変数の名前（`$` は付けない）から型。
///
/// `$this` のプロパティに入れた値の型も、[`property_key`] の名前で持つ。なければ宣言の型。
type Env = HashMap<String, Type>;

const PROPERTY_PREFIX: &str = "this->";

fn property_key(name: &str) -> String {
    format!("{PROPERTY_PREFIX}{name}")
}

/// 1 つの関数の中の変数。
#[derive(Clone, Default)]
struct Scope {
    types: Env,
    /// 最初に値を入れた場所。
    declared: HashMap<String, TextRange>,
    /// 参照（`&`）を通して、ほかの場所で入れられることのある型。
    shared: HashMap<String, Type>,
    /// 外側から参照で受け取った変数に、ここで入れた型。
    written: HashMap<String, Vec<Type>>,
    /// `extract` や `include` などで、名前の分からない変数ができていることがある。
    has_unknown_names: bool,
}

impl Scope {
    /// ほかの場所で `type` の値を入れられることがある、とする。
    fn share(&mut self, name: &str, r#type: Type) {
        if let Some(written) = self.written.get_mut(name) {
            written.push(r#type.clone());
        }
        let before = self.shared.remove(name);
        self.shared.insert(
            name.into(),
            Type::known_union(before.into_iter().chain([r#type])),
        );
    }

    fn forget_properties(&mut self) {
        self.types
            .retain(|name, _| !name.starts_with(PROPERTY_PREFIX));
    }

    /// 変数の値の型。
    fn value(&self, name: &str) -> Type {
        let r#type = self.types.get(name).cloned().unwrap_or(Type::Missing);
        match self.shared.get(name) {
            Some(shared) => Type::known_union([r#type, shared.clone()]),
            None => r#type,
        }
    }

    /// 外側の変数を引き継ぐ。
    fn keep(&mut self, name: &str, outer: &Self) {
        if let Some(r#type) = outer.types.get(name) {
            self.types.insert(name.into(), r#type.clone());
        }
        if let Some(declared) = outer.declared.get(name) {
            self.declared.insert(name.into(), *declared);
        }
    }
}

/// ファイルを評価し、分かったことを `observer` に知らせる。
///
/// `index` には、このファイルの宣言も入れておく。
pub fn analyze(program: &Program, index: &Index, observer: &mut dyn Observer) {
    class_names::visit(program, index, observer);
    let deferred = Deferred::new(program);
    let mut analyzer = Analyzer {
        index,
        observer,
        deferred: &deferred,
        names: Arc::default(),
        class: None,
        scope: Scope::default(),
        loops: 0,
        outcome: Outcome::default(),
    };
    analyzer.statements(program.statements.as_slice());
}

struct Analyzer<'a> {
    index: &'a Index,
    observer: &'a mut dyn Observer,
    deferred: &'a Deferred<'a>,
    names: Arc<NameScope>,
    /// 評価しているクラス。
    class: Option<String>,
    scope: Scope,
    /// 囲んでいるループの数。
    loops: usize,
    /// 評価している関数が返すもの。
    outcome: Outcome,
}

/// 文の後に、続きが実行されるか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Next,
    Leaves,
}

/// 2 つの経路のどちらかを通った後の変数。
fn join(mut left: Env, right: Env) -> Env {
    // 片方でだけ入れたプロパティは、もう片方では宣言の型のまま。
    left.retain(|name, _| !name.starts_with(PROPERTY_PREFIX) || right.contains_key(name));
    for (name, r#type) in right {
        match left.remove(&name) {
            None if name.starts_with(PROPERTY_PREFIX) => {}
            Some(before) if before != r#type => {
                // 片方の経路で分からなければ、もう片方の型だけとは言えない。
                left.insert(name, Type::known_union([before, r#type]));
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
                let outer = std::mem::replace(&mut self.names, NameScope::of(namespace).into());
                self.statements(namespace_body(namespace));
                self.names = outer;
            }
            Statement::Use(r#use) => Arc::make_mut(&mut self.names).import(r#use),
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
                let value = r#return.value.map(|value| self.expression(value));
                self.outcome.returned(value.unwrap_or(Type::Void));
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
                self.finish_references(foreach.expression, &foreach.target, &iterated);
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
                let before = self.scope.types.clone();
                let mut flow = self.statements(r#try.block.statements.as_slice());
                // 例外は、ブロックのどこからでも投げられうる。
                let thrown = join(before, self.scope.types.clone());
                for clause in &r#try.catch_clauses {
                    let after = std::mem::replace(&mut self.scope.types, thrown.clone());
                    if let Some(variable) = &clause.variable {
                        let caught = hint_type(&clause.hint, &self.names);
                        self.declare(variable, caught);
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
                    self.scope
                        .types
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
        let before = self.scope.types.clone();
        self.loops += 1;
        body(self);
        self.loops -= 1;
        self.scope.types = join(before, std::mem::take(&mut self.scope.types));
    }

    /// いまの経路に、もう 1 つの経路（`other`）を合わせる。続きのない経路は含めない。
    fn merge(&mut self, other: Env, other_flow: Flow, flow: Flow) -> Flow {
        match (other_flow, flow) {
            (Flow::Next, Flow::Next) => {
                self.scope.types = join(other, std::mem::take(&mut self.scope.types));
                Flow::Next
            }
            (Flow::Next, Flow::Leaves) => {
                self.scope.types = other;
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
        let mut skipped = std::mem::take(&mut self.scope.types);
        let mut joined: Option<Env> = None;
        for (condition, statements) in branches {
            self.scope.types = skipped;
            if let Some(condition) = condition {
                self.expression(condition);
            }
            skipped = self.scope.types.clone();
            if self.statements(statements) == Flow::Next {
                let after = std::mem::take(&mut self.scope.types);
                joined = Some(match joined {
                    Some(joined) => join(joined, after),
                    None => after,
                });
            }
        }
        match (joined, has_else) {
            (Some(joined), true) => self.scope.types = joined,
            (Some(joined), false) => self.scope.types = join(skipped, joined),
            (None, false) => self.scope.types = skipped,
            (None, true) => {
                self.scope.types = skipped;
                return Flow::Leaves;
            }
        }
        Flow::Next
    }

    fn switch(&mut self, cases: &[SwitchCase]) {
        let before = self.scope.types.clone();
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
                after = join(after, self.scope.types.clone());
                // `break` がなければ、次の `case` に続く。
                self.scope.types = join(before.clone(), std::mem::take(&mut self.scope.types));
            } else {
                self.scope.types = before.clone();
            }
        }
        self.scope.types = after;
    }

    fn function(&mut self, function: &Function) {
        self.isolated(Scope::default(), |this| {
            this.parameters(&function.parameter_list);
            this.body(&function.body);
        });
    }

    fn class_like(&mut self, name: &str, members: &[ClassLikeMember]) {
        let name = self.names.qualify(name);
        let outer = self.class.replace(name);
        for member in members {
            match member {
                ClassLikeMember::Method(method) => {
                    let is_static = method
                        .modifiers
                        .iter()
                        .any(mago_syntax::cst::Modifier::is_static);
                    let scope = if is_static {
                        Scope::default()
                    } else {
                        self.instance_scope()
                    };
                    self.isolated(scope, |this| {
                        this.parameters(&method.parameter_list);
                        if let MethodBody::Concrete(body) = &method.body {
                            this.body(body);
                        }
                    });
                }
                ClassLikeMember::Property(Property::Plain(property)) => {
                    for item in &property.items {
                        self.property_default(item);
                    }
                }
                ClassLikeMember::Property(Property::Hooked(property)) => {
                    self.property_default(&property.item);
                    self.hooks(&property.hook_list);
                }
                ClassLikeMember::Constant(constant) => {
                    for item in &constant.items {
                        self.expression(item.value);
                    }
                }
                ClassLikeMember::EnumCase(case) => {
                    if let EnumCaseItem::Backed(item) = &case.item {
                        self.expression(item.value);
                    }
                }
                ClassLikeMember::TraitUse(_) => {}
            }
        }
        self.class = outer;
    }

    fn property_default(&mut self, item: &PropertyItem) {
        if let PropertyItem::Concrete(item) = item {
            self.expression(item.value);
        }
    }

    fn hooks(&mut self, list: &PropertyHookList) {
        for hook in &list.hooks {
            let PropertyHookBody::Concrete(body) = &hook.body else {
                continue;
            };
            self.isolated(self.instance_scope(), |this| {
                if let Some(parameters) = &hook.parameter_list {
                    this.parameters(parameters);
                }
                match body {
                    PropertyHookConcreteBody::Block(block) => {
                        this.statements(block.statements.as_slice());
                    }
                    PropertyHookConcreteBody::Expression(body) => {
                        this.expression(body.expression);
                    }
                }
            });
        }
    }

    /// `$this` だけがある範囲。
    fn instance_scope(&self) -> Scope {
        let mut scope = Scope::default();
        scope.types.insert("this".into(), self.this_class());
        scope
    }

    /// 別の変数の範囲で評価する。
    fn isolated<T>(&mut self, scope: Scope, evaluate: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.scope, scope);
        let loops = std::mem::take(&mut self.loops);
        let outcome = std::mem::take(&mut self.outcome);
        let result = evaluate(self);
        self.outcome = outcome;
        self.loops = loops;
        self.scope = outer;
        result
    }

    /// 関数の中身を評価して、返すものの型を求める。
    fn body(&mut self, body: &Block) -> Type {
        let statements = body.statements.as_slice();
        let flow = self.statements(statements);
        let returned = std::mem::take(&mut self.outcome).r#type(flow, statements);
        self.observer.returned(TextRange::of(body), &returned);
        returned
    }

    /// 引数の型。可変長の引数では、1 つずつの型。
    fn parameters(&mut self, list: &FunctionLikeParameterList) -> Vec<Type> {
        let mut types = Vec::new();
        for parameter in &list.parameters {
            if let Some(default) = &parameter.default_value {
                self.expression(default.value);
            }
            let class = self.this_class();
            let r#type = parameter_type(parameter, &self.names).bind(&class, &class);
            types.push(r#type.clone());
            let r#type = if parameter.ellipsis.is_some() {
                Type::array_of(r#type)
            } else {
                r#type
            };
            // 引数は、外側の同じ名前の変数（アロー関数）とは別のもの。
            self.scope
                .declared
                .remove(&variable_name(&parameter.variable));
            self.declare(&parameter.variable, r#type);
            if let Some(hooks) = &parameter.hooks {
                self.hooks(hooks);
            }
        }
        types
    }

    /// 変数に値を入れる。
    fn declare(&mut self, variable: &DirectVariable, r#type: Type) {
        let name = variable_name(variable);
        let range = TextRange::of(variable);
        let declared = *self.scope.declared.entry(name.clone()).or_insert(range);
        self.observer.expression(range, &r#type);
        self.observer
            .reference(range, Some(&Symbol::Variable(declared)));
        if let Some(written) = self.scope.written.get_mut(&name) {
            written.push(r#type.clone());
        }
        self.scope.types.insert(name, r#type);
    }
}
