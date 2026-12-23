// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! 関数の呼び出しと、クラスのメンバー。

use mago_syntax::cst::{
    Access, Argument, ArgumentList, Call, ClassLikeConstantSelector, ClassLikeMemberSelector,
    Expression, Variable,
};

use super::{Analyzer, Symbol};
use crate::index::Found;
use crate::names::{text, variable_name, written};
use crate::parse::TextRange;
use crate::types::Type;

impl Analyzer<'_> {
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

    pub(super) fn call(&mut self, call: &Call) -> Type {
        match call {
            Call::Function(call) => {
                let Expression::Identifier(name) = call.function else {
                    self.expression(call.function);
                    self.arguments(&call.argument_list);
                    return Type::Missing;
                };
                let arguments = self.function_arguments(call);
                let written = written(name);
                self.observer
                    .call(TextRange::of(call), &written, &arguments);

                let candidates = self.names.function(name);
                let function = candidates.iter().find_map(|name| self.index.function(name));
                let symbol = function.map(|function| Symbol::Function(function.name.clone()));
                let last = written.rsplit('\\').next().unwrap_or(&written);
                self.observer
                    .reference(TextRange::of(name).last(last.len()), symbol.as_ref());
                function.map_or(Type::Missing, |function| function.returned.clone())
            }
            Call::Method(call) => {
                let object = self.expression(call.object);
                let returned = self.method(&object, &object, &call.method);
                self.arguments(&call.argument_list);
                returned
            }
            Call::NullSafeMethod(call) => {
                let object = self.expression(call.object);
                let returned = self.method(&object, &object, &call.method);
                self.arguments(&call.argument_list);
                null_safe(&object, returned)
            }
            Call::StaticMethod(call) => {
                let class = self.static_class(call.class);
                // `parent::` と `self::` は、いまのオブジェクトのまま呼ぶ。
                let forwards = matches!(call.class, Expression::Parent(_) | Expression::Self_(_));
                let r#static = if forwards {
                    self.this_class()
                } else {
                    class.clone()
                };
                let returned = self.method(&class, &r#static, &call.method);
                self.arguments(&call.argument_list);
                returned
            }
        }
    }

    /// `class` のメソッドを呼んだ結果。`static` は、メソッドの中の `static` の指す型。
    fn method(
        &mut self,
        class: &Type,
        r#static: &Type,
        selector: &ClassLikeMemberSelector,
    ) -> Type {
        let ClassLikeMemberSelector::Identifier(name) = selector else {
            self.selector(selector);
            return Type::Missing;
        };
        let index = self.index;
        let found = receivers(class)
            .into_iter()
            .find_map(|class| index.method(class, &text(name.value)));
        let symbol = declared(found.as_ref()).map(|found| Symbol::Method {
            class: found.owner.name.clone(),
            name: found.member.name.clone(),
        });
        self.observer
            .reference(TextRange::of(name), symbol.as_ref());
        found.map_or(Type::Missing, |found| bound(&found, r#static))
    }

    fn property(&mut self, object: &Type, name: &str, range: TextRange) -> Type {
        let index = self.index;
        let found = receivers(object)
            .into_iter()
            .find_map(|class| index.property(class, name));
        let symbol = declared(found.as_ref()).map(|found| Symbol::Property {
            class: found.owner.name.clone(),
            name: found.member.name.clone(),
        });
        self.observer.reference(range, symbol.as_ref());
        found.map_or(Type::Missing, |found| bound(&found, object))
    }

    fn instance_property(&mut self, object: &Type, selector: &ClassLikeMemberSelector) -> Type {
        let ClassLikeMemberSelector::Identifier(name) = selector else {
            self.selector(selector);
            return Type::Missing;
        };
        self.property(object, &text(name.value), TextRange::of(name))
    }

    /// `::` の左のクラス。
    fn static_class(&mut self, class: &Expression) -> Type {
        match self.expression(class) {
            Type::ClassString(Some(name)) => Type::class(&name),
            Type::StringLiteral(name) => Type::class(name.trim_start_matches('\\')),
            other => other,
        }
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
            Access::Property(access) => {
                let object = self.expression(access.object);
                self.instance_property(&object, &access.property)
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
                let index = self.index;
                let found = receivers(&class)
                    .into_iter()
                    .find_map(|class| index.constant(class, &written));
                let symbol = found.as_ref().map(|found| Symbol::Constant {
                    class: found.owner.name.clone(),
                    name: found.member.name.clone(),
                });
                self.observer
                    .reference(TextRange::of(name), symbol.as_ref());
                found.map_or(Type::Missing, |found| bound(&found, &class))
            }
        }
    }
}

/// メンバーを探すクラス。null のことがある値も、呼べたときはクラスのもの。
///
/// 交差型では、どれか 1 つが持っていればよい。
fn receivers(object: &Type) -> Vec<&str> {
    match object {
        Type::Nullable(inner) => receivers(inner),
        Type::Intersection(types) => types.iter().flat_map(receivers).collect(),
        other => other.class_name().map(|name| &**name).into_iter().collect(),
    }
}

/// 名前の指すものとして答えられるメンバー。docblock だけのものは、型にだけ使う。
fn declared<'a, 'b, T>(found: Option<&'b Found<'a, T>>) -> Option<&'b Found<'a, T>> {
    found.filter(|found| found.is_declared)
}

/// メンバーの型の `static` を、`object` から使ったときのものにする。
fn bound<T>(found: &Found<T>, object: &Type) -> Type {
    let r#static = object.clone().strip_null();
    found.r#type.bind(&Type::SelfClass, &r#static)
}

fn null_safe(object: &Type, returned: Type) -> Type {
    if returned.is_defined() && object.is_nullable() {
        Type::join([returned, Type::Null])
    } else {
        returned
    }
}
