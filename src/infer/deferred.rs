//! 宣言の型だけでは分からないものを、使われたときに中身を評価して求める。
//!
//! - 戻り値の書かれていない関数とメソッド。評価しているファイルの中のもので、ほかのクラスで上書き
//!   できないものだけ。1 つの中身は、ファイルを評価する間に 1 回しか評価しない。
//! - 定数の値。

use foldhash::HashMap;
use std::cell::{Cell, RefCell};
use std::sync::Arc;

use mago_allocator::LocalArena;
use mago_syntax::cst::{
    Block, ClassLikeMember, FunctionLikeParameterList, FunctionLikeReturnTypeHint, Hint, IfBody,
    MethodBody, Modifier, Program, Statement,
};

use super::outcome::Outcome;
use super::views::Attributes;
use super::{Analyzer, Observer, Scope, Symbol};
use crate::documented::LocalNames;
use crate::index::{Constant, ConstantValue, Function};
use crate::names::{NameScope, namespace_body, text, written};
use crate::parse::{TextRange, parse};
use crate::types::Type;

/// 中身の評価を重ねる深さ。スタックを使い切らないようにする。
const MAX_DEPTH: usize = 16;

/// 評価する式の数の上限の、ファイルの長さによらない分。使う定数の値の分も含む。
const MIN_EVALUATIONS: usize = 100_000;

pub(super) struct Deferred<'a> {
    bodies: HashMap<Symbol, Body<'a>>,
    /// 評価した結果。評価している途中のものは、分からないとする。
    known: RefCell<HashMap<Symbol, Type>>,
    depth: Cell<usize>,
    /// まだ評価してよい式の数。代入先は 2 回評価するので、`$a[$a[$a[0]++]++]++` のような入れ子では、
    /// 段数の指数の時間がかかる。
    evaluations: Cell<usize>,
}

/// 戻り値の書かれていない関数。
struct Body<'a> {
    /// 名前の範囲。索引の宣言と同じものかを確かめる。
    range: TextRange,
    /// 宣言の始まり。
    start: u32,
    names: Arc<NameScope>,
    class: Option<String>,
    is_static: bool,
    parameters: &'a FunctionLikeParameterList<'a>,
    block: &'a Block<'a>,
}

struct Silent;

impl Observer for Silent {}

impl<'a> Deferred<'a> {
    pub(super) fn new(program: &'a Program<'a>) -> Self {
        let mut deferred = Self {
            bodies: HashMap::default(),
            known: RefCell::default(),
            depth: Cell::default(),
            evaluations: Cell::new(MIN_EVALUATIONS + program.source_text.len() * 8),
        };
        deferred.collect(program.statements.as_slice(), &mut Arc::default());
        deferred
    }

    /// 式を 1 つ評価してよいか。上限を超えたら、残りは分からないとする。
    pub(super) fn may_evaluate(&self) -> bool {
        let left = self.evaluations.get();
        self.evaluations.set(left.saturating_sub(1));
        left > 0
    }

    fn collect(&mut self, statements: &'a [Statement<'a>], names: &mut Arc<NameScope>) {
        for statement in statements {
            match statement {
                Statement::Namespace(namespace) => {
                    let mut names = NameScope::of(namespace).into();
                    self.collect(namespace_body(namespace), &mut names);
                }
                Statement::Use(r#use) => Arc::make_mut(names).import(r#use),
                Statement::Block(block) => self.collect(block.statements.as_slice(), names),
                // `if (! function_exists(...)) { ... }`
                Statement::If(r#if) => {
                    if let IfBody::Statement(body) = &r#if.body {
                        self.collect(std::slice::from_ref(body.statement), names);
                    }
                }
                Statement::Function(function) if is_unknown(&function.return_type_hint) => {
                    let name = names.qualify(&text(function.name.value));
                    let body = Body {
                        range: TextRange::of(&function.name),
                        start: TextRange::of(function).start,
                        names: names.clone(),
                        class: None,
                        is_static: true,
                        parameters: &function.parameter_list,
                        block: &function.body,
                    };
                    self.bodies.insert(Symbol::Function(name.into()), body);
                }
                Statement::Class(class) => {
                    let is_final = class.modifiers.iter().any(Modifier::is_final);
                    let name = names.qualify(&text(class.name.value));
                    self.methods(&name, is_final, class.members.as_slice(), names);
                }
                // 列挙型は継承できない。
                Statement::Enum(class) => {
                    let name = names.qualify(&text(class.name.value));
                    self.methods(&name, true, class.members.as_slice(), names);
                }
                // トレイトのメソッドは、使うクラスで上書きできる。
                _ => {}
            }
        }
    }

    fn methods(
        &mut self,
        class: &str,
        is_final: bool,
        members: &'a [ClassLikeMember<'a>],
        names: &Arc<NameScope>,
    ) {
        for member in members {
            let ClassLikeMember::Method(method) = member else {
                continue;
            };
            let MethodBody::Concrete(block) = &method.body else {
                continue;
            };
            let mut modifiers = method.modifiers.iter();
            let is_fixed = is_final || modifiers.any(|m| m.is_final() || m.is_private());
            if !is_fixed || !is_unknown(&method.return_type_hint) {
                continue;
            }
            let symbol = Symbol::Method {
                class: class.into(),
                name: text(method.name.value).into(),
            };
            let body = Body {
                range: TextRange::of(&method.name),
                start: TextRange::of(method).start,
                names: names.clone(),
                class: Some(class.to_owned()),
                is_static: method.modifiers.iter().any(Modifier::is_static),
                parameters: &method.parameter_list,
                block,
            };
            self.bodies.insert(symbol, body);
        }
    }
}

/// 書かれていないか、何を渡すかの分からない `Generator`。
fn is_unknown(hint: &Option<FunctionLikeReturnTypeHint>) -> bool {
    match hint {
        None => true,
        Some(FunctionLikeReturnTypeHint {
            hint: Hint::Identifier(name),
            ..
        }) => written(name).eq_ignore_ascii_case("Generator"),
        Some(_) => false,
    }
}

impl Analyzer<'_> {
    /// 関数の戻り値の型。`self` と `static` は残っていることがある。
    ///
    /// `declared` は、型宣言と docblock から分かる型。
    pub(super) fn returned(&self, function: &Function, declared: &Type, symbol: &Symbol) -> Type {
        let is_vague = matches!(declared, Type::Missing | Type::Mixed);
        if !is_vague && !declared.is_plain_generator() {
            return declared.clone();
        }
        let body = self.deferred.bodies.get(symbol);
        let Some(body) = body.filter(|body| body.range == function.range) else {
            return declared.clone();
        };
        let returned = self.once(symbol, || {
            let mut silent = Silent;
            let mut analyzer = Analyzer {
                index: self.index,
                checked: self.checked,
                framework: self.framework,
                observer: &mut silent,
                trivia: self.trivia,
                deferred: self.deferred,
                names: body.names.clone(),
                local: LocalNames::new(),
                documented: Vec::new(),
                expected: Vec::new(),
                class: body.class.clone(),
                scope: Scope::default(),
                components: Vec::new(),
                received: Attributes::default(),
                loops: 0,
                outcome: Outcome::default(),
                exits: Vec::new(),
            };
            if !body.is_static {
                analyzer.scope = analyzer.instance_scope();
            }
            analyzer.scope.function = Some(body.start);
            let class = body.class.as_deref();
            if let Some(class) = class {
                analyzer.enter_class(class);
            }
            let class = class.and_then(|class| self.index.method_at(class, body.range));
            let class = class.map(|(class, _)| class);
            analyzer.declared_body(Some((class, function)), body.parameters, Some(body.block))
        });
        match returned {
            // 何も返さない関数の値を使うことはまれなので、型があるようには見せない。
            Type::Missing | Type::Void => declared.clone(),
            returned => returned,
        }
    }

    /// クラスの外の定数の型。
    pub(super) fn global_constant(&self, symbol: &Symbol, name: &str) -> Type {
        let mut constants = self.index.constants(name).map(|(_, constant)| constant);
        let Some(first) = constants.next() else {
            return Type::Missing;
        };
        let others: Vec<&Constant> = constants.collect();
        self.once(symbol, || {
            if others.is_empty() && !first.conditional {
                return self.constant_type(first, None);
            }
            // どの宣言が使われるかは、動かすまで分からない。
            let all = std::iter::once(first).chain(others);
            Type::known_union(all.map(|c| self.constant_type(c, None).generalize()))
        })
    }

    /// クラスの定数の型。`class` は、値の中の `self` の指すクラス。
    pub(super) fn class_constant(&self, constant: &Constant, class: &Arc<str>) -> Type {
        let symbol = Symbol::Constant {
            class: class.clone(),
            name: constant.name.clone(),
        };
        self.once(&symbol, || self.constant_type(constant, Some(class)))
    }

    fn constant_type(&self, constant: &Constant, class: Option<&str>) -> Type {
        let value = constant.value.as_ref();
        let value = value.map_or(Type::Missing, |value| self.constant_value(value, class));
        value.stored_as(&constant.r#type)
    }

    fn constant_value(&self, value: &ConstantValue, class: Option<&str>) -> Type {
        let source = [b"<?php ", &*value.source, b";"].concat();
        let arena = LocalArena::new();
        let program = parse(&arena, &source);
        let expression = program.statements.iter().find_map(|statement| {
            let Statement::Expression(statement) = statement else {
                return None;
            };
            Some(statement.expression)
        });
        let mut silent = Silent;
        let mut analyzer = Analyzer {
            index: self.index,
            checked: self.checked,
            framework: self.framework,
            observer: &mut silent,
            trivia: program.trivia.as_slice(),
            deferred: self.deferred,
            names: value.names.clone(),
            local: LocalNames::new(),
            documented: Vec::new(),
            expected: Vec::new(),
            class: class.map(str::to_owned),
            scope: Scope::default(),
            components: Vec::new(),
            received: Attributes::default(),
            loops: 0,
            outcome: Outcome::default(),
            exits: Vec::new(),
        };
        expression.map_or(Type::Missing, |expression| analyzer.expression(expression))
    }

    fn once(&self, symbol: &Symbol, evaluate: impl FnOnce() -> Type) -> Type {
        let known = self.deferred.known.borrow().get(symbol).cloned();
        if let Some(known) = known {
            return known;
        }
        let depth = self.deferred.depth.get();
        if depth >= MAX_DEPTH {
            return Type::Missing;
        }
        // 自分自身を使う宣言で止まらないように、先に入れておく。
        let known = &self.deferred.known;
        known.borrow_mut().insert(symbol.clone(), Type::Missing);
        self.deferred.depth.set(depth + 1);
        let r#type = evaluate();
        self.deferred.depth.set(depth);
        known.borrow_mut().insert(symbol.clone(), r#type.clone());
        r#type
    }
}
