// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! 式の型。
//!
//! 実行した結果と食い違う規則（`1 + 1.5` を整数とする、`+=` の後も元の型のままにするなど）は、
//! PHP の動作に合わせて直している。

use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

use mago_syntax::cst::{
    Access, Argument, ArgumentList, ArrayElement, Assignment, AssignmentOperator, Binary,
    BinaryOperator, Call, ClassLikeConstantSelector, ClassLikeMemberSelector, CompositeString,
    Construct, Expression, Literal, MatchArm, PartialArgument, StringPart, UnaryPostfixOperator,
    UnaryPrefixOperator, Variable,
};

use super::{Analyzer, Env, join, variable_name};
use crate::names::{text, written};
use crate::php_value::{Arithmetic, Scalar, arithmetic};
use crate::types::{ArrayKey, Type};

/// 代入の演算子を含む、2 つの値の演算。
#[derive(Clone, Copy)]
enum Operation {
    Arithmetic(Arithmetic),
    Concat,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
    Coalesce,
}

impl Analyzer<'_> {
    pub(super) fn expression(&mut self, expression: &Expression) -> Type {
        match expression {
            Expression::Parenthesized(inner) => self.expression(inner.expression),
            Expression::Literal(literal) => literal_type(literal),
            Expression::CompositeString(string) => {
                self.composite_string(string);
                Type::String
            }
            Expression::Variable(variable) => self.variable(variable),
            Expression::Binary(binary) => self.binary(binary),
            Expression::UnaryPrefix(unary) => self.prefix(&unary.operator, unary.operand),
            Expression::UnaryPostfix(unary) => {
                let by = match unary.operator {
                    UnaryPostfixOperator::PostIncrement(_) => Arithmetic::Add,
                    UnaryPostfixOperator::PostDecrement(_) => Arithmetic::Subtract,
                };
                // 式の値は変える前のものだが、Phpactor に合わせて後のものを答える。
                self.step(unary.operand, by)
            }
            Expression::Assignment(assignment) => self.assignment(assignment),
            Expression::Conditional(conditional) => {
                self.conditional(conditional.condition, conditional.then, conditional.r#else)
            }
            Expression::Array(array) => self.array(array.elements.iter()),
            Expression::LegacyArray(array) => self.array(array.elements.iter()),
            Expression::ArrayAccess(access) => {
                let array = self.expression(access.array);
                let index = self.expression(access.index);
                match ArrayKey::from_type(&index) {
                    Some(key) => array.at(&key),
                    None if matches!(array, Type::String | Type::StringLiteral(_)) => Type::String,
                    None => array.value_type(),
                }
            }
            Expression::Instantiation(new) => {
                let class = self.instantiated(new.class);
                if let Some(arguments) = &new.argument_list {
                    self.arguments(arguments);
                }
                class
            }
            Expression::AnonymousClass(class) => {
                for argument in class
                    .argument_list
                    .iter()
                    .flat_map(|list| list.arguments.iter())
                {
                    match argument {
                        PartialArgument::Positional(argument) => self.expression(argument.value),
                        PartialArgument::Named(argument) => self.expression(argument.value),
                        _ => continue,
                    };
                }
                self.class_like("class@anonymous", class.members.as_slice());
                Type::Object
            }
            Expression::Closure(closure) => {
                let mut env = self.parameters(&closure.parameter_list);
                for used in closure
                    .use_clause
                    .iter()
                    .flat_map(|clause| clause.variables.iter())
                {
                    let name = variable_name(&used.variable);
                    let outer = self.env.get(&name).cloned().unwrap_or(Type::Missing);
                    env.insert(name, outer);
                }
                self.keep_this(&mut env);
                self.isolated(env, |this| {
                    this.statements(closure.body.statements.as_slice());
                });
                Type::class("Closure")
            }
            Expression::ArrowFunction(function) => {
                let mut env = self.env.clone();
                env.extend(self.parameters(&function.parameter_list));
                self.isolated(env, |this| {
                    this.expression(function.expression);
                });
                Type::class("Closure")
            }
            Expression::Match(r#match) => {
                self.expression(r#match.expression);
                let mut types = Vec::new();
                for arm in &r#match.arms {
                    let value = match arm {
                        MatchArm::Expression(arm) => {
                            for condition in &arm.conditions {
                                self.expression(condition);
                            }
                            arm.expression
                        }
                        MatchArm::Default(arm) => arm.expression,
                    };
                    let before = self.env.clone();
                    types.push(self.expression(value));
                    self.env = join(before, std::mem::take(&mut self.env));
                }
                types.retain(|t| *t != Type::Never);
                known_union(types)
            }
            Expression::Call(call) => self.call_expression(call),
            Expression::Access(access) => self.access(access),
            Expression::ConstantAccess(constant) => {
                // `Foo instanceof Bar` の左辺のように、クラスの名前だけを書いたもの。
                let class = self.names.class(&constant.name);
                match self.classes.get(&class.to_lowercase()) {
                    Some(name) => Type::class(name),
                    None => Type::Missing,
                }
            }
            Expression::Identifier(name) => Type::class(&self.names.class(name)),
            Expression::Self_(_) | Expression::Static(_) => {
                self.class.as_deref().map_or(Type::Missing, Type::class)
            }
            Expression::Construct(construct) => self.construct(construct),
            Expression::Throw(throw) => {
                self.expression(throw.exception);
                Type::Never
            }
            Expression::Clone(clone) => self.expression(clone.object),
            Expression::Pipe(pipe) => {
                self.expression(pipe.input);
                self.expression(pipe.callable);
                Type::Missing
            }
            Expression::ArrayAppend(append) => {
                self.expression(append.array);
                Type::Missing
            }
            _ => Type::Missing,
        }
    }

    fn keep_this(&self, env: &mut Env) {
        if let Some(this) = self.env.get("this") {
            env.insert("this".into(), this.clone());
        }
    }

    fn composite_string(&mut self, string: &CompositeString) {
        let parts = match string {
            CompositeString::ShellExecute(string) => &string.parts,
            CompositeString::Interpolated(string) => &string.parts,
            CompositeString::Document(string) => &string.parts,
        };
        for part in parts {
            match part {
                StringPart::Literal(_) => {}
                StringPart::Expression(expression) => {
                    self.expression(expression);
                }
                StringPart::BracedExpression(part) => {
                    self.expression(part.expression);
                }
            }
        }
    }

    fn variable(&mut self, variable: &Variable) -> Type {
        match variable {
            Variable::Direct(variable) => self
                .env
                .get(&variable_name(variable))
                .cloned()
                .unwrap_or(Type::Missing),
            // `${$name}` は、Phpactor に合わせて中の式の型とする。
            Variable::Indirect(variable) => self.expression(variable.expression),
            Variable::Nested(_) => Type::Missing,
        }
    }

    fn binary(&mut self, binary: &Binary) -> Type {
        use BinaryOperator as Op;

        let left = self.expression(binary.lhs);
        // 右辺は実行されないことがあるので、その中の代入は前と合わせる。
        let short_circuits = matches!(
            binary.operator,
            Op::And(_) | Op::Or(_) | Op::LowAnd(_) | Op::LowOr(_) | Op::NullCoalesce(_)
        );
        let before = short_circuits.then(|| self.env.clone());
        let right = self.expression(binary.rhs);
        if let Some(before) = before {
            self.env = join(before, std::mem::take(&mut self.env));
        }

        let operation = match binary.operator {
            Op::Addition(_) => Operation::Arithmetic(Arithmetic::Add),
            Op::Subtraction(_) => Operation::Arithmetic(Arithmetic::Subtract),
            Op::Multiplication(_) => Operation::Arithmetic(Arithmetic::Multiply),
            Op::Division(_) => Operation::Arithmetic(Arithmetic::Divide),
            Op::Modulo(_) => Operation::Arithmetic(Arithmetic::Modulo),
            Op::Exponentiation(_) => Operation::Arithmetic(Arithmetic::Power),
            Op::BitwiseAnd(_) => Operation::BitAnd,
            Op::BitwiseOr(_) => Operation::BitOr,
            Op::BitwiseXor(_) => Operation::BitXor,
            Op::LeftShift(_) => Operation::ShiftLeft,
            Op::RightShift(_) => Operation::ShiftRight,
            Op::NullCoalesce(_) => Operation::Coalesce,
            Op::StringConcat(_) => Operation::Concat,
            Op::And(_) | Op::LowAnd(_) => return logical(&left, &right, |a, b| a && b),
            Op::Or(_) | Op::LowOr(_) => return logical(&left, &right, |a, b| a || b),
            Op::LowXor(_) => return logical(&left, &right, |a, b| a != b),
            Op::Instanceof(_) if matches!(left, Type::Class(_)) => return Type::BoolLiteral(true),
            Op::Instanceof(_) => return Type::Bool,
            Op::Spaceship(_) => {
                return match compare(&left, &right) {
                    Some(Some(order)) => Type::int(order as i64),
                    _ => Type::Int,
                };
            }
            Op::Identical(_) => return identical(&left, &right, true),
            Op::NotIdentical(_) => return identical(&left, &right, false),
            Op::Equal(_)
            | Op::NotEqual(_)
            | Op::AngledNotEqual(_)
            | Op::LessThan(_)
            | Op::LessThanOrEqual(_)
            | Op::GreaterThan(_)
            | Op::GreaterThanOrEqual(_) => {
                let Some(order) = compare(&left, &right) else {
                    return Type::Bool;
                };
                return Type::BoolLiteral(match binary.operator {
                    Op::Equal(_) => order == Some(Ordering::Equal),
                    Op::LessThan(_) => order == Some(Ordering::Less),
                    Op::LessThanOrEqual(_) => order.is_some_and(Ordering::is_le),
                    Op::GreaterThan(_) => order == Some(Ordering::Greater),
                    Op::GreaterThanOrEqual(_) => order.is_some_and(Ordering::is_ge),
                    _ => order != Some(Ordering::Equal),
                });
            }
        };
        operate(operation, left, right)
    }

    fn prefix(&mut self, operator: &UnaryPrefixOperator, operand: &Expression) -> Type {
        use UnaryPrefixOperator as Op;
        match operator {
            Op::PreIncrement(_) => return self.step(operand, Arithmetic::Add),
            Op::PreDecrement(_) => return self.step(operand, Arithmetic::Subtract),
            _ => {}
        }
        let r#type = self.expression(operand);
        match operator {
            Op::Not(_) => match r#type.to_bool() {
                Type::BoolLiteral(value) => Type::BoolLiteral(!value),
                other => other,
            },
            Op::Plus(_) => operate(
                Operation::Arithmetic(Arithmetic::Multiply),
                r#type,
                Type::int(1),
            ),
            Op::Negation(_) => match r#type {
                Type::FloatLiteral(value) => Type::FloatLiteral(-value),
                other => operate(
                    Operation::Arithmetic(Arithmetic::Multiply),
                    other,
                    Type::int(-1),
                ),
            },
            Op::BitwiseNot(_) => match r#type {
                Type::IntLiteral { value, .. } => Type::int(!value),
                Type::Int | Type::Float | Type::FloatLiteral(_) => Type::Int,
                Type::String | Type::StringLiteral(_) => Type::String,
                _ => Type::Missing,
            },
            Op::ArrayCast(..) if r#type.is_array() => r#type,
            Op::ArrayCast(..) => Type::array_of(Type::Missing),
            Op::BoolCast(..) | Op::BooleanCast(..) => r#type.to_bool(),
            Op::DoubleCast(..) | Op::RealCast(..) | Op::FloatCast(..) => Type::Float,
            Op::IntCast(..) | Op::IntegerCast(..) => Type::Int,
            Op::ObjectCast(..) if matches!(r#type, Type::Class(_)) => r#type,
            Op::ObjectCast(..) => Type::Object,
            Op::UnsetCast(..) => Type::Null,
            Op::StringCast(..) | Op::BinaryCast(..) => Type::String,
            Op::VoidCast(..) => Type::Void,
            _ => r#type,
        }
    }

    /// `++` と `--`。
    fn step(&mut self, operand: &Expression, by: Arithmetic) -> Type {
        let before = self.expression(operand);
        let after = match before {
            // 文字列の `++` は数の足し算ではない（`"a"++` は `"b"`）。
            Type::String | Type::StringLiteral(_) | Type::Missing => Type::Missing,
            _ => operate(Operation::Arithmetic(by), before, Type::int(1)),
        };
        self.assign(operand, self.repeated(after.clone()));
        after
    }

    /// 元の値から計算した値は、ループの中では回ごとに変わるので、リテラルとはみなさない。
    fn repeated(&self, r#type: Type) -> Type {
        if self.loops > 0 {
            r#type.generalize()
        } else {
            r#type
        }
    }

    fn assignment(&mut self, assignment: &Assignment) -> Type {
        use AssignmentOperator as Op;
        let operation = match assignment.operator {
            Op::Assign(_) => {
                let r#type = self.expression(assignment.rhs);
                self.assign(assignment.lhs, r#type.clone());
                return r#type;
            }
            Op::Addition(_) => Operation::Arithmetic(Arithmetic::Add),
            Op::Subtraction(_) => Operation::Arithmetic(Arithmetic::Subtract),
            Op::Multiplication(_) => Operation::Arithmetic(Arithmetic::Multiply),
            Op::Division(_) => Operation::Arithmetic(Arithmetic::Divide),
            Op::Modulo(_) => Operation::Arithmetic(Arithmetic::Modulo),
            Op::Exponentiation(_) => Operation::Arithmetic(Arithmetic::Power),
            Op::Concat(_) => Operation::Concat,
            Op::BitwiseAnd(_) => Operation::BitAnd,
            Op::BitwiseOr(_) => Operation::BitOr,
            Op::BitwiseXor(_) => Operation::BitXor,
            Op::LeftShift(_) => Operation::ShiftLeft,
            Op::RightShift(_) => Operation::ShiftRight,
            Op::Coalesce(_) => Operation::Coalesce,
        };
        let left = self.expression(assignment.lhs);
        let right = self.expression(assignment.rhs);
        let mut r#type = operate(operation, left, right);
        if !matches!(operation, Operation::Coalesce) {
            r#type = self.repeated(r#type);
        }
        self.assign(assignment.lhs, r#type.clone());
        r#type
    }

    pub(super) fn assign_variable(&mut self, variable: &Variable, r#type: Type) {
        if let Variable::Direct(variable) = variable {
            self.env.insert(variable_name(variable), r#type);
        }
    }

    /// `target` に代入する。
    pub(super) fn assign(&mut self, target: &Expression, r#type: Type) {
        match target {
            Expression::Variable(variable) => self.assign_variable(variable, r#type),
            Expression::Array(array) => self.destructure(array.elements.iter(), &r#type),
            Expression::LegacyArray(array) => self.destructure(array.elements.iter(), &r#type),
            Expression::List(list) => self.destructure(list.elements.iter(), &r#type),
            Expression::ArrayAccess(access) => {
                let index = self.expression(access.index);
                let key = ArrayKey::from_type(&index);
                self.assign_item(access.array, |array| array.with_item(key, r#type));
            }
            Expression::ArrayAppend(append) => {
                self.assign_item(append.array, |array| array.with_pushed(r#type));
            }
            _ => {
                self.expression(target);
            }
        }
    }

    fn assign_item(&mut self, target: &Expression, change: impl FnOnce(&Type) -> Type) {
        let array = match self.expression(target) {
            // 未定義の変数と null は、代入すると配列になる。
            Type::Null => Type::ArrayLiteral([].into()),
            array if array.is_array() => array,
            // `ArrayAccess` を実装したオブジェクトかもしれないので、変えない。
            _ => return,
        };
        let changed = change(&array);
        self.assign(target, changed);
    }

    fn destructure<'a>(
        &mut self,
        elements: impl Iterator<Item = &'a ArrayElement<'a>>,
        r#type: &Type,
    ) {
        for (index, element) in (0..).zip(elements) {
            let (key, target) = match element {
                ArrayElement::Value(element) => (Some(ArrayKey::Int(index)), element.value),
                ArrayElement::KeyValue(element) => {
                    let key = self.expression(element.key);
                    (ArrayKey::from_type(&key), element.value)
                }
                ArrayElement::Variadic(_) | ArrayElement::Missing(_) => continue,
            };
            let item = key.map_or_else(|| r#type.value_type(), |key| r#type.at(&key));
            self.assign(target, item);
        }
    }

    pub(super) fn unset(&mut self, target: &Expression) {
        match target {
            Expression::Variable(Variable::Direct(variable)) => {
                self.env.remove(&variable_name(variable));
            }
            Expression::ArrayAccess(access) => {
                let index = self.expression(access.index);
                let array = self.expression(access.array);
                let changed = match (&array, ArrayKey::from_type(&index)) {
                    (Type::ArrayLiteral(items), Some(key)) => {
                        let rest = items.iter().filter(|(candidate, _)| *candidate != key);
                        Type::ArrayLiteral(rest.cloned().collect())
                    }
                    _ => array.generalize(),
                };
                if array.is_array() {
                    self.assign(access.array, changed);
                }
            }
            _ => {
                self.expression(target);
            }
        }
    }

    fn conditional(
        &mut self,
        condition: &Expression,
        then: Option<&Expression>,
        r#else: &Expression,
    ) -> Type {
        let condition = self.expression(condition);
        let before = self.env.clone();
        let left = then.map_or_else(|| condition.clone(), |then| self.expression(then));
        let after = std::mem::replace(&mut self.env, before);
        let right = self.expression(r#else);
        self.env = join(after, std::mem::take(&mut self.env));
        match condition.to_bool() {
            Type::BoolLiteral(true) => left,
            Type::BoolLiteral(false) => right,
            _ if left == Type::Never => right,
            _ if right == Type::Never => left,
            _ => Type::union([left, right]).reduce(),
        }
    }

    fn array<'a>(&mut self, elements: impl Iterator<Item = &'a ArrayElement<'a>>) -> Type {
        let mut items = Items::default();
        // 分からないキーや展開があれば、要素の型だけを残す。
        let mut unknown_keys = Vec::new();
        let mut unknown_values = Vec::new();
        for element in elements {
            match element {
                ArrayElement::KeyValue(element) => {
                    let key = self.expression(element.key);
                    let value = self.expression(element.value);
                    match ArrayKey::from_type(&key) {
                        Some(key) => items.set(key, value),
                        None => {
                            unknown_keys.push(key.generalize());
                            unknown_values.push(value.generalize());
                        }
                    }
                }
                ArrayElement::Value(element) => {
                    let value = self.expression(element.value);
                    items.push(value);
                }
                ArrayElement::Variadic(element) => {
                    let spread = self.expression(element.value);
                    if let Type::ArrayLiteral(spread) = &spread {
                        for (key, value) in spread.iter() {
                            match key {
                                ArrayKey::Int(_) => items.push(value.clone()),
                                ArrayKey::String(_) => items.set(key.clone(), value.clone()),
                            }
                        }
                    } else {
                        unknown_keys.push(spread.key_type());
                        unknown_values.push(spread.value_type());
                    }
                }
                ArrayElement::Missing(_) => {}
            }
        }
        let literal = Type::ArrayLiteral(items.list.into());
        if unknown_values.is_empty() {
            return literal;
        }
        if literal != Type::ArrayLiteral([].into()) {
            unknown_keys.push(literal.key_type());
            unknown_values.push(literal.value_type());
        }
        Type::Array {
            key: Some(Box::new(known_union(unknown_keys))),
            value: Box::new(known_union(unknown_values)),
        }
    }

    /// `new` で作るものの型。
    fn instantiated(&mut self, class: &Expression) -> Type {
        match self.expression(class) {
            Type::Class(name) | Type::ClassString(Some(name)) => Type::Class(name),
            Type::StringLiteral(name) => Type::class(name.trim_start_matches('\\')),
            _ => Type::Object,
        }
    }

    fn arguments(&mut self, list: &ArgumentList) -> Vec<Type> {
        list.arguments
            .iter()
            .map(|argument| match argument {
                Argument::Positional(argument) => self.expression(argument.value),
                Argument::Named(argument) => self.expression(argument.value),
            })
            .collect()
    }

    fn call_expression(&mut self, call: &Call) -> Type {
        match call {
            Call::Function(call) => {
                let Expression::Identifier(name) = call.function else {
                    self.expression(call.function);
                    self.arguments(&call.argument_list);
                    return Type::Missing;
                };
                let arguments = self.arguments(&call.argument_list);
                self.call(&written(name), call, &arguments);
                self.names
                    .function(name)
                    .iter()
                    .find_map(|name| self.functions.get(&name.to_lowercase()))
                    .cloned()
                    .unwrap_or(Type::Missing)
            }
            Call::Method(call) => {
                self.expression(call.object);
                self.selector(&call.method);
                self.arguments(&call.argument_list);
                Type::Missing
            }
            Call::NullSafeMethod(call) => {
                self.expression(call.object);
                self.selector(&call.method);
                self.arguments(&call.argument_list);
                Type::Missing
            }
            Call::StaticMethod(call) => {
                self.expression(call.class);
                self.selector(&call.method);
                self.arguments(&call.argument_list);
                Type::Missing
            }
        }
    }

    fn selector(&mut self, selector: &ClassLikeMemberSelector) {
        if let ClassLikeMemberSelector::Expression(selector) = selector {
            self.expression(selector.expression);
        }
    }

    fn access(&mut self, access: &Access) -> Type {
        match access {
            Access::Property(access) => {
                self.expression(access.object);
                self.selector(&access.property);
            }
            Access::NullSafeProperty(access) => {
                self.expression(access.object);
                self.selector(&access.property);
            }
            Access::StaticProperty(access) => {
                self.expression(access.class);
            }
            Access::ClassConstant(access) => {
                let class = self.expression(access.class);
                if let ClassLikeConstantSelector::Identifier(name) = &access.constant
                    && text(name.value).eq_ignore_ascii_case("class")
                {
                    return match class {
                        // `static::class` は、子クラスの名前のことがある。
                        Type::Class(name) if !matches!(access.class, Expression::Static(_)) => {
                            Type::ClassString(Some(name))
                        }
                        _ => Type::ClassString(None),
                    };
                }
            }
        }
        // クラスのメンバーは、クラスの索引ができるまで分からない。
        Type::Missing
    }

    fn construct(&mut self, construct: &Construct) -> Type {
        match construct {
            Construct::Isset(isset) => {
                for value in &isset.values {
                    self.expression(value);
                }
                Type::Bool
            }
            Construct::Empty(empty) => match self.expression(empty.value).to_bool() {
                Type::BoolLiteral(value) => Type::BoolLiteral(!value),
                other => other,
            },
            Construct::Eval(eval) => {
                self.expression(eval.value);
                Type::Missing
            }
            Construct::Include(include) => {
                self.expression(include.value);
                Type::Missing
            }
            Construct::IncludeOnce(include) => {
                self.expression(include.value);
                Type::Missing
            }
            Construct::Require(require) => {
                self.expression(require.value);
                Type::Missing
            }
            Construct::RequireOnce(require) => {
                self.expression(require.value);
                Type::Missing
            }
            Construct::Print(print) => {
                self.expression(print.value);
                Type::int(1)
            }
            Construct::Exit(exit) => {
                exit.arguments.iter().for_each(|list| {
                    self.arguments(list);
                });
                Type::Never
            }
            Construct::Die(die) => {
                die.arguments.iter().for_each(|list| {
                    self.arguments(list);
                });
                Type::Never
            }
        }
    }
}

/// 作っている途中の配列。要素の多い配列でも、キーをすぐに探せるようにする。
#[derive(Default)]
struct Items {
    list: Vec<(ArrayKey, Type)>,
    positions: HashMap<ArrayKey, usize>,
    next: i64,
}

impl Items {
    fn set(&mut self, key: ArrayKey, value: Type) {
        if let ArrayKey::Int(index) = key {
            self.next = self.next.max(index.saturating_add(1));
        }
        match self.positions.entry(key) {
            Entry::Occupied(position) => self.list[*position.get()].1 = value,
            Entry::Vacant(position) => {
                self.list.push((position.key().clone(), value));
                position.insert(self.list.len() - 1);
            }
        }
    }

    fn push(&mut self, value: Type) {
        self.set(ArrayKey::Int(self.next), value);
    }
}

/// すべて分かるときだけ合わせる。1 つでも分からなければ、分からないとする。
fn known_union(types: Vec<Type>) -> Type {
    if types.iter().all(Type::is_defined) {
        Type::join(types)
    } else {
        Type::Missing
    }
}

fn literal_type(literal: &Literal) -> Type {
    match literal {
        Literal::String(string) => {
            let raw = string
                .raw
                .get(1..string.raw.len().saturating_sub(1))
                .unwrap_or_default();
            Type::string(&text(string.value.unwrap_or(raw)))
        }
        Literal::Integer(integer) => match integer.value.map(i64::try_from) {
            Some(Ok(value)) => {
                let written = text(integer.raw).replace('_', "");
                let decimal = written == value.to_string();
                Type::IntLiteral {
                    value,
                    written: (!decimal).then(|| written.into()),
                }
            }
            // `int` に収まらない整数は、PHP では `float` になる。
            _ => Type::Float,
        },
        Literal::Float(float) => Type::FloatLiteral(float.value.into_inner()),
        Literal::True(_) => Type::BoolLiteral(true),
        Literal::False(_) => Type::BoolLiteral(false),
        Literal::Null(_) => Type::Null,
    }
}

/// 値を比べられれば、その結果（大小が決まらなければ中が `None`）。
#[allow(clippy::option_option)]
fn compare(left: &Type, right: &Type) -> Option<Option<Ordering>> {
    Some(left.scalar()?.loose_compare(&right.scalar()?))
}

fn identical(left: &Type, right: &Type, expected: bool) -> Type {
    match (left.scalar(), right.scalar()) {
        (Some(left), Some(right)) => Type::BoolLiteral((left == right) == expected),
        _ => Type::Bool,
    }
}

/// 両辺の値が分かるときだけ計算する。
fn logical(left: &Type, right: &Type, evaluate: impl Fn(bool, bool) -> bool) -> Type {
    match (left.to_bool(), right.to_bool()) {
        (Type::BoolLiteral(left), Type::BoolLiteral(right)) => {
            Type::BoolLiteral(evaluate(left, right))
        }
        _ => Type::Bool,
    }
}

fn operate(operation: Operation, left: Type, right: Type) -> Type {
    match operation {
        Operation::Arithmetic(Arithmetic::Add) if left.is_array() => {
            Type::intersection([left, right]).reduce()
        }
        Operation::Arithmetic(operator) => calculate(operator, &left, &right),
        Operation::Concat => match (left.scalar(), right.scalar()) {
            (Some(left), Some(right)) => {
                Type::string(&(left.to_php_string() + &right.to_php_string()))
            }
            _ => Type::String,
        },
        Operation::Coalesce => match left {
            Type::Missing | Type::Null => right,
            left if left.is_nullable() => Type::union([left.strip_null(), right]).reduce(),
            left => left,
        },
        Operation::BitAnd
        | Operation::BitOr
        | Operation::BitXor
        | Operation::ShiftLeft
        | Operation::ShiftRight => match (&left, &right) {
            (Type::IntLiteral { value: a, .. }, Type::IntLiteral { value: b, .. }) => {
                bitwise(operation, *a, *b).map_or(Type::Int, Type::int)
            }
            (Type::String | Type::StringLiteral(_), Type::String | Type::StringLiteral(_)) => {
                Type::String
            }
            _ => Type::Int,
        },
    }
}

fn bitwise(operation: Operation, a: i64, b: i64) -> Option<i64> {
    Some(match operation {
        Operation::BitAnd => a & b,
        Operation::BitOr => a | b,
        Operation::BitXor => a ^ b,
        // 負の数だけずらすと、PHP では例外になる。
        Operation::ShiftLeft if b >= 64 => 0,
        Operation::ShiftLeft => a.wrapping_shl(u32::try_from(b).ok()?),
        Operation::ShiftRight => a >> u32::try_from(b.min(63)).ok()?,
        _ => return None,
    })
}

fn calculate(operator: Arithmetic, left: &Type, right: &Type) -> Type {
    let numbers = (
        left.scalar().and_then(|value| value.to_number()),
        right.scalar().and_then(|value| value.to_number()),
    );
    if let (Some(left), Some(right)) = &numbers {
        return Type::from_scalar(arithmetic(operator, left, right));
    }
    let is_float = |r#type: &Type, value: &Option<Scalar>| {
        *r#type == Type::Float || matches!(value, Some(Scalar::Float(_)))
    };
    if operator != Arithmetic::Modulo && (is_float(left, &numbers.0) || is_float(right, &numbers.1))
    {
        return Type::Float;
    }
    Type::Int
}
