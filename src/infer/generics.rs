// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/GenericMapResolver.php @ 8244fb37

//! 型引数の置き換え。
//!
//! 索引にある型は、使う場所で決まるもの（[`Type::has_placeholders`]）を残している。ここで、持ち主の型引数と、
//! 渡した引数から決めて置き換える。推論した型には残さない。
//!
//! 決まらない型引数は分からないとする。上限がクラスのとき（`@template T of Model`）だけは、値が必ずそのクラスの
//! ものなので、上限で答える（[`Template::limit`]）。

use std::cell::RefCell;

use mago_syntax::cst::{Argument, ArgumentList, Expression, Instantiation};

use super::member::{Member, is_named};
use super::{Analyzer, Received, Symbol};
use crate::index::{
    Arguments, Assert, Class, ClassKind, Function, Index, Parameter, Template, is_traversable,
};
use crate::names::text;
use crate::parse::TextRange;
use crate::types::{Conditional, Type};

/// `getIterator` をたどる深さ。自分自身を返すものなどで止まらないようにする。
const MAX_ITERATORS: usize = 4;

/// 呼び出す関数かメソッド。
pub(super) struct Signature<'a> {
    function: &'a Function,
    /// 呼び出しに書く引数。フレームワークの渡すものは含まない。
    parameters: &'a [Parameter],
    /// メソッドを使うオブジェクト。関数と、合併のどれのメソッドか決まらないときは `None`。
    receiver: Option<Receiver<'a>>,
    /// 引数を見ないと決まらない戻り値と、型宣言の型。
    returned: Option<(Type, Option<Type>)>,
}

/// メソッドかプロパティを使うオブジェクト。
pub(super) struct Receiver<'a> {
    /// メンバーを宣言しているクラス。
    pub owner: &'a Class,
    /// メンバーの中の `static` の指す型。
    pub object: Type,
}

impl<'a> Signature<'a> {
    pub(super) fn parameters(&self) -> &'a [Parameter] {
        self.parameters
    }

    /// 先頭の `count` 個は、フレームワークが渡すとする。
    pub(super) fn supply(&mut self, count: usize) {
        self.parameters = self.parameters.get(count..).unwrap_or_default();
    }

    /// 合併のうちの、どのオブジェクトのものか分からないとする。
    pub(super) fn forget_receiver(&mut self) {
        self.receiver = None;
        self.returned = None;
    }
}

/// 型引数などに入れるもの。
struct Context<'r, 'a> {
    analyzer: &'r Analyzer<'a>,
    class: Arguments<'a>,
    receiver: Option<&'r Receiver<'a>>,
    /// 引数から決まる型引数と、決まった型。まだ決めていなければ `None` で、置き換えずに残す。
    templates: Vec<&'a Template>,
    inferred: Option<Vec<Type>>,
    parameters: &'a [Parameter],
    /// `parameters` のそれぞれに渡した型。分からなければ空。条件つきの型を調べる間は、要素の 1 つにする。
    passed: RefCell<Vec<Type>>,
}

impl Context<'_, '_> {
    fn resolve(&self, r#type: &Type) -> Type {
        if r#type.has_placeholders() {
            r#type.replaced(&|open| self.value(open))
        } else {
            r#type.clone()
        }
    }

    fn value(&self, open: &Type) -> Option<Type> {
        match open {
            Type::Template(name) => {
                let Some(at) = self.templates.iter().position(|t| t.name == *name) else {
                    return Some(self.class.get(name).unwrap_or_default());
                };
                let inferred = self.inferred.as_ref()?;
                let limit = || {
                    self.templates[at].limit(&|name| {
                        let other = self.templates.iter().position(|t| *t.name == *name);
                        other.map_or_else(
                            || self.class.get(name),
                            |other| inferred.get(other).cloned(),
                        )
                    })
                };
                Some(match inferred.get(at) {
                    None | Some(Type::Missing) => limit(),
                    Some(vague @ (Type::Mixed | Type::Object)) => Some(limit())
                        .filter(Type::is_defined)
                        .unwrap_or(vague.clone()),
                    Some(known) => known.clone(),
                })
            }
            Type::StaticOf(arguments) if self.inferred.is_some() => {
                let arguments = arguments.iter().map(|t| self.resolve(t)).collect();
                Some(self.static_of(arguments))
            }
            Type::Conditional(conditional) if self.inferred.is_some() => {
                Some(self.decide(conditional))
            }
            Type::Alias { class, name } => Some(self.analyzer.index.alias(class, name)),
            _ => None,
        }
    }

    /// `static<K, V>`。使うクラスに同じ数の型引数がなければ、宣言したクラスのものとする。
    ///
    /// 型引数を固定した子クラス（`@extends Collection<int, Post>`）の `map()` は、もう `Post` の集まりではない。
    fn static_of(&self, arguments: Vec<Type>) -> Type {
        let Some(receiver) = self.receiver else {
            return Type::Missing;
        };
        let used = receiver.object.class_name();
        let mut names = used.into_iter().chain([&receiver.owner.name]);
        let index = self.analyzer.index;
        let found = names.find(|name| index.class_templates(name).len() == arguments.len());
        found.map_or(Type::Missing, |name| {
            let any_known = arguments.iter().any(Type::is_defined);
            Type::Class {
                name: name.clone(),
                arguments: if any_known { arguments } else { Vec::new() },
            }
        })
    }

    fn decide(&self, conditional: &Conditional) -> Type {
        let Some(name) = conditional.subject.strip_prefix('$') else {
            let subject = self.value(&Type::Template(conditional.subject.clone()));
            return self.branch(conditional, &subject.unwrap_or_default());
        };
        let Some(at) = self.parameters.iter().position(|p| *p.name == *name) else {
            return self.branch(conditional, &Type::Missing);
        };
        let passed = self.passed.borrow().get(at).cloned().unwrap_or_default();
        let given = members(&passed);
        if given.len() < 2 {
            return self.branch(conditional, &passed);
        }
        // 合併なら、要素ごとに調べる。中の条件も、同じ要素で調べる。
        let types = given.into_iter().map(|given| {
            self.passed.borrow_mut()[at] = given.clone();
            self.branch(conditional, given)
        });
        let types = Type::Union(types.collect()).replaced(&|_| None);
        self.passed.borrow_mut()[at].clone_from(&passed);
        types
    }

    fn branch(&self, conditional: &Conditional, subject: &Type) -> Type {
        let holds = self.analyzer.is_of(subject, &self.resolve(&conditional.is));
        match holds.map(|holds| holds != conditional.negated) {
            Some(true) => self.resolve(&conditional.then),
            Some(false) => self.resolve(&conditional.otherwise),
            // 引数の型が分からなくても、どちらかではある。
            None => {
                let either = [&conditional.then, &conditional.otherwise];
                Type::Union(either.map(|t| self.resolve(t)).into()).replaced(&|_| None)
            }
        }
    }
}

impl<'a> Analyzer<'a> {
    fn context<'r>(
        &'r self,
        function: Option<&'a Function>,
        receiver: Option<&'r Receiver<'a>>,
    ) -> Context<'r, 'a> {
        let index: &'a Index = self.index;
        let owner = receiver.map(|receiver| receiver.owner);
        let class = receiver.map(|Receiver { owner, object }| match object {
            Type::Class { name, arguments } => index.arguments_of(name, arguments, owner),
            other => {
                let name = other.class_name().unwrap_or(&owner.name);
                index.arguments_of(name, &[], owner)
            }
        });
        Context {
            analyzer: self,
            class: class.unwrap_or_default(),
            receiver,
            templates: function.map_or_else(Vec::new, |function| {
                index.function_templates(owner, function).iter().collect()
            }),
            inferred: None,
            parameters: function.map_or(&[], |function| &function.parameters),
            passed: RefCell::default(),
        }
    }

    /// 引数を見ずに分かる、メンバーの型。`written` は `self` と `static` を置き換えたもの。
    pub(super) fn member_type(
        &self,
        written: Type,
        declared: Option<&Type>,
        receiver: &Receiver<'a>,
    ) -> Type {
        if !written.has_placeholders() {
            return written;
        }
        let mut context = self.context(None, Some(receiver));
        context.inferred = Some(Vec::new());
        self.index.settle(context.resolve(&written), declared)
    }

    /// 引数を見ずに分かる戻り値の型と、引数を見るための [`Signature`]。
    pub(super) fn signature(
        &self,
        function: &'a Function,
        receiver: Option<Receiver<'a>>,
        returned: Type,
        declared: Option<Type>,
    ) -> (Type, Signature<'a>) {
        if !returned.has_placeholders() {
            let signature = Signature {
                function,
                parameters: &function.parameters,
                receiver,
                returned: None,
            };
            return (returned, signature);
        }
        let mut context = self.context(Some(function), receiver.as_ref());
        let written = context.resolve(&returned);
        context.inferred = Some(Vec::new());
        let without_arguments = context.resolve(&written);
        let without_arguments = self.index.settle(without_arguments, declared.as_ref());
        let returned = written.has_placeholders().then_some((written, declared));
        let signature = Signature {
            function,
            parameters: &function.parameters,
            receiver,
            returned,
        };
        (without_arguments, signature)
    }

    /// 引数の型。関数の型引数は残っている。
    fn accepted(&self, signature: &Signature<'a>, context: &Context<'_, 'a>) -> Vec<Type> {
        let types = match &signature.receiver {
            Some(receiver) => {
                let types = self
                    .index
                    .parameter_types(receiver.owner, signature.function);
                let class = Type::class(&receiver.owner.name);
                let object = &receiver.object;
                types.iter().map(|t| t.bind(&class, object)).collect()
            }
            None => {
                let types = self.index.accepted(None, signature.function).into_iter();
                types.map(|accepted| accepted.r#type).collect::<Vec<_>>()
            }
        };
        let supplied = signature.function.parameters.len() - signature.parameters.len();
        let written = types.iter().skip(supplied);
        written.map(|t| context.resolve(t)).collect()
    }

    /// 引数を見ずに分かる、引数の型。
    pub(super) fn parameter_types(&self, signature: &Signature<'a>) -> Vec<Type> {
        let mut context = self.context(Some(signature.function), signature.receiver.as_ref());
        context.inferred = Some(Vec::new());
        self.accepted(signature, &context)
    }

    /// `member` を呼ぶ引数を評価し、引数の型と、結果の型を求める。
    pub(super) fn apply(&mut self, list: &ArgumentList, member: &Member<'a>) -> (Vec<Type>, Type) {
        let signature = match &member.signature {
            Some(signature) if signature.returned.is_some() || has_closure(list) => signature,
            _ => return (self.arguments(list), member.r#type.clone()),
        };
        let context = self.context(Some(signature.function), signature.receiver.as_ref());
        let accepted = self.accepted(signature, &context);
        let templates = context.templates;
        let parameters = signature.parameters();
        let evaluated = self.evaluate_arguments(Some(list), parameters, &accepted, &templates);
        let Some((returned, declared)) = &signature.returned else {
            return (evaluated.types, member.r#type.clone());
        };
        let mut context = self.context(Some(signature.function), signature.receiver.as_ref());
        context.inferred = Some(evaluated.inferred);
        context.parameters = signature.parameters;
        context.passed = evaluated.passed.into();
        let declared = declared.as_ref().filter(|declared| {
            let branches = branches(returned).into_iter().map(|t| context.resolve(t));
            !matches!(returned, Type::Conditional(_))
                || !self.index.covers(&Type::union(branches), declared)
        });
        let returned = self.index.settle(context.resolve(returned), declared);
        (evaluated.types, returned)
    }

    /// `member` の `@phpstan-assert` など。型引数は、渡した引数（`types`）から決める。
    pub(super) fn asserts(
        &self,
        member: &Member<'a>,
        list: &ArgumentList,
        types: &[Type],
    ) -> Vec<Assert> {
        let Some(signature) = member.signature.as_ref().filter(|_| !self.checked) else {
            return Vec::new();
        };
        let Some(docs) = &signature.function.documented else {
            return Vec::new();
        };
        if docs.asserts.is_empty() {
            return Vec::new();
        }
        let mut context = self.context(Some(signature.function), signature.receiver.as_ref());
        let accepted = self.accepted(signature, &context);
        let parameters = signature.parameters();
        let (positions, complete) = positions(list.arguments.as_slice(), parameters);
        let types: Vec<_> = types.iter().cloned().map(Some).collect();
        let inferred = self.infer(
            &positions,
            &types,
            complete,
            parameters,
            &accepted,
            &context.templates,
        );
        context.inferred = Some(inferred);
        let (class, object) = match &signature.receiver {
            Some(receiver) => (Type::class(&receiver.owner.name), receiver.object.clone()),
            None => (Type::Missing, Type::Missing),
        };
        let asserts = docs.asserts.iter().map(|assert| Assert {
            r#type: context.resolve(&assert.r#type.bind(&class, &object)),
            ..assert.clone()
        });
        asserts.collect()
    }

    /// `new` の引数を受け取るコンストラクターを知らせる。
    pub(super) fn receive_new(&mut self, new: &Instantiation, class: &Type, types: &[Type]) {
        let Type::Class { name, .. } = class else {
            return;
        };
        if let Some(found) = self.index.method(name, "__construct") {
            let list = new.argument_list.as_ref();
            let called = Symbol::Method {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            };
            if let Some(list) = list {
                let renders = self.framework.renders(&called);
                self.render(renders, None, (list, types), &found.member.parameters);
                let keys = self.framework.keys(&called);
                self.report_keys(keys, (list, types), &found.member.parameters);
            }
            self.observer.received(Received {
                range: TextRange::of(new.class),
                arguments: list.map_or(&[], |list| list.arguments.as_slice()),
                types,
                called: &called,
                parameters: &found.member.parameters,
                is_exact: is_named(new.class),
            });
        }
    }

    /// `new` で作ったもの。クラスの型引数を、コンストラクターの引数から決める。
    ///
    /// 2 つ目は、引数の型。
    pub(super) fn constructed(
        &mut self,
        class: Type,
        list: Option<&ArgumentList>,
    ) -> (Type, Vec<Type>) {
        let index = self.index;
        let declared = match &class {
            Type::Class { name, arguments } if arguments.is_empty() => index.class(name),
            _ => None,
        };
        let templates = declared.map_or(&[][..], |class| index.class_templates(&class.name));
        let constructor = declared
            .filter(|_| !templates.is_empty() || list.is_some_and(has_closure))
            .and_then(|class| Some((class, index.method(&class.name, "__construct")?)));
        let Some((declared, constructor)) = constructor else {
            let arguments = list.map(|list| self.arguments(list));
            return (class, arguments.unwrap_or_default());
        };
        let accepted = index.constructor_types(declared, constructor.owner, constructor.member);
        let accepted = accepted.iter().map(|t| {
            t.bind(&class, &class).replaced(&|open| match open {
                Type::Alias { class, name } => Some(index.alias(class, name)),
                _ => None,
            })
        });
        let accepted: Vec<_> = accepted.collect();
        let own = index.function_templates(None, constructor.member);
        let all: Vec<_> = templates.iter().chain(own).collect();
        let parameters = &constructor.member.parameters;
        let evaluated = self.evaluate_arguments(list, parameters, &accepted, &all);
        let mut arguments = evaluated.inferred;
        arguments.truncate(templates.len());
        if !arguments.iter().any(Type::is_defined) {
            return (class, evaluated.types);
        }
        let made = Type::Class {
            name: declared.name.clone(),
            arguments,
        };
        (made, evaluated.types)
    }

    /// 引数を評価し、`accepted`（`parameters` の型）と比べて `templates` の型を決める。
    fn evaluate_arguments(
        &mut self,
        list: Option<&ArgumentList>,
        parameters: &'a [Parameter],
        accepted: &[Type],
        templates: &[&'a Template],
    ) -> Evaluated {
        let arguments = list.map_or(&[][..], |list| list.arguments.as_slice());
        let (positions, complete) = positions(arguments, parameters);
        let mut types: Vec<Option<Type>> = vec![None; arguments.len()];
        let expected = |at: usize| {
            let accepted = accepted.get(positions[at]?)?;
            is_closure(arguments[at].value()).then(|| callable_parameters(accepted))?
        };
        // 後の引数から決まる型引数を受け取るクロージャは、後で評価する（`array_map` など）。
        let waits = |at: &usize| {
            let is_open = expected(*at).is_some_and(|t| t.iter().any(Type::has_placeholders));
            let mut later = arguments[at + 1..].iter();
            is_open && later.any(|argument| !is_closure(argument.value()))
        };
        let mut order: Vec<usize> = (0..arguments.len()).collect();
        order.sort_by_key(waits);
        for at in order {
            if let Some(expected) = expected(at) {
                let inferred = self.infer(
                    &positions, &types, complete, parameters, accepted, templates,
                );
                let mut context = self.context(None, None);
                context.templates = templates.to_vec();
                context.inferred = Some(inferred);
                let expected = expected.iter().map(|t| context.resolve(t)).collect();
                self.expected = expected;
            }
            types[at] = Some(self.expression(arguments[at].value()));
        }
        let inferred = self.infer(
            &positions, &types, complete, parameters, accepted, templates,
        );
        let passed = parameters.iter().enumerate().map(|(at, parameter)| {
            let given = positions.iter().position(|position| *position == Some(at));
            match given {
                Some(given) if !parameter.variadic => types[given].clone().unwrap_or_default(),
                None if complete => parameter.default.as_deref().cloned().unwrap_or_default(),
                _ => Type::Missing,
            }
        });
        let passed = passed.collect();
        Evaluated {
            inferred,
            passed,
            types: types.into_iter().map(Option::unwrap_or_default).collect(),
        }
    }

    /// ここまでに評価した引数（`types`）から決まる、`templates` の型。
    fn infer(
        &self,
        positions: &[Option<usize>],
        types: &[Option<Type>],
        complete: bool,
        parameters: &[Parameter],
        accepted: &[Type],
        templates: &[&Template],
    ) -> Vec<Type> {
        let mut found = vec![Vec::new(); templates.len()];
        if templates.is_empty() {
            return Vec::new();
        }
        let mut bind = |name: &str, r#type: Type| {
            if let Some(at) = templates.iter().position(|t| *t.name == *name) {
                found[at].push(r#type);
            }
        };
        for (position, r#type) in positions.iter().zip(types) {
            if let (Some(position), Some(r#type)) = (position, r#type) {
                self.unify(&accepted[*position], r#type, &mut bind);
            }
        }
        for (at, parameter) in parameters.iter().enumerate() {
            let is_given = positions.contains(&Some(at));
            if let Some(default) = &parameter.default
                && !is_given
                && complete
            {
                self.unify(&accepted[at], default, &mut bind);
            }
        }
        found.into_iter().map(Type::known_union).collect()
    }

    /// `written` の型の引数に `given` を渡したときの、型引数の型を `bind` に知らせる。
    fn unify(&self, written: &Type, given: &Type, bind: &mut dyn FnMut(&str, Type)) {
        if !written.has_placeholders() {
            return;
        }
        if *given == Type::Missing {
            // ほかの引数から分かっても、この引数の分は分からない。
            return unknown(written, bind);
        }
        match written {
            Type::Template(name) => bind(
                name,
                match given.generalize() {
                    Type::Void => Type::Null,
                    given => given,
                },
            ),
            Type::Nullable(_) | Type::Union(_) => self.unify_members(written, given, bind),
            Type::Intersection(types) => {
                types.iter().for_each(|t| self.unify(t, given, bind));
            }
            _ => {
                for given in members(given) {
                    if self.has_shape(written, given) {
                        self.unify_shape(written, given, bind);
                    }
                }
            }
        }
    }

    /// 渡した型の要素を、合併のどれに当たるかに分ける。どれにも当たらないものが、型引数だけの要素のもの。
    fn unify_members(&self, written: &Type, given: &Type, bind: &mut dyn FnMut(&str, Type)) {
        let written = members(written);
        let bare: Vec<_> = written
            .iter()
            .filter(|t| matches!(t, Type::Template(_)))
            .collect();
        for given in members(given) {
            let mut shapes = written.iter().filter(|t| self.has_shape(t, given));
            if let Some(shape) = shapes.next() {
                self.unify(shape, given, bind);
                continue;
            }
            let mut fixed = written.iter().filter(|t| !t.has_placeholders());
            if fixed.any(|t| self.is_of(given, t) == Some(true)) {
                continue;
            }
            match &bare[..] {
                [only] => self.unify(only, given, bind),
                // どちらに入るかは決まらない。
                several => several.iter().for_each(|t| unknown(t, bind)),
            }
        }
    }

    /// 型引数のほかは、`given` が `written` に当てはまるか。
    fn has_shape(&self, written: &Type, given: &Type) -> bool {
        if !written.has_placeholders() {
            return false;
        }
        match written {
            Type::Array { .. } | Type::ArrayLiteral(_) => given.is_array(),
            Type::TypedIterable { .. } => {
                given.is_array()
                    || matches!(given, Type::TypedIterable { .. })
                    || self.iterated(given).1.is_defined()
            }
            Type::Class { name, .. } => given
                .class_name()
                .is_some_and(|given| self.is_a(given, name) == Some(true)),
            Type::Closure { .. } => given.class_name().is_some_and(|name| **name == *"Closure"),
            Type::TypedCallable { .. } => match given {
                Type::Closure { .. } | Type::TypedCallable { .. } => true,
                Type::StringLiteral(name) => {
                    let name = name.trim_start_matches('\\');
                    self.index.function(name).is_some() || name.contains("::")
                }
                other => self.invoke(other).is_defined(),
            },
            Type::TemplateClassString(_) => match given {
                Type::ClassString(_) => true,
                Type::StringLiteral(name) => self.is_class_name(name),
                _ => false,
            },
            _ => false,
        }
    }

    fn unify_shape(&self, written: &Type, given: &Type, bind: &mut dyn FnMut(&str, Type)) {
        // 空の配列からは、何も決まらない。
        if matches!(given, Type::ArrayLiteral(items) if items.is_empty()) {
            return;
        }
        match written {
            Type::Array { key, value } | Type::TypedIterable { key, value } => {
                let (given_key, given_value) = self.iterated(given);
                if let Some(key) = key {
                    self.unify(key, &given_key, bind);
                }
                self.unify(value, &given_value, bind);
            }
            Type::ArrayLiteral(items) => {
                for (key, value) in items.iter() {
                    self.unify(value, &given.at(key), bind);
                }
            }
            Type::Class { name, arguments } => {
                let (class, given) = match given {
                    Type::Class { name, arguments } => (name, &arguments[..]),
                    other => match other.class_name() {
                        Some(name) => (name, &[][..]),
                        None => return,
                    },
                };
                let wanted = |class: &str| class.eq_ignore_ascii_case(name);
                let found = self.index.find_arguments(class, given, &wanted);
                let found = found.unwrap_or_default();
                for (at, argument) in arguments.iter().enumerate() {
                    self.unify(argument, found.get(at).unwrap_or(&Type::Missing), bind);
                }
            }
            Type::Closure { returned, .. } | Type::TypedCallable { returned, .. } => {
                self.unify(returned, &self.invoke(given), bind);
            }
            Type::TemplateClassString(name) => {
                bind(
                    name,
                    match given {
                        Type::ClassString(Some(class)) => Type::class(class),
                        Type::StringLiteral(class) => Type::class(class.trim_start_matches('\\')),
                        _ => Type::Missing,
                    },
                );
            }
            _ => {}
        }
    }

    fn is_class_name(&self, name: &str) -> bool {
        self.index.class(name.trim_start_matches('\\')).is_some()
    }

    /// `value` が `wanted` の値か。値によって変わるか、分からなければ `None`。
    fn is_of(&self, value: &Type, wanted: &Type) -> Option<bool> {
        let agreed = |mut answers: Vec<Option<bool>>| {
            answers.dedup();
            match answers[..] {
                [answer] => answer,
                _ => None,
            }
        };
        match (value, wanted) {
            (Type::Missing, _) | (_, Type::Missing) => return None,
            (_, Type::Mixed) => return Some(true),
            (Type::Mixed, _) => return None,
            (Type::Nullable(_) | Type::Union(_), _) => {
                let members = members(value).into_iter();
                return agreed(members.map(|t| self.is_of(t, wanted)).collect());
            }
            (_, Type::Nullable(_) | Type::Union(_)) => {
                let members = members(wanted).into_iter();
                let answers: Vec<_> = members.map(|t| self.is_of(value, t)).collect();
                return if answers.contains(&Some(true)) {
                    Some(true)
                } else {
                    agreed(answers)
                };
            }
            _ if value == wanted => return Some(true),
            _ => {}
        }
        let (Some(kind), Some(wanted_kind)) = (Kind::of(value), Kind::of(wanted)) else {
            return None;
        };
        if kind != wanted_kind {
            return Some(false);
        }
        match (value, wanted) {
            (_, Type::Bool | Type::Int | Type::Float | Type::String | Type::Object) => Some(true),
            // どんな要素の配列でもある。
            (Type::ArrayLiteral(items), Type::Array { .. }) if items.is_empty() => None,
            (_, Type::Array { key, value: item }) => {
                let wanted = [
                    (value.value_type(), Some(item)),
                    (value.key_type(), key.as_ref()),
                ];
                let written = wanted.iter().filter_map(|(given, wanted)| {
                    let wanted = wanted.filter(|t| t.is_defined())?;
                    Some(self.is_of(given, wanted))
                });
                let answers: Vec<_> = written.collect();
                if answers.contains(&Some(false)) {
                    Some(false)
                } else if answers.contains(&None) {
                    None
                } else {
                    Some(true)
                }
            }
            (Type::StringLiteral(name), Type::ClassString(None)) => Some(self.is_class_name(name)),
            (Type::ClassString(_), Type::ClassString(None)) => Some(true),
            (Type::ClassString(Some(name)), Type::ClassString(Some(wanted))) => {
                self.is_a(name, wanted)
            }
            (Type::StringLiteral(name), Type::ClassString(Some(wanted))) => {
                if self.is_class_name(name) {
                    self.is_a(name.trim_start_matches('\\'), wanted)
                } else {
                    Some(false)
                }
            }
            _ if value.class_name().is_some() => {
                let (value, wanted) = (value.class_name()?, wanted.class_name()?);
                match self.is_a(value, wanted) {
                    // 子クラスが、`wanted` でもあることがある。
                    Some(false) if !self.are_separate(value, wanted) => None,
                    answer => answer,
                }
            }
            // リテラルどうしは、値が違う。
            _ if value.scalar().is_some() && wanted.scalar().is_some() => Some(false),
            _ => None,
        }
    }

    /// 両方のものであるオブジェクトを作れないか。
    fn are_separate(&self, left: &str, right: &str) -> bool {
        let is_class = |name: &str| {
            let class = self.index.class(name);
            class.is_some_and(|c| matches!(c.kind, ClassKind::Class | ClassKind::Enum))
        };
        is_class(left) && is_class(right) && self.is_a(right, left) == Some(false)
    }

    /// `foreach` で回したときの、キーと値の型。
    pub(super) fn iterated(&self, r#type: &Type) -> (Type, Type) {
        self.iterate(r#type, 0)
    }

    fn iterate(&self, r#type: &Type, depth: usize) -> (Type, Type) {
        match r#type {
            // 要素は型宣言に書けず、ループで組み立てる配列では、入れたものを追いきれない。
            _ if self.checked => Default::default(),
            Type::Class { name, arguments } => self.iterate_class(name, arguments, r#type, depth),
            Type::Nullable(inner) => self.iterate(inner, depth),
            Type::Union(types) if types.iter().any(|t| t.class_name().is_some()) => {
                let types = types.iter().filter(|t| **t != Type::Null);
                let (keys, values): (Vec<_>, Vec<_>) =
                    types.map(|t| self.iterate(t, depth)).unzip();
                (Type::known_union(keys), Type::known_union(values))
            }
            Type::Intersection(types) => {
                let mut types = types.iter().map(|t| self.iterate(t, depth));
                types
                    .find(|(_, value)| value.is_defined())
                    .unwrap_or_default()
            }
            other => (other.key_type(), other.value_type()),
        }
    }

    fn iterate_class(
        &self,
        name: &str,
        arguments: &[Type],
        object: &Type,
        depth: usize,
    ) -> (Type, Type) {
        let found = self.index.find_arguments(name, arguments, &is_traversable);
        let found = match &found.unwrap_or_default()[..] {
            [value] => (Type::Missing, value.clone()),
            [key, value, ..] => (key.clone(), value.clone()),
            [] => Default::default(),
        };
        if let Some(element) = found.1.class_name()
            && self.index.is_subclass(name, "Iterator")
        {
            // 値は `current` の戻り値なので、宣言と別のクラスの型引数は、書き誤り。継承した docblock は、
            // その型引数で書いてあるので使わない。
            let current = self.index.method(name, "current");
            let declared = current.map(|current| &current.member.returned);
            if let Some(declared @ Type::Class { name: current, .. }) = declared
                && self.is_a(current, element) == Some(false)
                && self.are_separate(current, element)
            {
                return (found.0, declared.clone());
            }
        }
        if found.1.is_defined() || depth >= MAX_ITERATORS {
            return found;
        }
        // 型引数がなければ、`foreach` が呼ぶメソッドから決める。
        let returned = |method: &str| {
            let method = self.find_method(object, None, method);
            method.map_or(Type::Missing, |method| method.r#type)
        };
        if self.index.is_subclass(name, "IteratorAggregate") {
            self.iterate(&returned("getIterator"), depth + 1)
        } else if self.index.is_subclass(name, "Iterator") {
            (returned("key"), returned("current"))
        } else {
            found
        }
    }
}

/// 評価した引数。
struct Evaluated {
    /// 引数のそれぞれの型。
    types: Vec<Type>,
    /// 型引数のそれぞれの型。
    inferred: Vec<Type>,
    /// 宣言の引数のそれぞれに渡した型。省いたものは既定値の型。
    passed: Vec<Type>,
}

/// 同じ値になりえない、型の大まかな種類。
#[derive(PartialEq, Eq)]
enum Kind {
    Null,
    Bool,
    Int,
    Float,
    String,
    Array,
    Object,
}

impl Kind {
    fn of(r#type: &Type) -> Option<Self> {
        Some(match r#type {
            Type::Null | Type::Void => Self::Null,
            Type::Bool | Type::BoolLiteral(_) => Self::Bool,
            Type::Int | Type::IntLiteral { .. } => Self::Int,
            Type::Float | Type::FloatLiteral(_) => Self::Float,
            Type::String | Type::StringLiteral(_) | Type::ClassString(_) => Self::String,
            Type::Array { .. } | Type::ArrayLiteral(_) => Self::Array,
            Type::Class { .. } | Type::Closure { .. } | Type::EnumCase { .. } | Type::Object => {
                Self::Object
            }
            _ => return None,
        })
    }
}

/// 合併の要素。合併でなければ、それ自身だけ。
fn members(r#type: &Type) -> Vec<&Type> {
    match r#type {
        Type::Union(types) => types.iter().flat_map(members).collect(),
        Type::Nullable(inner) => std::iter::once(&Type::Null).chain(members(inner)).collect(),
        other => vec![other],
    }
}

/// 条件つきの型の、すべての枝。
fn branches(r#type: &Type) -> Vec<&Type> {
    match r#type {
        Type::Conditional(conditional) => {
            let either = [&conditional.then, &conditional.otherwise];
            either.into_iter().flat_map(branches).collect()
        }
        other => vec![other],
    }
}

/// `written` の中の型引数は、どれも分からないとする。
fn unknown(written: &Type, bind: &mut dyn FnMut(&str, Type)) {
    let names = RefCell::new(Vec::new());
    let _ = written.replaced(&|open| {
        if let Type::Template(name) = open {
            names.borrow_mut().push(name.clone());
        }
        None
    });
    for name in names.into_inner() {
        bind(&name, Type::Missing);
    }
}

pub(super) fn is_closure(expression: &Expression) -> bool {
    matches!(
        expression,
        Expression::Closure(_) | Expression::ArrowFunction(_)
    )
}

fn has_closure(list: &ArgumentList) -> bool {
    list.arguments.iter().any(|a| is_closure(a.value()))
}

/// `written` の値として渡したクロージャが受け取るもの。2 つ以上の形があれば、どれか分からない。
fn callable_parameters(written: &Type) -> Option<&[Type]> {
    let mut found = members(written).into_iter().filter_map(|t| match t {
        Type::Closure { parameters, .. } | Type::TypedCallable { parameters, .. } => {
            Some(&parameters[..])
        }
        _ => None,
    });
    let first = found.next()?;
    found.all(|other| other == first).then_some(first)
}

/// 引数のそれぞれを、宣言のどの引数に渡すか。2 つ目は、省いた引数がどれかも分かるか。
fn positions(arguments: &[Argument], parameters: &[Parameter]) -> (Vec<Option<usize>>, bool) {
    let mut complete = true;
    let positions = arguments
        .iter()
        .enumerate()
        .map(|(at, argument)| match argument {
            Argument::Positional(argument) => {
                // 展開した後の引数の位置は分からない。
                complete &= argument.ellipsis.is_none();
                let variadic = parameters.len().checked_sub(1);
                let variadic = variadic.filter(|last| parameters[*last].variadic && at >= *last);
                let position = variadic.or_else(|| (at < parameters.len()).then_some(at));
                position.filter(|_| argument.ellipsis.is_none())
            }
            Argument::Named(argument) => {
                let name = text(argument.name.value);
                parameters.iter().position(|p| *p.name == *name)
            }
        });
    (positions.collect(), complete)
}
