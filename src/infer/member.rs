// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! 関数の呼び出しと、クラスのメンバー。

use std::sync::Arc;

use mago_syntax::cst::{
    Access, Argument, ArgumentList, Call, ClassLikeConstantSelector, ClassLikeMemberSelector,
    Expression, Identifier, Variable,
};

use super::functions::Arguments;
use super::generics::{Receiver, Signature};
use super::narrow::{Assertion, PROPERTY};
use super::{Absent, Analyzer, Received, Symbol};
use crate::framework::Renders;
use crate::index::{Class, ClassKind, Found, MemberKind, Parameter, Property};
use crate::names::{text, variable_name, written};
use crate::parse::TextRange;
use crate::types::Type;

impl<'a> Analyzer<'a> {
    /// いま評価しているクラス。
    pub(super) fn this_class(&self) -> Type {
        self.class.as_deref().map_or(Type::Missing, Type::class)
    }

    pub(super) fn parent_class(&self) -> Type {
        self.class
            .as_deref()
            .and_then(|name| self.index.class(name)?.parents.first())
            .map_or(Type::Missing, |parent| Type::class(parent))
    }

    /// `new` で作るものの型。
    pub(super) fn instantiated(&mut self, class: &Expression) -> Type {
        match self.expression(class) {
            class @ Type::Class { .. } => class,
            Type::ClassString(Some(name)) => Type::class(&name),
            Type::StringLiteral(name) => Type::class(name.trim_start_matches('\\')),
            _ => Type::Object,
        }
    }

    pub(super) fn arguments(&mut self, list: &ArgumentList) -> Vec<Type> {
        list.arguments
            .iter()
            .map(|argument| match argument {
                Argument::Positional(argument) => self.expression(argument.value),
                Argument::Named(argument) => self.expression(argument.value),
            })
            .collect()
    }

    /// 呼び出した結果と、それで確かめたことになるもの。
    pub(super) fn call(&mut self, call: &Call) -> (Type, Vec<Assertion>) {
        let mut null_safe_object = None;
        let (receiver, member) = match call {
            Call::Function(call) => {
                let Expression::Identifier(name) = call.function else {
                    let callee = self.expression(call.function);
                    self.arguments(&call.argument_list);
                    return (self.invoke(&callee), Vec::new());
                };
                let builtin = self.builtin(call);
                let member = self.look_up_function(name);
                let (arguments, mut returned) =
                    self.function_arguments(call, builtin.as_deref(), &member);
                self.observer
                    .call(TextRange::of(call), &written(name), &arguments);
                if written(name).eq_ignore_ascii_case("extract") {
                    self.scope.has_unknown_names = true;
                }
                self.refer_to_function(name, &member);
                let list = &call.argument_list;
                if let Some(made) = self.framework.returned(member.symbol.as_ref(), &arguments) {
                    returned = self.unchecked(made);
                }
                let symbol = member.symbol.as_ref();
                let renders = self.framework.included(name.value());
                let renders = renders.or_else(|| self.framework.renders(symbol?));
                self.render(renders, None, (list, &arguments), member.parameters());
                let keys = self.framework.directive_keys(name.value());
                let keys = keys.or_else(|| self.framework.keys(symbol?));
                self.report_keys(keys, (list, &arguments), member.parameters());
                if name.value().starts_with(b"x-") || name.value().starts_with(b"/") {
                    self.component(name, list, &arguments);
                }
                if let Some(declared) = self.framework.declared(name.value(), &arguments) {
                    self.declare_received(declared);
                }
                if let Some((name, made)) = self.framework.injected(name.value(), &arguments) {
                    self.scope.types.insert(name, made);
                }
                self.receive(TextRange::of(name), (list, &arguments), &member, true);
                let mut assertions = self.asserted(&member, None, list, &arguments);
                let arguments = self.argument_types(list, arguments);
                let mut reference = None;
                if let Some(name) = builtin.as_ref().filter(|_| !self.checked)
                    && let Some(arguments) = Arguments::new(list, &arguments, member.parameters())
                {
                    if let Some(known) = self.builtin_return(name, &arguments) {
                        returned = known;
                    }
                    reference = self.builtin_reference(name, &arguments);
                    assertions.extend(self.builtin_assertion(name, &arguments));
                }
                self.pass_references(list, &member, reference.as_ref());
                return (returned, assertions);
            }
            Call::Method(call) => {
                let object = self.expression(call.object);
                let member = self.method(&object, None, &call.method);
                (object, member)
            }
            Call::NullSafeMethod(call) => {
                let object = self.expression(call.object);
                let member = self.method(&object, None, &call.method);
                null_safe_object = Some(object.clone());
                (object, member)
            }
            Call::StaticMethod(call) => self.static_method(call.class, &call.method),
        };
        let list = call.get_argument_list();
        let called = member.symbol.as_ref();
        let from = self.class.as_deref();
        self.framework
            .names_in(call, called, &receiver, from, &self.names)
            .report(self.observer);
        let (arguments, returned) = self.apply(list, &member);
        let renders = called.and_then(|called| self.framework.renders(called));
        let object = match call {
            Call::Method(call) => Some(call.object),
            _ => None,
        };
        self.render(renders, object, (list, &arguments), member.parameters());
        let keys = called.and_then(|called| self.framework.keys(called));
        self.report_keys(keys, (list, &arguments), member.parameters());
        let made = self.framework.returned(called, &arguments);
        let mut returned = made.map_or(returned, |made| self.unchecked(made));
        if let (None, Call::Method(call), [value, ..]) = (called, call, &*arguments)
            && let ClassLikeMemberSelector::Identifier(name) = &call.method
            && let Some(variable) = self.framework.given_by_name(&receiver, &text(name.value))
        {
            let given = [Some(&Type::StringLiteral(variable)), Some(value)];
            self.render_with(Renders::With, object, &given);
            returned = self.unchecked(receiver.clone());
        }
        let (selector, is_exact) = match call {
            Call::StaticMethod(call) => (&call.method, is_named(call.class)),
            Call::Method(call) => (&call.method, false),
            Call::NullSafeMethod(call) => (&call.method, false),
            Call::Function(_) => return (returned, Vec::new()),
        };
        self.receive(
            TextRange::of(selector),
            (list, &arguments),
            &member,
            is_exact,
        );
        self.pass_references(list, &member, None);
        if let Some(object) = null_safe_object {
            // 呼ばれないことがあるので、何も確かめたことにならない。
            return (null_safe(&object, returned), Vec::new());
        }
        let assertions = self.asserted(&member, object, list, &arguments);
        (returned, assertions)
    }

    fn receive(
        &mut self,
        range: TextRange,
        (list, types): (&ArgumentList, &[Type]),
        member: &Member,
        is_exact: bool,
    ) {
        if let (Some(called), Some(signature)) = (&member.symbol, &member.signature) {
            self.observer.received(Received {
                range,
                arguments: list.arguments.as_slice(),
                types,
                called,
                parameters: signature.parameters(),
                is_exact,
            });
        }
    }

    /// `@phpstan-assert` などのうち、呼び出した側の変数で確かめられること。`object` は、メソッドを呼んだもの。
    fn asserted(
        &self,
        member: &Member<'a>,
        object: Option<&Expression>,
        list: &ArgumentList,
        types: &[Type],
    ) -> Vec<Assertion> {
        let asserts = self.asserts(member, list, types);
        let parameters = member.parameters();
        let Some(arguments) = Arguments::new(list, types, parameters) else {
            return Vec::new();
        };
        let assertions = asserts.iter().filter_map(|assert| {
            let mut parameters = parameters.iter();
            let position = parameters.position(|p| p.name == assert.target && !p.variadic);
            let argument = position.and_then(|position| arguments.get(position));
            Assertion::documented(assert, argument.map(|(value, _)| value), object)
        });
        assertions.collect()
    }

    /// 名前で呼ぶ関数。
    pub(super) fn named_function(&mut self, name: &Identifier) -> Member<'a> {
        let member = self.look_up_function(name);
        self.refer_to_function(name, &member);
        member
    }

    fn look_up_function(&self, name: &Identifier) -> Member<'a> {
        let candidates = self.names.function(name);
        let found = candidates.iter().find_map(|name| self.find_function(name));
        found.unwrap_or_default()
    }

    fn refer_to_function(&mut self, name: &Identifier, member: &Member) {
        let written = written(name);
        let last = written.rsplit('\\').next().unwrap_or(&written);
        let range = TextRange::of(name).last(last.len());
        self.observer.reference(range, member.symbol.as_ref());
        if member.symbol.is_none() {
            let candidates = self.names.function(name);
            self.observer.absent(range, Absent::Function(&candidates));
        }
    }

    /// 型の分かっている `object` に、メンバーが見つからない。
    fn member_is_absent(&mut self, range: TextRange, object: &Type, kind: MemberKind, name: &str) {
        if object.is_defined() {
            let absent = Absent::Member { object, kind, name };
            self.observer.absent(range, absent);
        }
    }

    pub(super) fn find_function(&self, name: &str) -> Option<Member<'a>> {
        let function = self.index.function(name)?;
        let symbol = Symbol::Function(function.name.clone());
        let (known, declared) = if self.checked {
            (function.checked().unwrap_or_default(), None)
        } else {
            let docs = function.documented.as_ref();
            let declared = docs.and_then(|docs| docs.declared.clone());
            (self.index.returned(function), declared)
        };
        let returned = self.returned(function, &known, &symbol);
        let (r#type, signature) = self.signature(function, None, returned, declared);
        Some(Member {
            r#type,
            signature: Some(signature),
            symbol: Some(symbol),
            documented: None,
            model: None,
        })
    }

    /// `::` の左のクラスと、そのメソッド。
    pub(super) fn static_method(
        &mut self,
        class: &Expression,
        selector: &ClassLikeMemberSelector,
    ) -> (Type, Member<'a>) {
        let object = self.static_class(class);
        // `parent::` と `self::` は、いまのオブジェクトのまま呼ぶ。
        let forwards = matches!(class, Expression::Parent(_) | Expression::Self_(_));
        let r#static = forwards.then(|| self.this_class());
        let member = self.method(&object, r#static.as_ref(), selector);
        (object, member)
    }

    /// `object` のメソッド。`static` は、メソッドの中の `static` の指す型（なければ `object`）。
    pub(super) fn method(
        &mut self,
        object: &Type,
        r#static: Option<&Type>,
        selector: &ClassLikeMemberSelector,
    ) -> Member<'a> {
        let ClassLikeMemberSelector::Identifier(name) = selector else {
            self.selector(selector);
            return Member::default();
        };
        let range = TextRange::of(name);
        let name = text(name.value);
        let member = self.find_method(object, r#static, &name);
        if member.is_none() {
            self.member_is_absent(range, object, MemberKind::Method, &name);
        }
        let member = member.unwrap_or_default();
        self.refer_to_member(range, &member);
        member
    }

    fn refer_to_member(&mut self, range: TextRange, member: &Member) {
        self.observer.reference(range, member.symbol.as_ref());
        if member.symbol.is_none()
            && let Some(symbol) = &member.documented
        {
            self.observer.documented(range, symbol);
        }
        if let Some(model) = &member.model {
            self.observer.column(range, model, &member.r#type);
        }
    }

    pub(super) fn find_method(
        &self,
        object: &Type,
        r#static: Option<&Type>,
        name: &str,
    ) -> Option<Member<'a>> {
        each_class(object, &|class, object| {
            let object = r#static.unwrap_or(object);
            let implicit = self
                .index
                .class(class)
                .and_then(|class| enum_method(class, name));
            let found = self.index.method(class, name);
            let from = self.class.as_deref();
            let method = self.framework.method((class, name), object, from, found);
            let Some(method) = method else {
                return implicit.map(Member::from);
            };
            let receiver = receiver(&method.found, &method.object);
            let found = method.found;
            let symbol = Symbol::Method {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            };
            if !found.is_declared {
                let declared = || self.found_type(&found, &receiver);
                return Some(Member {
                    documented: Some(symbol),
                    ..self
                        .unchecked(method.returned.unwrap_or_else(declared))
                        .into()
                });
            }
            let (returned, declared) = match method.returned {
                Some(_) if self.checked => (Type::Missing, None),
                None if self.checked => {
                    let known = found.member.checked().unwrap_or_default();
                    (self.returned(found.member, &known, &symbol), None)
                }
                Some(returned) => (returned, None),
                None => (
                    self.returned(found.member, &found.r#type, &symbol),
                    found.declared,
                ),
            };
            let returned = returned.bind(&Type::class(found.user), &receiver.object);
            let (r#type, mut signature) =
                self.signature(found.member, Some(receiver), returned, declared);
            signature.supply(method.supplied);
            Some(Member {
                r#type: implicit.unwrap_or(r#type),
                signature: Some(signature),
                symbol: Some(symbol),
                documented: None,
                model: None,
            })
        })
    }

    /// `through_instance` なら、`->` で読む。
    fn property(
        &mut self,
        object: &Type,
        name: &str,
        range: TextRange,
        through_instance: bool,
    ) -> Type {
        let member = each_class(object, &|class, object| {
            let implicit = self
                .index
                .class(class)
                .and_then(|class| enum_property(class, name));
            let found = if through_instance {
                self.read_property(class, name)
            } else {
                self.index.property(class, name)
            };
            let symbol = found.as_ref().map(|found| Symbol::Property {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            });
            if through_instance
                && !found.as_ref().is_some_and(|found| found.is_declared)
                && let Some(property) = self.framework.property(class, name, object)
            {
                // `@property` は、書いた人が決めた型。
                let documented =
                    found.map(|found| self.found_type(&found, &receiver(&found, object)));
                let r#type = documented.filter(Type::is_defined);
                return Some(Member {
                    r#type: self.unchecked(r#type.unwrap_or(property.r#type)),
                    signature: None,
                    symbol: property.symbol,
                    documented: symbol,
                    model: property.model,
                });
            }
            let Some(found) = found else {
                return implicit.map(Member::from);
            };
            if self.checked {
                let known = found.member.checked().unwrap_or_default();
                let known = bound(&found, &known, &receiver(&found, object).object);
                return Some(implicit.unwrap_or(known).into());
            }
            let written = || match self.found_type(&found, &receiver(&found, object)) {
                vague @ (Type::Missing | Type::Mixed) => {
                    self.framework.value(class, name).unwrap_or(vague)
                }
                written => written,
            };
            let r#type = implicit.unwrap_or_else(written);
            // `@property` の実際の宣言は、どこにあるか分からない。
            let (symbol, documented) = if found.is_declared {
                (symbol, None)
            } else {
                (None, symbol)
            };
            Some(Member {
                r#type,
                signature: None,
                symbol,
                documented,
                model: None,
            })
        });
        if member.is_none() {
            self.member_is_absent(range, object, MemberKind::Property, name);
        }
        let member = member.unwrap_or_default();
        self.refer_to_member(range, &member);
        member.r#type
    }

    /// 実際の値と違うことのある型。確かめられる型だけを使うときは、分からないとする。
    pub(super) fn unchecked(&self, r#type: Type) -> Type {
        if self.checked { Type::Missing } else { r#type }
    }

    /// 見つけたメンバーを `receiver` から使ったときの型。
    fn found_type<T>(&self, found: &Found<'a, T>, receiver: &Receiver<'a>) -> Type {
        let written = bound(found, &found.r#type, &receiver.object);
        self.member_type(written, found.declared.as_ref(), receiver)
    }

    /// `->name` で読む、クラス `class` のプロパティの宣言。
    fn read_property(&self, class: &str, name: &str) -> Option<Found<'a, Property>> {
        let from = self.class.as_deref();
        self.framework.read_property(class, name, from)
    }

    /// `object` のプロパティ `name` の、宣言された型。
    pub(super) fn declared_property(&self, object: &Type, name: &str) -> Option<Type> {
        let found = self.read_property(object.class_name()?, name)?;
        if self.checked {
            return found.member.checked();
        }
        Some(self.found_type(&found, &receiver(&found, object)))
    }

    fn instance_property(&mut self, object: &Type, selector: &ClassLikeMemberSelector) -> Type {
        let ClassLikeMemberSelector::Identifier(name) = selector else {
            self.selector(selector);
            return Type::Missing;
        };
        self.property(object, &text(name.value), TextRange::of(name), true)
    }

    /// `$this` のプロパティに入れた値の型を覚える。`key` は [`super::narrow::property`] の名前。
    pub(super) fn assign_property(&mut self, key: String, value: &Type) {
        let name = &key[PROPERTY.len()..];
        let this = self.scope.value("this");
        let found = this
            .class_name()
            .and_then(|class| self.read_property(class, name));
        // 宣言のないもの（`__set`）と、フックのあるものは、入れた値がそのまま残るとは限らない。
        let stored = match found {
            Some(found) if !found.member.hooked => {
                let declared = self.found_type(&found, &receiver(&found, &this));
                Some(value.stored_as(&declared)).filter(|stored| *stored != declared)
            }
            Some(_) | None => {
                self.forget_properties();
                None
            }
        };
        match stored {
            Some(stored) => self.scope.types.insert(key.into(), stored),
            None => self.scope.types.remove(&*key),
        };
    }

    /// `::` の左のクラス。
    fn static_class(&mut self, class: &Expression) -> Type {
        self.expression(class).named_class()
    }

    fn selector(&mut self, selector: &ClassLikeMemberSelector) {
        match selector {
            ClassLikeMemberSelector::Variable(variable) => {
                self.variable(variable);
            }
            ClassLikeMemberSelector::Expression(selector) => {
                self.expression(selector.expression);
            }
            ClassLikeMemberSelector::Identifier(_) | ClassLikeMemberSelector::Missing(_) => {}
        }
    }

    pub(super) fn access(&mut self, access: &Access) -> Type {
        match access {
            Access::Property(property) => {
                let object = self.expression(property.object);
                self.instance_property(&object, &property.property)
            }
            Access::NullSafeProperty(access) => {
                let object = self.expression(access.object);
                let r#type = self.instance_property(&object, &access.property);
                null_safe(&object, r#type)
            }
            Access::StaticProperty(access) => {
                let class = self.static_class(access.class);
                let Variable::Direct(variable) = &access.property else {
                    self.variable(&access.property);
                    return Type::Missing;
                };
                let name = variable_name(variable);
                let range = TextRange::of(variable).last(name.len());
                self.property(&class, &name, range, false)
            }
            Access::ClassConstant(access) => {
                let class = self.static_class(access.class);
                let name = match &access.constant {
                    ClassLikeConstantSelector::Identifier(name) => name,
                    ClassLikeConstantSelector::Expression(selector) => {
                        self.expression(selector.expression);
                        return Type::Missing;
                    }
                    ClassLikeConstantSelector::Missing(_) => return Type::Missing,
                };
                let written = text(name.value);
                if written.eq_ignore_ascii_case("class") {
                    // `static::class` は、子クラスの名前のことがある。
                    let exact = !matches!(access.class, Expression::Static(_));
                    return Type::ClassString(class.class_name().filter(|_| exact).cloned());
                }
                // `static::` と `$object::` は、子クラスの定数のことがある。
                let exact = is_named(access.class);
                let member = each_class(&class, &|class, object| {
                    let found = self.index.constant(class, &written)?;
                    let r#type = if exact {
                        self.class_constant(found.member, found.user)
                    } else {
                        self.unchecked(found.member.r#type.clone())
                    };
                    Some(Member {
                        r#type: bound(&found, &r#type, &receiver(&found, object).object),
                        signature: None,
                        symbol: Some(Symbol::Constant {
                            class: found.owner.name.clone(),
                            name: found.member.name.clone(),
                        }),
                        documented: None,
                        model: None,
                    })
                });
                let range = TextRange::of(name);
                if member.is_none() {
                    self.member_is_absent(range, &class, MemberKind::Constant, &written);
                }
                let member = member.unwrap_or_default();
                self.observer.reference(range, member.symbol.as_ref());
                member.r#type
            }
        }
    }
}

/// 見つけた関数かメンバー。
#[derive(Default)]
pub(super) struct Member<'a> {
    pub(super) symbol: Option<Symbol>,
    /// `symbol` が分からないとき、`@method` か `@property` で書いたもの。
    documented: Option<Symbol>,
    /// 列の値を持つモデル。
    model: Option<Arc<str>>,
    /// 関数とメソッドでは、戻り値の型。型引数のうち、引数から決まるものは分からない。
    pub(super) r#type: Type,
    /// 宣言の見つかった関数とメソッド。
    pub(super) signature: Option<Signature<'a>>,
}

impl<'a> Member<'a> {
    fn parameters(&self) -> &'a [Parameter] {
        self.signature.as_ref().map_or(&[], Signature::parameters)
    }
}

impl From<Type> for Member<'_> {
    fn from(r#type: Type) -> Self {
        Self {
            r#type,
            ..Self::default()
        }
    }
}

/// クラスを名前で書いているか。`static` は、子クラスのことがある。
pub(super) fn is_named(class: &Expression) -> bool {
    matches!(
        class,
        Expression::Identifier(_) | Expression::Self_(_) | Expression::Parent(_)
    )
}

/// `object` のクラスのそれぞれで `find` を呼び、結果を合わせる。
///
/// null と、メンバーを持てない値は、使えたときには含まれないので除く。1 つでも分からなければ `None`。
fn each_class<'a>(
    object: &Type,
    find: &dyn Fn(&str, &Type) -> Option<Member<'a>>,
) -> Option<Member<'a>> {
    match object {
        Type::Nullable(inner) => each_class(inner, find),
        Type::Union(types) => {
            let classes = types.iter().filter(|t| {
                let scalar = matches!(t, Type::Null | Type::Void);
                !scalar && !t.is_array() && !t.is_number_or_bool()
            });
            let mut members = classes.map(|t| each_class(t, find));
            let first = members.next()??;
            let mut types = vec![first.r#type];
            let mut symbol = first.symbol;
            let mut documented = first.documented;
            let mut model = first.model;
            let mut signature = first.signature;
            for member in members {
                let member = member?;
                types.push(member.r#type);
                model = model.filter(|known| member.model.as_ref() == Some(known));
                documented = documented.filter(|known| member.documented.as_ref() == Some(known));
                if member.symbol != symbol {
                    // どれを指すかは決まらない。
                    (symbol, signature) = (None, None);
                } else if let Some(signature) = &mut signature {
                    signature.forget_receiver();
                }
            }
            Some(Member {
                symbol,
                documented,
                model,
                r#type: Type::known_union(types),
                signature,
            })
        }
        Type::Intersection(types) => types.iter().find_map(|t| each_class(t, find)),
        other => find(other.class_name()?, other),
    }
}

/// すべての列挙型にあるメソッドの戻り値。
fn enum_method(class: &Class, name: &str) -> Option<Type> {
    if class.kind != ClassKind::Enum {
        return None;
    }
    let of = Type::class(&class.name);
    match name.to_ascii_lowercase().as_str() {
        "cases" => Some(Type::array_of(of)),
        "from" if class.backing.is_some() => Some(of),
        "tryfrom" if class.backing.is_some() => Some(Type::Nullable(Box::new(of))),
        _ => None,
    }
}

/// すべての列挙型にあるプロパティ。
///
/// Phpactor は `value` をいつも `int|string` とするが、書かれた型に決まる。
fn enum_property(class: &Class, name: &str) -> Option<Type> {
    match name {
        "name" if class.kind == ClassKind::Enum => Some(Type::String),
        "value" => class.backing.clone(),
        _ => None,
    }
}

/// `found` を `object` から使うときの、`static` の指す型。
fn receiver<'a, T>(found: &Found<'a, T>, object: &Type) -> Receiver<'a> {
    Receiver {
        owner: found.owner,
        object: match object {
            Type::EnumCase { class, .. } => Type::class(class),
            other => other.clone().strip_null(),
        },
    }
}

/// メンバーの型の `self` と `static` を置き換える。
fn bound<T>(found: &Found<T>, declared: &Type, r#static: &Type) -> Type {
    declared.bind(&Type::class(found.user), r#static)
}

fn null_safe(object: &Type, returned: Type) -> Type {
    if returned.is_defined() && object.is_nullable() {
        Type::join([returned, Type::Null])
    } else {
        returned
    }
}
