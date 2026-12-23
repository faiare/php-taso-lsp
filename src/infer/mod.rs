//! 型の推論。
//!
//! 文を前から 1 回だけ評価し、変数の型を [`Env`] に持つ。分岐とループの後は、通りうる経路の型を
//! 合わせる。途中までの結果は使い回さない。

mod array;
mod callable;
mod class_names;
mod deferred;
mod expression;
mod functions;
mod generics;
mod member;
mod narrow;
mod observer;
mod operator;
mod outcome;
mod views;

use foldhash::HashMap;
use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;

use mago_span::HasSpan;
use mago_syntax::comments::docblock::PrecedingDocblocks;
use mago_syntax::cst::{
    AttributeList, Block, Call, ClassLikeMember, DeclareBody, DirectVariable, EnumCaseItem,
    Expression, ForBody, ForeachBody, ForeachTarget, Function, FunctionLikeParameterList, IfBody,
    Method, MethodBody, Program, Property, PropertyHookBody, PropertyHookConcreteBody,
    PropertyHookList, PropertyItem, Statement, StaticItem, SwitchBody, SwitchCase, Trivia,
    Variable, WhileBody,
};

use crate::docblock::{TagKind, tags};
use crate::documented::{DocScope, LocalNames};
use crate::framework::Framework;
use crate::hint::{hint_type, parameter_type};
use crate::index::{self, Class, Index, Template};
use crate::names::{NameScope, namespace_body, text, variable_name};
use crate::parse::{Syntax, TextRange};
use crate::types::Type;

use deferred::Deferred;
pub use expression::SUPERGLOBALS;
use narrow::{is_property, known};
pub use observer::{Absent, KeyKind, Mention, Observer, Passed, Received, Role, Symbol};
use outcome::Outcome;
use views::Rendering;

/// 変数の名前（`$` は付けない）から型。`$this` のプロパティの、分かっている型も入れる（[`narrow`]）。
type Env = HashMap<Arc<str>, Type>;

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
    /// 要素をすべて書いた配列を 1 回だけ入れて、変えていない変数。
    fixed: HashSet<String>,
    /// `extract` や `include` などで、名前の分からない変数ができていることがある。
    has_unknown_names: bool,
    /// 評価している関数の宣言の始まり。
    function: Option<u32>,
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

    /// 変数の値の型。
    fn value(&self, name: &str) -> Type {
        let r#type = self.types.get(name).map_or(Type::Missing, known);
        match self.shared.get(name) {
            Some(shared) => Type::known_union([r#type, shared.clone()]),
            None => r#type,
        }
    }

    /// 名前の分かっている変数と、その型。後に宣言したものから順に並べる。
    fn visible(&self) -> Vec<(String, Type)> {
        let shared = self.shared.keys().chain(self.written.keys());
        let names = self.types.keys().map(|name| &**name);
        let names = names.chain(shared.map(String::as_str));
        let mut names: Vec<&str> = names.filter(|name| !is_property(name)).collect();
        names.sort_by_key(|name| (Reverse(self.declared.get(*name).copied()), *name));
        names.dedup();
        let variables = names.into_iter();
        variables
            .map(|name| (name.to_owned(), self.value(name)))
            .collect()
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
    evaluate(program, index, observer, false, &Rendering::default());
}

/// [`analyze`] と同じ。型は、値の書き方と、PHP が守らせる型宣言だけから決める。
///
/// docblock とフレームワークの規則は、実際の値と違うことがあるので使わない。
pub fn analyze_checked(program: &Program, index: &Index, observer: &mut dyn Observer) {
    evaluate(program, index, observer, true, &Rendering::default());
}

fn evaluate(
    program: &Program,
    index: &Index,
    observer: &mut dyn Observer,
    checked: bool,
    rendering: &Rendering,
) {
    let framework = Framework::of(index);
    class_names::visit(program, index, &framework, observer);
    let mut scope = Scope::default();
    let mut received = views::Attributes::default();
    if let Syntax::Blade(view) = Syntax::written(program)
        && !checked
    {
        let start = views::given(view, index, &framework, rendering);
        scope.types = start.variables;
        scope.has_unknown_names = start.is_open;
        received = start.attributes;
    }
    let deferred = Deferred::new(program);
    let mut analyzer = Analyzer {
        index,
        checked,
        framework: &framework,
        observer,
        trivia: program.trivia.as_slice(),
        deferred: &deferred,
        names: Arc::default(),
        local: LocalNames::new(),
        documented: Vec::new(),
        expected: Vec::new(),
        class: None,
        scope,
        components: Vec::new(),
        received,
        loops: 0,
        outcome: Outcome::default(),
        exits: Vec::new(),
    };
    analyzer.statements(program.statements.as_slice());
}

struct Analyzer<'a> {
    index: &'a Index,
    /// [`analyze_checked`] か。
    checked: bool,
    framework: &'a Framework<'a>,
    observer: &'a mut dyn Observer,
    trivia: &'a [Trivia<'a>],
    deferred: &'a Deferred<'a>,
    names: Arc<NameScope>,
    /// docblock で通じる名前。型引数は、上限で答えられればその型、そうでなければ [`Type::Template`]。
    local: LocalNames,
    /// docblock が決めた、次に値を入れる変数の型。
    documented: Vec<(String, Type)>,
    /// 次に評価するクロージャが、渡した先で受け取る値の型。
    expected: Vec<Type>,
    /// 評価しているクラス。
    class: Option<String>,
    scope: Scope,
    /// 開いているコンポーネント `<x-…>` の名前。
    components: Vec<Box<str>>,
    /// このテンプレートに渡された属性。
    received: views::Attributes,
    /// 囲んでいるループの数。
    loops: usize,
    /// 評価している関数が返すもの。
    outcome: Outcome,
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
        if self.checked {
            return documented;
        }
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
                    known => self.in_body(&known),
                };
                // 代入の右辺にある同じ変数は、まだ前の値。
                let is_assigned =
                    target.is_some_and(|(target, assigned)| assigned && target == name);
                if !is_assigned {
                    self.scope
                        .types
                        .insert(name.as_str().into(), r#type.clone());
                }
                documented.push((name, r#type));
            }
        }
        documented
    }

    /// `start` の前の docblock の `@global`。
    fn documented_globals(&self, start: u32) -> Vec<(String, Type)> {
        let mut documented = Vec::new();
        if self.checked {
            return documented;
        }
        let scope = DocScope {
            names: &self.names,
            local: &self.local,
        };
        for docblock in PrecedingDocblocks::new(self.trivia, start) {
            let text = String::from_utf8_lossy(docblock.value);
            for tag in tags(&text) {
                if let TagKind::Global(global) = tag.kind
                    && let (Some(name), Some(written)) = (global.name, global.r#type)
                {
                    documented.push((name.to_owned(), self.in_body(&scope.known(&written))));
                }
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
                let outer = std::mem::replace(&mut self.names, NameScope::of(namespace).into());
                self.statements(namespace_body(namespace));
                self.names = outer;
            }
            Statement::Use(r#use) => Arc::make_mut(&mut self.names).import(r#use),
            Statement::Class(class) => {
                self.class_like(
                    &text(class.name.value),
                    class.attribute_lists.as_slice(),
                    class.members.as_slice(),
                );
            }
            Statement::Interface(class) => {
                self.class_like(
                    &text(class.name.value),
                    class.attribute_lists.as_slice(),
                    class.members.as_slice(),
                );
            }
            Statement::Trait(class) => {
                self.class_like(
                    &text(class.name.value),
                    class.attribute_lists.as_slice(),
                    class.members.as_slice(),
                );
            }
            Statement::Enum(class) => {
                self.class_like(
                    &text(class.name.value),
                    class.attribute_lists.as_slice(),
                    class.members.as_slice(),
                );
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
                self.attributes(constant.attribute_lists.as_slice());
                for item in &constant.items {
                    self.expression(item.value);
                }
            }
            Statement::Return(r#return) => {
                let value = r#return.value.map(|value| {
                    let r#type = self.expression(value);
                    if let Some(declared) = &self.outcome.declared {
                        let range = TextRange::of(value);
                        self.observer.returning(range, &r#type, declared);
                    }
                    r#type
                });
                self.outcome.returned(value.unwrap_or(Type::Void));
                return Flow::Leaves;
            }
            Statement::If(r#if) => return self.r#if(&r#if.body, r#if.condition),
            Statement::Foreach(foreach) => {
                let iterated = self.expression(foreach.expression);
                let (key, value) = self.iterated(&iterated);
                let given = self.framework.given(foreach.foreach.value);
                self.repeat(&[], |this| {
                    let hidden = this.give(given);
                    match &foreach.target {
                        ForeachTarget::Value(target) => {
                            this.assign(target.value, value);
                        }
                        ForeachTarget::KeyValue(target) => {
                            this.assign(target.key, key);
                            this.assign(target.value, value);
                        }
                    }
                    let flow = match &foreach.body {
                        ForeachBody::Statement(body) => this.statement(body),
                        ForeachBody::ColonDelimited(body) => {
                            this.statements(body.statements.as_slice())
                        }
                    };
                    this.restore(hidden);
                    flow
                });
                self.finish_references(foreach.expression, &foreach.target, &iterated);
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
                let subject = self.expression(switch.expression);
                let cases = match &switch.body {
                    SwitchBody::BraceDelimited(body) => body.cases.as_slice(),
                    SwitchBody::ColonDelimited(body) => body.cases.as_slice(),
                };
                return self.switch(switch.expression, &subject, cases);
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
                let start = TextRange::of(global).start;
                let starts = self.scope.function.into_iter().chain([start]);
                let documented: Vec<_> = starts
                    .flat_map(|start| self.documented_globals(start))
                    .collect();
                for variable in &global.variables {
                    let mut known = Type::Missing;
                    if let Variable::Direct(variable) = variable {
                        let name = variable_name(variable);
                        let found = documented.iter().rfind(|(other, _)| *other == name);
                        known = found.map_or(Type::Missing, |(_, r#type)| r#type.clone());
                    }
                    self.assign_variable(variable, known);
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
                    self.scope.types.insert(name.into(), r#type);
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
            let given = condition.and_then(directive);
            let hidden = self.give(given.and_then(|name| self.framework.given(name)));
            let flow = self.statements(statements);
            self.restore(hidden);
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

    /// フレームワークがブロックの中だけで値を入れる変数を足し、隠した変数を返す。
    fn give(
        &mut self,
        given: Option<(&'static str, Type)>,
    ) -> Option<(&'static str, Option<Type>)> {
        let (name, r#type) = given?;
        Some((name, self.scope.types.insert(name.into(), r#type)))
    }

    /// [`Self::give`] で隠した変数を戻す。
    fn restore(&mut self, hidden: Option<(&'static str, Option<Type>)>) {
        match hidden {
            Some((name, Some(before))) => {
                self.scope.types.insert(name.into(), before);
            }
            Some((name, None)) => {
                self.scope.types.remove(name);
            }
            None => {}
        }
    }

    fn switch(&mut self, subject: &Expression, r#type: &Type, cases: &[SwitchCase]) -> Flow {
        let before = self.scope.types.clone();
        // ここまでの `case` のどれとも等しくなかったときの変数。
        let mut skipped = before.clone();
        self.exits.push(None);
        let mut flow = Flow::Leaves;
        let mut has_default = false;
        for case in cases {
            let previous = std::mem::replace(&mut self.scope.types, skipped.clone());
            let statements = match case {
                SwitchCase::Expression(case) => {
                    let outcomes = self.matches(subject, r#type, case.expression, false);
                    self.scope.types = outcomes.when_true;
                    skipped = outcomes.when_false;
                    &case.statements
                }
                SwitchCase::Default(case) => {
                    has_default = true;
                    &case.statements
                }
            };
            // `break` がなければ、次の `case` に続く。
            if flow == Flow::Next {
                let entered = std::mem::take(&mut self.scope.types);
                self.scope.types = self.join(entered, previous);
            }
            flow = self.statements(statements.as_slice());
        }
        let mut after = (!has_default).then_some(skipped);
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
        let range = TextRange::of(&function.name);
        let declared = self
            .index
            .functions(&self.names.qualify(&text(function.name.value)))
            .find(|(_, function)| function.range == range)
            .map(|(_, function)| (None, function));
        // クラスの中に書いても、クラスの型引数は通じない。
        let outer = std::mem::take(&mut self.local);
        self.attributes(function.attribute_lists.as_slice());
        let scope = Scope {
            function: Some(TextRange::of(function).start),
            ..Scope::default()
        };
        self.isolated(scope, |this| {
            this.declared_body(declared, &function.parameter_list, Some(&function.body))
        });
        self.local = outer;
    }

    fn method_body(&mut self, method: &Method) {
        self.attributes(method.attribute_lists.as_slice());
        let is_static = method
            .modifiers
            .iter()
            .any(mago_syntax::cst::Modifier::is_static);
        let mut scope = if is_static {
            Scope::default()
        } else {
            self.instance_scope()
        };
        scope.function = Some(TextRange::of(method).start);
        let class = self.class.clone().unwrap_or_default();
        let declared = self.index.method_at(&class, TextRange::of(&method.name));
        let declared = declared.map(|(class, method)| (Some(class), method));
        let block = match &method.body {
            MethodBody::Concrete(block) => Some(block),
            MethodBody::Abstract(_) => None,
        };
        self.isolated(scope, |this| {
            this.declared_body(declared, &method.parameter_list, block)
        });
    }

    /// 引数と中身を評価して、返すものの型を求める。`declared` は、索引にある同じ宣言と、そのクラス。
    fn declared_body(
        &mut self,
        declared: Option<(Option<&Class>, &index::Function)>,
        list: &FunctionLikeParameterList,
        block: Option<&Block>,
    ) -> Type {
        let outer = self.local.len();
        if let Some((class, function)) = declared {
            let index = self.index;
            self.add_templates(index.function_templates(class, function));
            let bound = match class.map(|class| class.kind) {
                // 使うクラスを指すので、分からない。
                Some(index::ClassKind::Trait) => Type::Missing,
                _ => self.this_class(),
            };
            let returned = function.checked().map(|t| t.bind(&bound, &bound));
            self.outcome.declared = returned.filter(Type::is_defined);
            let types = index.accepted(class, function);
            for (parameter, accepted) in function.parameters.iter().zip(types) {
                let mut r#type = self.in_body(&accepted.r#type);
                if accepted.r#type.is_open() {
                    let declared = accepted.declared.map(|t| self.in_body(&t));
                    r#type = index.settle(r#type, declared.as_ref());
                    if parameter.default.as_deref() == Some(&Type::Null) && r#type != Type::Mixed {
                        r#type = Type::known_union([r#type, Type::Null]);
                    }
                }
                if parameter.variadic {
                    r#type = Type::array_of(r#type);
                }
                if !self.checked {
                    self.documented.push((parameter.name.to_string(), r#type));
                }
            }
        }
        self.parameters(list, &[]);
        let returned = block.map_or(Type::Missing, |block| self.body(block));
        self.local.truncate(outer);
        returned
    }

    /// 関数やクラスの中に書かれた型。中では、型引数に何が入るかは分からない。
    fn in_body(&self, written: &Type) -> Type {
        let class = self.this_class();
        let r#type = written.bind(&class, &class);
        if !r#type.has_placeholders() {
            return r#type;
        }
        r#type.replaced(&|open| {
            match open {
                Type::Template(name) => {
                    let mut names = self.local.iter().rev();
                    let (_, known) = names.find(|(local, _)| local == name)?;
                    Some(known.clone()).filter(|known| !matches!(known, Type::Template(_)))
                }
                Type::StaticOf(_) => Some(class.clone()),
                Type::Alias { class, name } => Some(self.index.alias(class, name)),
                Type::Conditional(conditional) => {
                    let either = [&conditional.then, &conditional.otherwise];
                    Some(Type::known_union(either.map(|t| self.in_body(t))))
                }
                _ => None,
            }
            .or(Some(Type::Missing))
        })
    }

    /// 型引数を、docblock で通じる名前に加える。
    fn add_templates(&mut self, templates: &[Template]) {
        for template in templates {
            let limit = template.limit(&|name| {
                let mut names = self.local.iter().rev();
                names
                    .find(|(local, _)| **local == *name)
                    .map(|(_, t)| t.clone())
            });
            let r#type = if limit.is_defined() {
                limit
            } else {
                Type::Template(template.name.clone())
            };
            self.local.push((template.name.clone(), r#type));
        }
    }

    /// クラスの docblock で通じる名前を、`local` に入れる。
    fn enter_class(&mut self, class: &str) -> LocalNames {
        let outer = std::mem::take(&mut self.local);
        if let Some(docs) = self.index.class(class).and_then(|c| c.documented.as_ref()) {
            self.add_templates(&docs.templates);
            self.local.extend(docs.aliases.iter().cloned());
        }
        outer
    }

    /// 属性の引数。関数の中の属性や、引数に付けた属性からも、変数は見えない。
    fn attributes(&mut self, lists: &[AttributeList]) {
        let attributes = lists.iter().flat_map(|list| list.attributes.iter());
        for attribute in attributes {
            if let Some(arguments) = &attribute.argument_list {
                self.isolated(Scope::default(), |this| this.partial_arguments(arguments));
                self.report_attribute_key(&attribute.name, arguments);
            }
        }
    }

    fn class_like(
        &mut self,
        name: &str,
        attributes: &[AttributeList],
        members: &[ClassLikeMember],
    ) {
        let name = self.names.qualify(name);
        let outer_local = self.enter_class(&name);
        let outer = self.class.replace(name);
        // クラスに付けた属性の `self` も、そのクラスを指す。
        self.attributes(attributes);
        for member in members {
            match member {
                ClassLikeMember::Method(method) => self.method_body(method),
                ClassLikeMember::Property(Property::Plain(property)) => {
                    self.attributes(property.attribute_lists.as_slice());
                    for item in &property.items {
                        self.property_default(item);
                    }
                }
                ClassLikeMember::Property(Property::Hooked(property)) => {
                    self.attributes(property.attribute_lists.as_slice());
                    self.property_default(&property.item);
                    self.hooks(&property.hook_list);
                }
                ClassLikeMember::Constant(constant) => {
                    self.attributes(constant.attribute_lists.as_slice());
                    for item in &constant.items {
                        self.expression(item.value);
                    }
                }
                ClassLikeMember::EnumCase(case) => {
                    self.attributes(case.attribute_lists.as_slice());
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
            self.attributes(hook.attribute_lists.as_slice());
            let PropertyHookBody::Concrete(body) = &hook.body else {
                continue;
            };
            self.isolated(self.instance_scope(), |this| {
                if let Some(parameters) = &hook.parameter_list {
                    this.parameters(parameters, &[]);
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
        let exits = std::mem::take(&mut self.exits);
        let documented = std::mem::take(&mut self.documented);
        let outcome = std::mem::take(&mut self.outcome);
        let result = evaluate(self);
        self.outcome = outcome;
        self.documented = documented;
        self.exits = exits;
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

    /// 引数の型。可変長の引数では、1 つずつの型。`expected` は、渡されると分かっている値の型。
    fn parameters(&mut self, list: &FunctionLikeParameterList, expected: &[Type]) -> Vec<Type> {
        let mut types = Vec::new();
        for (position, parameter) in list.parameters.iter().enumerate() {
            self.attributes(parameter.attribute_lists.as_slice());
            if let Some(default) = &parameter.default_value {
                self.expression(default.value);
            }
            let class = self.this_class();
            let mut r#type = parameter_type(parameter, &self.names).bind(&class, &class);
            if let Some(expected) = expected.get(position)
                && !self.checked
                && !parameter.is_variadic()
            {
                r#type = self.index.refine(r#type, expected);
            }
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
        let r#type = self.documented_or(&name, r#type);
        let range = TextRange::of(variable);
        let scope = &self.scope;
        self.observer.scope(range, &|| scope.visible());
        let declared = *self.scope.declared.entry(name.clone()).or_insert(range);
        self.scope.fixed.remove(&name);
        self.observer.expression(range, &r#type);
        self.observer
            .reference(range, Some(&Symbol::Variable(declared)));
        if let Some(written) = self.scope.written.get_mut(&name) {
            written.push(r#type.clone());
        }
        self.scope.types.insert(name.into(), r#type);
    }
}

/// 条件として書かれた、Blade のディレクティブの名前（`@error` など）。
fn directive<'a>(condition: &Expression<'a>) -> Option<&'a [u8]> {
    let Expression::Call(Call::Function(call)) = condition else {
        return None;
    };
    match call.function {
        Expression::Identifier(name) => Some(name.value()).filter(|name| name.starts_with(b"@")),
        _ => None,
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
