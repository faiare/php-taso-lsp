// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! 式の型。
//!
//! 実行した結果と食い違う規則（`1 + 1.5` を整数とする、`+=` の後も元の型のままにするなど）は、
//! PHP の動作に合わせて直している。

use std::cmp::Ordering;

use mago_syntax::cst::{
    Assignment, AssignmentOperator, Binary, BinaryOperator, CompositeString, Construct,
    DirectVariable, Expression, Literal, Match, MatchArm, PartialArgument, StringPart,
    UnaryPostfixOperator, UnaryPrefixOperator, Variable,
};

use super::narrow::{bool_literal, known};
use super::operator::{Operation, compare, identical, logical, operate};
use super::{Analyzer, Env, Scope, Symbol};
use crate::names::{text, variable_name};
use crate::parse::TextRange;
use crate::php_value::Arithmetic;
use crate::types::{ArrayKey, Type};

impl Analyzer<'_> {
    pub(super) fn expression(&mut self, expression: &Expression) -> Type {
        let r#type = self.evaluate(expression);
        self.observer.expression(TextRange::of(expression), &r#type);
        r#type
    }

    pub(super) fn evaluate(&mut self, expression: &Expression) -> Type {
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
                self.forget_properties();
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
                let mut scope = Scope::default();
                for used in closure
                    .use_clause
                    .iter()
                    .flat_map(|clause| clause.variables.iter())
                {
                    // 外側の変数を読む。中で代入しても、外側は変わらない。
                    let outer = self.read(&used.variable);
                    self.observer
                        .expression(TextRange::of(&used.variable), &outer);
                    scope.keep(&variable_name(&used.variable), &self.scope);
                }
                scope.keep("this", &self.scope);
                self.isolated(scope, |this| {
                    this.parameters(&closure.parameter_list);
                    this.statements(closure.body.statements.as_slice());
                });
                Type::class("Closure")
            }
            Expression::ArrowFunction(function) => {
                self.isolated(self.scope.clone(), |this| {
                    // 呼ばれるのは後なので、プロパティは変わっていることがある。
                    this.forget_properties();
                    this.parameters(&function.parameter_list);
                    this.expression(function.expression);
                });
                Type::class("Closure")
            }
            Expression::Match(r#match) => self.r#match(r#match),
            Expression::Call(call) => {
                let r#type = self.call(call);
                if self.may_change_properties(call) {
                    self.forget_properties();
                }
                r#type
            }
            Expression::Access(access) => {
                let declared = self.access(access);
                self.property_value(access, declared)
            }
            Expression::ConstantAccess(constant) => {
                // `Foo instanceof Bar` の左辺のように、クラスの名前だけを書いたもの。
                let class = self.names.class(&constant.name);
                self.index
                    .class(&class)
                    .map_or(Type::Missing, |class| Type::class(&class.name))
            }
            Expression::Identifier(name) => Type::class(&self.names.class(name)),
            Expression::Self_(_) | Expression::Static(_) => self.this_class(),
            Expression::Parent(_) => self.parent_class(),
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

    pub(super) fn variable(&mut self, variable: &Variable) -> Type {
        match variable {
            Variable::Direct(variable) => self.read(variable),
            // `${$name}` は、Phpactor に合わせて中の式の型とする。
            Variable::Indirect(variable) => self.expression(variable.expression),
            Variable::Nested(_) => Type::Missing,
        }
    }

    fn read(&mut self, variable: &DirectVariable) -> Type {
        let name = variable_name(variable);
        if let Some(declared) = self.scope.declared.get(&name) {
            let symbol = Symbol::Variable(*declared);
            self.observer
                .reference(TextRange::of(variable), Some(&symbol));
        }
        self.scope.types.get(&name).map_or(Type::Missing, known)
    }

    pub(super) fn binary(&mut self, binary: &Binary) -> Type {
        use BinaryOperator as Op;

        let is_and = matches!(binary.operator, Op::And(_) | Op::LowAnd(_));
        if is_and || matches!(binary.operator, Op::Or(_) | Op::LowOr(_)) {
            let before = self.scope.types.clone();
            let (r#type, outcomes) = self.logical_condition(binary, is_and);
            self.scope.types = self.join(outcomes.when_true, outcomes.when_false);
            self.settle(&before);
            return r#type;
        }
        let left = self.expression(binary.lhs);
        // `??` の右辺は実行されないことがあるので、その中の代入は前と合わせる。
        let before =
            matches!(binary.operator, Op::NullCoalesce(_)).then(|| self.scope.types.clone());
        let right = self.expression(binary.rhs);
        if let Some(before) = before {
            let types = std::mem::take(&mut self.scope.types);
            self.scope.types = self.join(before, types);
        }
        Self::combine(&binary.operator, left, right)
    }

    /// 両辺の型から、式の型。
    pub(super) fn combine(operator: &BinaryOperator, left: Type, right: Type) -> Type {
        use BinaryOperator as Op;

        let operation = match operator {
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
            Op::Instanceof(_) if left.class_name().is_some() => return Type::BoolLiteral(true),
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
                return Type::BoolLiteral(match operator {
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
            Op::Not(_) => negated(&r#type),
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
            Op::ObjectCast(..) if r#type.class_name().is_some() => r#type,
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
            self.declare(variable, r#type);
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
                self.forget_properties();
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
        let before = self.scope.types.clone();
        let (condition, outcomes) = self.condition(condition);
        self.scope.types = outcomes.when_true;
        let left = match then {
            Some(then) => self.expression(then),
            None => self.when_truthy(&condition),
        };
        let after = std::mem::replace(&mut self.scope.types, outcomes.when_false);
        let right = self.expression(r#else);
        if right == Type::Never {
            self.scope.types = after;
        } else if left != Type::Never {
            let types = std::mem::take(&mut self.scope.types);
            self.scope.types = self.join(after, types);
        }
        self.settle(&before);
        match condition.to_bool() {
            Type::BoolLiteral(true) => left,
            Type::BoolLiteral(false) => right,
            _ if left == Type::Never => right,
            _ if right == Type::Never => left,
            _ => Type::union([left, right]).reduce(),
        }
    }

    fn r#match(&mut self, r#match: &Match) -> Type {
        self.expression(r#match.expression);
        // `match (true)` の腕は、条件として書かれている。
        let expected = bool_literal(r#match.expression);
        let before = self.scope.types.clone();
        let mut after: Option<Env> = None;
        let mut types = Vec::new();
        // `default` は、どこに書かれていても、ほかのすべてに当てはまらなかったときに選ばれる。
        let (defaults, arms): (Vec<_>, Vec<_>) = r#match.arms.iter().partition(|a| a.is_default());
        for arm in arms.into_iter().chain(defaults) {
            let mut skipped = Env::new();
            let value = match arm {
                MatchArm::Expression(arm) => {
                    let mut entered = None;
                    for condition in &arm.conditions {
                        let Some(expected) = expected else {
                            self.expression(condition);
                            continue;
                        };
                        let (_, outcomes) = self.equals_bool(condition, expected, true);
                        self.scope.types = outcomes.when_false;
                        self.add_path(&mut entered, outcomes.when_true);
                    }
                    skipped.clone_from(&self.scope.types);
                    if let Some(entered) = entered {
                        self.scope.types = entered;
                    }
                    arm.expression
                }
                MatchArm::Default(arm) => arm.expression,
            };
            let r#type = self.expression(value);
            let end = std::mem::replace(&mut self.scope.types, skipped);
            if r#type != Type::Never {
                self.add_path(&mut after, end);
                types.push(r#type);
            }
        }
        self.scope.types = after.unwrap_or_else(|| before.clone());
        self.settle(&before);
        known_union(types)
    }

    fn construct(&mut self, construct: &Construct) -> Type {
        match construct {
            Construct::Isset(isset) => {
                for value in &isset.values {
                    self.expression(value);
                }
                Type::Bool
            }
            Construct::Empty(empty) => negated(&self.expression(empty.value)),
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

/// 真偽を逆にした型。
pub(super) fn negated(r#type: &Type) -> Type {
    match r#type.to_bool() {
        Type::BoolLiteral(value) => Type::BoolLiteral(!value),
        other => other,
    }
}

/// すべて分かるときだけ合わせる。1 つでも分からなければ、分からないとする。
pub(super) fn known_union(types: Vec<Type>) -> Type {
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
