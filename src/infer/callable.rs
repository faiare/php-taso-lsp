// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! クロージャと、呼び出せる値。

use mago_syntax::cst::{
    Argument, ArgumentList, ArrowFunction, Closure, Expression, PartialApplication,
    PartialArgument, PartialArgumentList, UnaryPrefix, UnaryPrefixOperator, Variable,
};

use super::member::Member;
use super::{Analyzer, Scope};
use crate::hint::hint_type;
use crate::index::Parameter;
use crate::names::{text, variable_name};
use crate::parse::TextRange;
use crate::types::{ArrayKey, Type};

impl Analyzer<'_> {
    pub(super) fn closure(&mut self, closure: &Closure) -> Type {
        let mut scope = Scope::default();
        let used = closure.use_clause.iter().flat_map(|c| c.variables.iter());
        for used in used {
            let name = variable_name(&used.variable);
            if used.ampersand.is_some() {
                // 呼ばれるときの値は、ここでの値とは限らない。
                if self.scope.declared.contains_key(&name) {
                    self.read(&used.variable);
                } else {
                    // 未定義なら、null の変数ができる。
                    self.declare(&used.variable, Type::Null);
                }
                if let Some(declared) = self.scope.declared.get(&name) {
                    scope.declared.insert(name.clone(), *declared);
                }
                scope.written.insert(name, Vec::new());
                continue;
            }
            // 外側の変数を読む。中で代入しても、外側は変わらない。
            let outer = self.read(&used.variable);
            self.observer
                .expression(TextRange::of(&used.variable), &outer);
            scope.keep(&name, &self.scope);
        }
        if closure.r#static.is_none() {
            scope.keep("this", &self.scope);
        }
        let (parameters, returned, written) = self.isolated(scope, |this| {
            let parameters = this.parameters(&closure.parameter_list);
            let returned = this.body(&closure.body);
            (
                parameters,
                returned,
                std::mem::take(&mut this.scope.written),
            )
        });
        for (name, types) in written {
            for r#type in types {
                self.scope.share(&name, r#type.generalize());
            }
        }
        let declared = closure.return_type_hint.as_ref().map(|hint| &hint.hint);
        self.closure_type(parameters, declared, returned)
    }

    pub(super) fn arrow_function(&mut self, function: &ArrowFunction) -> Type {
        let mut scope = self.scope.clone();
        // 呼ばれるまでに、プロパティは変わっていることがある。
        scope.forget_properties();
        if function.r#static.is_some() {
            scope.types.remove("this");
        }
        let (parameters, returned) = self.isolated(scope, |this| {
            let parameters = this.parameters(&function.parameter_list);
            (parameters, this.expression(function.expression))
        });
        let declared = function.return_type_hint.as_ref().map(|hint| &hint.hint);
        self.closure_type(parameters, declared, returned)
    }

    /// 戻り値が書かれていなければ、中身から求めた `returned` を使う。
    fn closure_type(
        &self,
        parameters: Vec<Type>,
        declared: Option<&mago_syntax::cst::Hint>,
        returned: Type,
    ) -> Type {
        let declared = declared.map(|hint| {
            let class = self.this_class();
            hint_type(hint, &self.names).bind(&class, &class)
        });
        let returned = match declared {
            // 書かれた `Generator` だけでは、何を渡すかが分からない。
            Some(declared) if !declared.is_plain_generator() || !returned.is_defined() => declared,
            _ => returned.generalize(),
        };
        Type::Closure {
            parameters,
            returned: Box::new(returned),
        }
    }

    /// `foo(...)` など。
    pub(super) fn partial_application(&mut self, partial: &PartialApplication) -> Type {
        let member = match partial {
            PartialApplication::Function(call) => match call.function {
                Expression::Identifier(name) => self.named_function(name),
                function => {
                    let callee = self.expression(function);
                    self.partial_arguments(&call.argument_list);
                    // クロージャを `$closure(...)` としても同じもの。
                    return match callee {
                        Type::Closure { .. } if partial.is_first_class_callable() => callee,
                        _ => Type::class("Closure"),
                    };
                }
            },
            PartialApplication::Method(call) => {
                let object = self.expression(call.object);
                self.method(&object, None, &call.method)
            }
            PartialApplication::StaticMethod(call) => self.static_method(call.class, &call.method),
        };
        let list = partial.get_argument_list();
        self.partial_arguments(list);
        match member.callable {
            Some(parameters) if list.is_first_class_callable() => Type::Closure {
                parameters: parameters.types,
                returned: Box::new(member.r#type),
            },
            _ => Type::class("Closure"),
        }
    }

    pub(super) fn partial_arguments(&mut self, list: &PartialArgumentList) {
        for argument in &list.arguments {
            match argument {
                PartialArgument::Positional(argument) => self.expression(argument.value),
                PartialArgument::Named(argument) => self.expression(argument.value),
                _ => continue,
            };
        }
    }

    /// `callee` を呼んだ結果。
    pub(super) fn invoke(&self, callee: &Type) -> Type {
        let method = |object: &Type, name: &str| {
            self.find_method(object, None, name)
                .map_or(Type::Missing, |member| member.r#type)
        };
        match callee {
            Type::Closure { returned, .. } => (**returned).clone(),
            Type::Class { .. } | Type::EnumCase { .. } => method(callee, "__invoke"),
            Type::Nullable(inner) => self.invoke(inner),
            Type::Union(types) => {
                let callable = types.iter().filter(|t| **t != Type::Null);
                Type::known_union(callable.map(|t| self.invoke(t)))
            }
            Type::StringLiteral(name) => {
                let name = name.trim_start_matches('\\');
                match name.split_once("::") {
                    Some((class, name)) => method(&Type::class(class), name),
                    None => self
                        .find_function(name)
                        .map_or(Type::Missing, |member| member.r#type),
                }
            }
            // `[$object, 'method']`・`[Foo::class, 'method']`
            Type::ArrayLiteral(items) if items.len() == 2 => {
                let class = callee.at(&ArrayKey::Int(0)).named_class();
                match callee.at(&ArrayKey::Int(1)) {
                    Type::StringLiteral(name) => method(&class, &name),
                    _ => Type::Missing,
                }
            }
            _ => Type::Missing,
        }
    }

    /// 参照で渡した引数には、呼び出しの中で値が入る。
    pub(super) fn pass_references(&mut self, list: &ArgumentList, member: &Member) {
        let Some(callable) = &member.callable else {
            return;
        };
        let declared = callable.parameters;
        for (position, argument) in list.arguments.iter().enumerate() {
            let parameter = match argument {
                // 展開した後の引数の位置は分からない。
                Argument::Positional(argument) if argument.ellipsis.is_some() => return,
                Argument::Positional(_) => declared
                    .get(position)
                    .or_else(|| declared.last().filter(|last| last.variadic)),
                Argument::Named(argument) => {
                    let name = text(argument.name.value);
                    declared.iter().find(|p| *p.name == *name)
                }
            };
            let Some(Parameter {
                by_reference: true,
                r#type,
                ..
            }) = parameter
            else {
                continue;
            };
            if let Expression::Variable(_)
            | Expression::ArrayAccess(_)
            | Expression::ArrayAppend(_)
            | Expression::Access(_) = argument.value()
            {
                self.assign(argument.value(), r#type.clone());
            }
        }
    }

    /// `&$a` の後は、どこから値が変わるか分からない。
    pub(super) fn share_reference(&mut self, target: &Expression) {
        match target {
            Expression::Variable(Variable::Direct(variable)) => {
                self.scope.share(&variable_name(variable), Type::Missing);
            }
            Expression::ArrayAccess(access) => self.share_reference(access.array),
            Expression::ArrayAppend(append) => self.share_reference(append.array),
            Expression::Access(_) => {
                if let Some(key) = this_property(target) {
                    self.scope.share(&key, Type::Missing);
                }
            }
            _ => {}
        }
    }
}

/// `&` を付けた式の、中身。
pub(super) fn referenced<'a>(expression: &Expression<'a>) -> Option<&'a Expression<'a>> {
    match expression {
        Expression::UnaryPrefix(UnaryPrefix {
            operator: UnaryPrefixOperator::Reference(_),
            operand,
        }) => Some(operand),
        _ => None,
    }
}

/// `$this->name` なら、その値を持つ名前。
pub(super) fn this_property(expression: &Expression) -> Option<String> {
    use mago_syntax::cst::{Access, ClassLikeMemberSelector};

    let Expression::Access(Access::Property(access)) = expression else {
        return None;
    };
    let Expression::Variable(Variable::Direct(object)) = access.object else {
        return None;
    };
    let ClassLikeMemberSelector::Identifier(name) = &access.property else {
        return None;
    };
    (variable_name(object) == "this").then(|| super::property_key(&text(name.value)))
}
