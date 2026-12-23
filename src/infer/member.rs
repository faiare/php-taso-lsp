// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! 関数の呼び出しと、クラスのメンバー。

use mago_syntax::cst::{
    Access, Argument, ArgumentList, Call, ClassLikeConstantSelector, ClassLikeMemberSelector,
    Expression, Identifier, Variable,
};

use super::functions::Arguments;
use super::narrow::{Assertion, PROPERTY};
use super::{Analyzer, Symbol};
use crate::index::{Assert, Class, ClassKind, Found, Function, Parameter};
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
        let (member, null_safe_object) = match call {
            Call::Function(call) => {
                let Expression::Identifier(name) = call.function else {
                    let callee = self.expression(call.function);
                    self.arguments(&call.argument_list);
                    return (self.invoke(&callee), Vec::new());
                };
                let builtin = self.builtin(call);
                let arguments = self.function_arguments(call, builtin.as_deref());
                self.observer
                    .call(TextRange::of(call), &written(name), &arguments);
                if written(name).eq_ignore_ascii_case("extract") {
                    self.scope.has_unknown_names = true;
                }
                let mut member = self.named_function(name);
                let list = &call.argument_list;
                let arguments = self.argument_types(list, arguments);
                let arguments = Arguments::new(list, &arguments, member.parameters());
                let mut reference = None;
                let mut assertions = Vec::new();
                if let (Some(name), Some(arguments)) = (&builtin, &arguments) {
                    if let Some(returned) = self.builtin_return(name, arguments) {
                        member.r#type = returned;
                    }
                    reference = self.builtin_reference(name, arguments);
                    assertions.extend(self.builtin_assertion(name, arguments));
                }
                if let Some(arguments) = &arguments {
                    assertions.extend(asserted(&member, None, arguments));
                }
                self.pass_references(list, &member, reference.as_ref());
                return (member.r#type, assertions);
            }
            Call::Method(call) => {
                let object = self.expression(call.object);
                (self.method(&object, None, &call.method), None)
            }
            Call::NullSafeMethod(call) => {
                let object = self.expression(call.object);
                (self.method(&object, None, &call.method), Some(object))
            }
            Call::StaticMethod(call) => (self.static_method(call.class, &call.method), None),
        };
        let list = call.get_argument_list();
        let arguments = self.arguments(list);
        self.pass_references(list, &member, None);
        if let Some(object) = null_safe_object {
            // 呼ばれないことがあるので、何も確かめたことにならない。
            return (null_safe(&object, member.r#type), Vec::new());
        }
        let object = match call {
            Call::Method(call) => Some(call.object),
            _ => None,
        };
        let arguments = Arguments::new(list, &arguments, member.parameters());
        let assertions = arguments.map_or_else(Vec::new, |arguments| {
            asserted(&member, object, &arguments).collect()
        });
        (member.r#type, assertions)
    }

    /// 名前で呼ぶ関数。
    pub(super) fn named_function(&mut self, name: &Identifier) -> Member<'a> {
        let candidates = self.names.function(name);
        let found = candidates.iter().find_map(|name| self.find_function(name));
        let member = found.unwrap_or_default();
        let written = written(name);
        let last = written.rsplit('\\').next().unwrap_or(&written);
        self.observer
            .reference(TextRange::of(name).last(last.len()), member.symbol.as_ref());
        member
    }

    pub(super) fn find_function(&self, name: &str) -> Option<Member<'a>> {
        let function = self.index.function(name)?;
        let symbol = Symbol::Function(function.name.clone());
        Some(Member {
            r#type: self.returned(function, &function.returned, &symbol),
            callable: Some(Callable {
                types: function
                    .parameters
                    .iter()
                    .map(|p| p.r#type.clone())
                    .collect(),
                parameters: &function.parameters,
                asserts: asserts(function).to_vec(),
            }),
            symbol: Some(symbol),
        })
    }

    pub(super) fn static_method(
        &mut self,
        class: &Expression,
        selector: &ClassLikeMemberSelector,
    ) -> Member<'a> {
        let object = self.static_class(class);
        // `parent::` と `self::` は、いまのオブジェクトのまま呼ぶ。
        let forwards = matches!(class, Expression::Parent(_) | Expression::Self_(_));
        let r#static = forwards.then(|| self.this_class());
        self.method(&object, r#static.as_ref(), selector)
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
        let member = self
            .find_method(object, r#static, &text(name.value))
            .unwrap_or_default();
        self.observer
            .reference(TextRange::of(name), member.symbol.as_ref());
        member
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
            let Some(found) = self.index.method(class, name) else {
                return implicit.map(Member::from);
            };
            if !found.is_declared {
                return Some(bound(&found, &found.r#type, object).into());
            }
            let symbol = Symbol::Method {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            };
            let returned = self.returned(found.member, &found.r#type, &symbol);
            let parameters = &found.member.parameters;
            Some(Member {
                r#type: implicit.unwrap_or_else(|| bound(&found, &returned, object)),
                callable: Some(Callable {
                    types: parameters
                        .iter()
                        .map(|p| bound(&found, &p.r#type, object))
                        .collect(),
                    parameters,
                    asserts: asserts(found.member)
                        .iter()
                        .map(|assert| Assert {
                            r#type: bound(&found, &assert.r#type, object),
                            ..assert.clone()
                        })
                        .collect(),
                }),
                symbol: Some(symbol),
            })
        })
    }

    fn property(&mut self, object: &Type, name: &str, range: TextRange) -> Type {
        let member = each_class(object, &|class, object| {
            let implicit = self
                .index
                .class(class)
                .and_then(|class| enum_property(class, name));
            let Some(found) = self.index.property(class, name) else {
                return implicit.map(Member::from);
            };
            Some(Member {
                r#type: implicit.unwrap_or_else(|| bound(&found, &found.r#type, object)),
                callable: None,
                // `@property` の実際の宣言は、どこにあるか分からない。
                symbol: found.is_declared.then(|| Symbol::Property {
                    class: found.owner.name.clone(),
                    name: found.member.name.clone(),
                }),
            })
        });
        let member = member.unwrap_or_default();
        self.observer.reference(range, member.symbol.as_ref());
        member.r#type
    }

    fn instance_property(&mut self, object: &Type, selector: &ClassLikeMemberSelector) -> Type {
        let ClassLikeMemberSelector::Identifier(name) = selector else {
            self.selector(selector);
            return Type::Missing;
        };
        self.property(object, &text(name.value), TextRange::of(name))
    }

    /// `$this` のプロパティに入れた値の型を覚える。`key` は [`super::narrow::property`] の名前。
    pub(super) fn assign_property(&mut self, key: String, value: &Type) {
        let name = &key[PROPERTY.len()..];
        let this = self.scope.value("this");
        let found = this
            .class_name()
            .and_then(|class| self.index.property(class, name));
        // 宣言のないもの（`__set`）と、フックのあるものは、入れた値がそのまま残るとは限らない。
        let stored = match found {
            Some(found) if !found.member.hooked => {
                let declared = bound(&found, &found.r#type, &this);
                Some(value.stored_as(&declared)).filter(|stored| *stored != declared)
            }
            Some(_) | None => {
                self.forget_properties();
                None
            }
        };
        match stored {
            Some(stored) => self.scope.types.insert(key, stored),
            None => self.scope.types.remove(&key),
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
                self.property(&class, &name, TextRange::of(variable).last(name.len()))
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
                let exact = matches!(
                    access.class,
                    Expression::Identifier(_) | Expression::Self_(_) | Expression::Parent(_)
                );
                let member = each_class(&class, &|class, object| {
                    let found = self.index.constant(class, &written)?;
                    let r#type = if exact {
                        self.class_constant(found.member, found.user)
                    } else {
                        found.member.r#type.clone()
                    };
                    Some(Member {
                        r#type: bound(&found, &r#type, object),
                        callable: None,
                        symbol: Some(Symbol::Constant {
                            class: found.owner.name.clone(),
                            name: found.member.name.clone(),
                        }),
                    })
                });
                let member = member.unwrap_or_default();
                self.observer
                    .reference(TextRange::of(name), member.symbol.as_ref());
                member.r#type
            }
        }
    }
}

/// 見つけた関数かメンバー。
#[derive(Default)]
pub(super) struct Member<'a> {
    pub(super) symbol: Option<Symbol>,
    /// 関数とメソッドでは、戻り値の型。
    pub(super) r#type: Type,
    /// 宣言の見つかった関数とメソッドの引数。
    pub(super) callable: Option<Callable<'a>>,
}

pub(super) struct Callable<'a> {
    /// `self` と `static` を、使う場所のものにした引数の型。
    pub(super) types: Vec<Type>,
    pub(super) parameters: &'a [Parameter],
    pub(super) asserts: Vec<Assert>,
}

impl<'a> Member<'a> {
    fn parameters(&self) -> &'a [Parameter] {
        self.callable.as_ref().map_or(&[], |c| c.parameters)
    }
}

fn asserts(function: &Function) -> &[Assert] {
    let docs = function.documented.as_ref();
    docs.map_or(&[], |docs| &docs.asserts)
}

/// `@phpstan-assert` などのうち、呼び出した側の変数で確かめられること。`object` は、メソッドを呼んだもの。
fn asserted(
    member: &Member,
    object: Option<&Expression>,
    arguments: &Arguments,
) -> impl Iterator<Item = Assertion> {
    let callable = member.callable.iter();
    callable.flat_map(move |callable| {
        callable.asserts.iter().filter_map(move |assert| {
            let mut parameters = callable.parameters.iter();
            let position = parameters.position(|p| p.name == assert.target && !p.variadic);
            let argument = position.and_then(|position| arguments.get(position));
            Assertion::documented(assert, argument.map(|(value, _)| value), object)
        })
    })
}

impl From<Type> for Member<'_> {
    fn from(r#type: Type) -> Self {
        Self {
            r#type,
            ..Self::default()
        }
    }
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
            let mut callable = first.callable;
            for member in members {
                let member = member?;
                types.push(member.r#type);
                if member.symbol != symbol {
                    // どれを指すかは決まらない。
                    (symbol, callable) = (None, None);
                }
            }
            Some(Member {
                symbol,
                r#type: Type::known_union(types),
                callable,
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

/// メンバーの型の `self` と `static` を、`object` から使ったときのものにする。
pub(super) fn bound<T>(found: &Found<T>, declared: &Type, object: &Type) -> Type {
    let r#static = match object {
        Type::EnumCase { class, .. } => Type::class(class),
        other => other.clone().strip_null(),
    };
    declared.bind(&Type::class(found.user), &r#static)
}

fn null_safe(object: &Type, returned: Type) -> Type {
    if returned.is_defined() && object.is_nullable() {
        Type::join([returned, Type::Null])
    } else {
        returned
    }
}
