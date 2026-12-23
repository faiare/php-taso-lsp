//! 型の推論。
//!
//! 文を前から 1 回だけ評価し、変数の型を [`Env`] に持つ。分岐とループの後は、通りうる経路の型を
//! 合わせる。途中までの結果は使い回さない。

mod array;
mod class_names;
mod expression;
mod member;
mod narrow;
mod observer;
mod operator;

use std::collections::HashMap;

use mago_span::HasSpan;
use mago_syntax::comments::docblock::PrecedingDocblocks;
use mago_syntax::cst::{
    ClassLikeMember, DeclareBody, DirectVariable, EnumCaseItem, Expression, ForBody, ForeachBody,
    ForeachTarget, Function, FunctionLikeParameterList, IfBody, Method, MethodBody, Program,
    Property, PropertyHookBody, PropertyHookConcreteBody, PropertyHookList, PropertyItem,
    Statement, StaticItem, SwitchBody, SwitchCase, Trivia, Variable, WhileBody,
};

use crate::docblock::{TagKind, tags};
use crate::documented::{DocScope, LocalNames};
use crate::hint::hint_type;
use crate::index::{self, Index};
use crate::names::{NameScope, namespace_body, text, variable_name};
use crate::parse::TextRange;
use crate::types::Type;

pub use observer::{Observer, Symbol};

/// 変数の名前（`$` は付けない）から型。`$this` のプロパティの、分かっている型も入れる（[`narrow`]）。
type Env = HashMap<String, Type>;

/// 1 つの関数の中の変数。
#[derive(Clone, Default)]
struct Scope {
    types: Env,
    /// 最初に値を入れた場所。
    declared: HashMap<String, TextRange>,
}

impl Scope {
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
    let mut analyzer = Analyzer {
        index,
        observer,
        trivia: program.trivia.as_slice(),
        names: NameScope::default(),
        local: LocalNames::new(),
        documented: Vec::new(),
        class: None,
        scope: Scope::default(),
        loops: 0,
        exits: Vec::new(),
    };
    analyzer.statements(program.statements.as_slice());
}

struct Analyzer<'a> {
    index: &'a Index,
    observer: &'a mut dyn Observer,
    trivia: &'a [Trivia<'a>],
    names: NameScope,
    /// docblock で通じる名前。
    local: LocalNames,
    /// docblock が決めた、次に値を入れる変数の型。
    documented: Vec<(String, Type)>,
    /// 評価しているクラス。
    class: Option<String>,
    scope: Scope,
    /// 囲んでいるループの数。
    loops: usize,
    /// 囲んでいるループと `switch` ごとの、`break` と `continue` で抜けたときの変数。
    exits: Vec<Option<Env>>,
}

/// 文の後に、続きが実行されるか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Next,
    Leaves,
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
        let documented = self.documented_variables(statement);
        // 中の文で値を入れる変数には使わない。
        let outer = std::mem::replace(&mut self.documented, documented);
        let flow = self.evaluate_statement(statement);
        self.documented = outer;
        flow
    }

    /// 文の前の `@var` を読む。変数の型をすぐに変え、値を入れる変数の型を返す。
    fn documented_variables(&mut self, statement: &Statement) -> Vec<(String, Type)> {
        let mut documented = Vec::new();
        let start = statement.span().start.offset;
        for docblock in PrecedingDocblocks::new(self.trivia, start) {
            let text = String::from_utf8_lossy(docblock.value);
            for tag in tags(&text) {
                let TagKind::Var(var) = tag.kind else {
                    continue;
                };
                let target = target(statement);
                let name = match (var.name, &target) {
                    (Some(name), _) => name.to_owned(),
                    (None, Some((name, _))) => name.clone(),
                    (None, None) => continue,
                };
                let scope = DocScope {
                    names: &self.names,
                    local: &self.local,
                };
                let r#type = match var.r#type.map_or(Type::Missing, |t| scope.known(&t)) {
                    Type::Missing => continue,
                    Type::Template(_) => Type::Missing,
                    known => {
                        let class = self.this_class();
                        known.bind(&class, &class)
                    }
                };
                // 代入の右辺にある同じ変数は、まだ前の値。
                let is_assigned =
                    target.is_some_and(|(target, assigned)| assigned && target == name);
                if !is_assigned {
                    self.scope.types.insert(name.clone(), r#type.clone());
                }
                documented.push((name, r#type));
            }
        }
        documented
    }

    /// 変数に入れる値の型。docblock で決めてあれば、そちらを使う。
    fn documented_or(&mut self, name: &str, r#type: Type) -> Type {
        match self.documented.iter().position(|(n, _)| n == name) {
            Some(at) => self.documented.swap_remove(at).1,
            None => r#type,
        }
    }

    fn evaluate_statement(&mut self, statement: &Statement) -> Flow {
        match statement {
            Statement::Namespace(namespace) => {
                let outer = std::mem::replace(&mut self.names, NameScope::of(namespace));
                self.statements(namespace_body(namespace));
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
                self.repeat(&[], |this| {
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
                    }
                });
            }
            Statement::For(r#for) => {
                for expression in &r#for.initializations {
                    self.expression(expression);
                }
                let conditions: Vec<_> = r#for.conditions.iter().copied().collect();
                self.repeat(&conditions, |this| {
                    let flow = match &r#for.body {
                        ForBody::Statement(body) => this.statement(body),
                        ForBody::ColonDelimited(body) => {
                            this.statements(body.statements.as_slice())
                        }
                    };
                    for expression in &r#for.increments {
                        this.expression(expression);
                    }
                    flow
                });
            }
            Statement::While(r#while) => {
                self.repeat(&[r#while.condition], |this| match &r#while.body {
                    WhileBody::Statement(body) => this.statement(body),
                    WhileBody::ColonDelimited(body) => this.statements(body.statements.as_slice()),
                });
            }
            Statement::DoWhile(r#do) => {
                self.forget_properties();
                self.loops += 1;
                self.exits.push(None);
                let flow = self.statement(r#do.statement);
                let left = self.exits.pop().flatten();
                // `continue` の後は、条件を調べる。
                let mut end = left.clone();
                if flow == Flow::Next || end.is_none() {
                    let types = std::mem::take(&mut self.scope.types);
                    self.add_path(&mut end, types);
                }
                self.scope.types = end.unwrap_or_default();
                let (_, outcomes) = self.condition(r#do.condition);
                self.loops -= 1;
                let mut after = left;
                self.add_path(&mut after, outcomes.when_false);
                self.scope.types = after.unwrap_or_default();
            }
            Statement::Switch(switch) => {
                self.expression(switch.expression);
                let cases = match &switch.body {
                    SwitchBody::BraceDelimited(body) => body.cases.as_slice(),
                    SwitchBody::ColonDelimited(body) => body.cases.as_slice(),
                };
                return self.switch(cases);
            }
            Statement::Try(r#try) => {
                let before = self.scope.types.clone();
                let mut flow = self.statements(r#try.block.statements.as_slice());
                // 例外は、ブロックのどこからでも投げられうる。
                let thrown = self.join(before, self.scope.types.clone());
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
                    let name = variable_name(variable);
                    // 前の呼び出しで変わっていることがあるので、初期値そのものとはみなさない。
                    let r#type = self.documented_or(&name, initial.generalize());
                    self.scope.types.insert(name, r#type);
                }
            }
            Statement::Unset(unset) => {
                for value in &unset.values {
                    self.unset(value);
                }
                self.forget_properties();
            }
            Statement::Declare(declare) => match &declare.body {
                DeclareBody::Statement(body) => return self.statement(body),
                DeclareBody::ColonDelimited(body) => {
                    return self.statements(body.statements.as_slice());
                }
            },
            Statement::Break(r#break) => return self.exit(r#break.level),
            Statement::Continue(r#continue) => return self.exit(r#continue.level),
            Statement::HaltCompiler(_) => return Flow::Leaves,
            _ => {}
        }
        Flow::Next
    }

    /// `conditions` の最後が真の間、0 回以上くり返す。
    fn repeat(&mut self, conditions: &[&Expression], body: impl FnOnce(&mut Self) -> Flow) {
        // 前の回に変わっていることがある。
        self.forget_properties();
        let before = self.scope.types.clone();
        self.loops += 1;
        self.exits.push(None);
        let mut after = match conditions.split_last() {
            Some((last, others)) => {
                for condition in others {
                    self.expression(condition);
                }
                let (_, outcomes) = self.condition(last);
                self.scope.types = outcomes.when_true;
                Some(outcomes.when_false)
            }
            None => Some(before.clone()),
        };
        if body(self) == Flow::Next {
            let end = std::mem::take(&mut self.scope.types);
            self.add_path(&mut after, end);
        }
        if let Some(left) = self.exits.pop().flatten() {
            self.add_path(&mut after, left);
        }
        self.loops -= 1;
        self.scope.types = after.unwrap_or_default();
        self.settle(&before);
    }

    /// `break` か `continue` で、囲んでいるループか `switch` を抜ける。
    fn exit(&mut self, level: Option<&Expression>) -> Flow {
        let level = match level.map(|level| self.expression(level)) {
            Some(Type::IntLiteral { value, .. }) => usize::try_from(value).unwrap_or(1).max(1),
            _ => 1,
        };
        if let Some(position) = self.exits.len().checked_sub(level) {
            let mut left = self.exits[position].take();
            self.add_path(&mut left, self.scope.types.clone());
            self.exits[position] = left;
        }
        Flow::Leaves
    }

    /// 続きに合わさる経路を加える。
    fn add_path(&self, paths: &mut Option<Env>, path: Env) {
        *paths = Some(match paths.take() {
            Some(paths) => self.join(paths, path),
            None => path,
        });
    }

    /// いまの経路に、もう 1 つの経路（`other`）を合わせる。続きのない経路は含めない。
    fn merge(&mut self, other: Env, other_flow: Flow, flow: Flow) -> Flow {
        match (other_flow, flow) {
            (Flow::Next, Flow::Next) => {
                let types = std::mem::take(&mut self.scope.types);
                self.scope.types = self.join(other, types);
                Flow::Next
            }
            (Flow::Next, Flow::Leaves) => {
                self.scope.types = other;
                Flow::Next
            }
            (Flow::Leaves, flow) => flow,
        }
    }

    fn r#if(&mut self, body: &IfBody, condition: &Expression) -> Flow {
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

        let before = self.scope.types.clone();
        let mut after = None;
        let mut paths = usize::from(!has_else);
        for (condition, statements) in branches {
            // 条件を順に調べ、ここまでのどれにも入らなかったときの変数。
            let skipped = condition.map(|condition| {
                let (_, outcomes) = self.condition(condition);
                self.scope.types = outcomes.when_true;
                outcomes.when_false
            });
            let flow = self.statements(statements);
            let end = std::mem::replace(&mut self.scope.types, skipped.unwrap_or_default());
            if flow == Flow::Next {
                paths += 1;
                self.add_path(&mut after, end);
            }
        }
        if !has_else {
            let skipped = std::mem::take(&mut self.scope.types);
            after = Some(match after {
                Some(after) => self.join(skipped, after),
                None => skipped,
            });
        }
        let flow = if after.is_some() {
            Flow::Next
        } else {
            Flow::Leaves
        };
        self.scope.types = after.unwrap_or_else(|| before.clone());
        if paths > 1 {
            self.settle(&before);
        }
        flow
    }

    fn switch(&mut self, cases: &[SwitchCase]) -> Flow {
        let before = self.scope.types.clone();
        self.exits.push(None);
        let mut flow = Flow::Leaves;
        let mut has_default = false;
        for case in cases {
            // `break` がなければ、次の `case` に続く。
            let previous = std::mem::replace(&mut self.scope.types, before.clone());
            if flow == Flow::Next {
                self.scope.types = self.join(before.clone(), previous);
            }
            flow = match case {
                SwitchCase::Expression(case) => {
                    self.expression(case.expression);
                    self.statements(case.statements.as_slice())
                }
                SwitchCase::Default(case) => {
                    has_default = true;
                    self.statements(case.statements.as_slice())
                }
            };
        }
        let mut after = (!has_default).then(|| before.clone());
        if let Some(left) = self.exits.pop().flatten() {
            self.add_path(&mut after, left);
        }
        if flow == Flow::Next {
            let last = std::mem::take(&mut self.scope.types);
            self.add_path(&mut after, last);
        }
        let flow = if after.is_some() {
            Flow::Next
        } else {
            Flow::Leaves
        };
        self.scope.types = after.unwrap_or_else(|| before.clone());
        self.settle(&before);
        flow
    }

    fn function(&mut self, function: &Function) {
        let index = self.index;
        let range = TextRange::of(&function.name);
        let declared = index
            .functions(&self.names.qualify(&text(function.name.value)))
            .find(|(_, function)| function.range == range)
            .and_then(|(_, function)| function.documented.as_deref());
        let templates = declared.map_or(&[][..], |docs| &docs.templates);
        let outer = std::mem::replace(&mut self.local, index::local_names(templates));
        self.isolated(Scope::default(), |this| {
            let parameters = declared.map_or(&[][..], |docs| &docs.parameters);
            this.document_parameters(&function.parameter_list, |name, _| {
                let (_, r#type) = parameters.iter().find(|(known, _)| **known == *name)?;
                Some(r#type.clone())
            });
            this.parameters(&function.parameter_list);
            this.statements(function.body.statements.as_slice());
        });
        self.local = outer;
    }

    fn method_body(&mut self, method: &Method) {
        let is_static = method
            .modifiers
            .iter()
            .any(mago_syntax::cst::Modifier::is_static);
        let scope = if is_static {
            Scope::default()
        } else {
            self.instance_scope()
        };
        let index = self.index;
        let class = self.class.clone().unwrap_or_default();
        let declared = index.method_at(&class, TextRange::of(&method.name));
        let docs = declared.and_then(|(_, method)| method.documented.as_deref());
        let outer = self.local.len();
        if let Some(docs) = docs {
            self.local.extend(index::local_names(&docs.templates));
        }
        self.isolated(scope, |this| {
            this.document_parameters(&method.parameter_list, |name, hint| {
                let mut parameters = docs.into_iter().flat_map(|docs| &docs.parameters);
                if let Some((_, r#type)) = parameters.find(|(known, _)| **known == *name) {
                    return Some(r#type.clone());
                }
                let (class, method) = declared?;
                index.inherited_parameter(class, &method.name, name, hint)
            });
            this.parameters(&method.parameter_list);
            if let MethodBody::Concrete(body) = &method.body {
                this.statements(body.statements.as_slice());
            }
        });
        self.local.truncate(outer);
    }

    /// `documented` が型宣言の型から選んだ型を、引数の型にする。
    fn document_parameters(
        &mut self,
        list: &FunctionLikeParameterList,
        documented: impl Fn(&str, &Type) -> Option<Type>,
    ) {
        let class = self.this_class();
        for parameter in &list.parameters {
            let name = variable_name(&parameter.variable);
            let hint = parameter.hint.as_ref();
            let hint = hint.map_or(Type::Missing, |hint| hint_type(hint, &self.names));
            if let Some(r#type) = documented(&name, &hint) {
                let mut r#type = r#type.bind(&class, &class);
                if parameter.ellipsis.is_some() {
                    r#type = Type::array_of(r#type);
                }
                self.documented.push((name, r#type));
            }
        }
    }

    fn class_like(&mut self, name: &str, members: &[ClassLikeMember]) {
        let name = self.names.qualify(name);
        let docs = self.index.class(&name).and_then(|c| c.documented.as_ref());
        let local = docs.map_or_else(LocalNames::new, |docs| docs.local_names());
        let outer_local = std::mem::replace(&mut self.local, local);
        let outer = self.class.replace(name);
        for member in members {
            match member {
                ClassLikeMember::Method(method) => self.method_body(method),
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
        self.local = outer_local;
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
    fn isolated(&mut self, scope: Scope, evaluate: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.scope, scope);
        let loops = std::mem::take(&mut self.loops);
        let exits = std::mem::take(&mut self.exits);
        let documented = std::mem::take(&mut self.documented);
        evaluate(self);
        self.documented = documented;
        self.exits = exits;
        self.loops = loops;
        self.scope = outer;
    }

    fn parameters(&mut self, list: &FunctionLikeParameterList) {
        for parameter in &list.parameters {
            if let Some(default) = &parameter.default_value {
                self.expression(default.value);
            }
            let class = self.this_class();
            let r#type = parameter.hint.as_ref().map_or(Type::Missing, |hint| {
                hint_type(hint, &self.names).bind(&class, &class)
            });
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
    }

    /// 変数に値を入れる。
    fn declare(&mut self, variable: &DirectVariable, r#type: Type) {
        let name = variable_name(variable);
        let r#type = self.documented_or(&name, r#type);
        let range = TextRange::of(variable);
        let declared = *self.scope.declared.entry(name.clone()).or_insert(range);
        self.observer.expression(range, &r#type);
        self.observer
            .reference(range, Some(&Symbol::Variable(declared)));
        self.scope.types.insert(name, r#type);
    }
}

/// 名前を書かない `@var` の指す変数と、文がその変数に値を入れるか。
fn target(statement: &Statement) -> Option<(String, bool)> {
    let direct = |expression: &Expression| match expression {
        Expression::Variable(Variable::Direct(variable)) => Some(variable_name(variable)),
        _ => None,
    };
    match statement {
        Statement::Expression(statement) => match statement.expression {
            Expression::Assignment(assignment) => Some((direct(assignment.lhs)?, true)),
            expression => Some((direct(expression)?, false)),
        },
        Statement::Static(r#static) => match r#static.items.first()? {
            StaticItem::Abstract(item) => Some((variable_name(&item.variable), true)),
            StaticItem::Concrete(item) => Some((variable_name(&item.variable), true)),
        },
        _ => None,
    }
}
