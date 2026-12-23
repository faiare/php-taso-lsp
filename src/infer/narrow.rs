// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/TypeCombinator.php @ 8244fb37

//! 条件による型の絞り込み。
//!
//! 条件を 1 回だけ評価し、真のときと偽のときの変数を [`Outcomes`] で答える。分岐・ループ・論理演算・
//! `assert()` は、どれもこれを使う。
//!
//! ありえない型になったら、変数には `never` を入れる。通らない経路なので、ほかの経路と合わせると消える。
//! ただし、宣言が誤っていたり、ループの 2 周目に別の値が入ったりして、実際には通ることがある。そのため、
//! 読まれたときは `never` ではなく「分からない」と答える。

use std::cmp::Ordering;
use std::sync::Arc;

use mago_syntax::cst::{
    Access, Argument, Binary, BinaryOperator, Call, ClassLikeMemberSelector, Construct, Expression,
    FunctionCall, Literal, UnaryPrefixOperator, Variable,
};

use super::expression::negated;
use super::member::Member;
use super::operator::logical;
use super::{Analyzer, Env};
use crate::index::ClassKind;
use crate::names::{text, variable_name};
use crate::parse::TextRange;
use crate::php_value::Scalar;
use crate::types::{Trinary, Type};

/// `$this` のプロパティを [`Env`] に入れるときの、名前の前に付けるもの。変数の名前には使えない。
pub(super) const PROPERTY: &str = "this->";

/// 条件の結果ごとの変数。
pub(super) struct Outcomes {
    pub when_true: Env,
    pub when_false: Env,
}

impl Outcomes {
    fn same(types: Env) -> Self {
        Self {
            when_true: types.clone(),
            when_false: types,
        }
    }

    fn negate(self) -> Self {
        Self {
            when_true: self.when_false,
            when_false: self.when_true,
        }
    }

    fn negate_unless(self, holds: bool) -> Self {
        if holds { self } else { self.negate() }
    }
}

/// 1 つの値について確かめること。
enum Check {
    /// 型に属する。`exact` は、属する値なら必ず成り立つか（成り立たなければ、その型を除ける）。
    Is {
        r#type: Type,
        exact: bool,
    },
    /// `==` で等しい。
    Equal(Scalar),
    Truthy,
    NotNull,
}

impl<'a> Analyzer<'a> {
    /// 条件を評価する。
    ///
    /// いまの変数は空になる。呼び出し側が、進む方の変数を入れる。
    pub(super) fn condition(&mut self, expression: &Expression) -> (Type, Outcomes) {
        let (r#type, outcomes) = match expression {
            Expression::Parenthesized(inner) => self.condition(inner.expression),
            Expression::UnaryPrefix(unary)
                if matches!(unary.operator, UnaryPrefixOperator::Not(_)) =>
            {
                let (r#type, outcomes) = self.condition(unary.operand);
                (negated(&r#type), outcomes.negate())
            }
            Expression::Binary(binary) => self.binary_condition(binary),
            Expression::Construct(Construct::Isset(isset)) => {
                let r#type = self.evaluate(expression);
                let mut outcomes = Outcomes::same(std::mem::take(&mut self.scope.types));
                for value in &isset.values {
                    self.exists(value, &mut outcomes.when_true);
                }
                (r#type, outcomes)
            }
            Expression::Construct(Construct::Empty(empty)) => {
                let r#type = self.evaluate(expression);
                let mut outcomes = self.split(empty.value, &Check::Truthy).negate();
                self.exists(empty.value, &mut outcomes.when_false);
                (r#type, outcomes)
            }
            Expression::Call(Call::Function(call)) => {
                let r#type = self.evaluate(expression);
                let check = self.builtin(call).and_then(|name| type_check(&name));
                let outcomes = match (check, call.argument_list.arguments.first()) {
                    (Some(check), Some(Argument::Positional(argument)))
                        if argument.ellipsis.is_none() =>
                    {
                        self.split(argument.value, &check)
                    }
                    _ => Outcomes::same(std::mem::take(&mut self.scope.types)),
                };
                (r#type, outcomes)
            }
            _ => {
                let r#type = self.evaluate(expression);
                (r#type, self.split(expression, &Check::Truthy))
            }
        };
        self.observer.expression(TextRange::of(expression), &r#type);
        (r#type, outcomes)
    }

    fn binary_condition(&mut self, binary: &Binary) -> (Type, Outcomes) {
        use BinaryOperator as Op;
        match binary.operator {
            Op::And(_) | Op::LowAnd(_) => self.logical_condition(binary, true),
            Op::Or(_) | Op::LowOr(_) => self.logical_condition(binary, false),
            Op::Identical(_) => self.equality(binary, true, true),
            Op::NotIdentical(_) => self.equality(binary, true, false),
            Op::Equal(_) => self.equality(binary, false, true),
            Op::NotEqual(_) | Op::AngledNotEqual(_) => self.equality(binary, false, false),
            Op::Instanceof(_) => {
                let left = self.expression(binary.lhs);
                let right = self.expression(binary.rhs);
                let r#type = Self::combine(&binary.operator, left, right.clone());
                let outcomes = match self.checked_class(binary.rhs, right) {
                    Some(check) => self.split(binary.lhs, &check),
                    None => Outcomes::same(std::mem::take(&mut self.scope.types)),
                };
                (r#type, outcomes)
            }
            _ => {
                let r#type = self.binary(binary);
                let types = std::mem::take(&mut self.scope.types);
                (r#type, Outcomes::same(types))
            }
        }
    }

    /// `&&` と `||`。右辺は、左辺で決まらなかったときの変数で評価する。
    pub(super) fn logical_condition(&mut self, binary: &Binary, is_and: bool) -> (Type, Outcomes) {
        let (left, outcomes) = self.condition(binary.lhs);
        let decided = outcomes.negate_unless(is_and);
        self.scope.types = decided.when_true;
        let (right, outcomes) = self.condition(binary.rhs);
        let r#type = logical(&left, &right, |a, b| if is_and { a && b } else { a || b });
        if right == Type::Never {
            // `$a instanceof A || throw ...` の続きは、左辺で決まったときだけ実行される。
            return (r#type, Outcomes::same(decided.when_false));
        }
        let outcomes = outcomes.negate_unless(is_and);
        let outcomes = Outcomes {
            when_true: outcomes.when_true,
            when_false: self.join(decided.when_false, outcomes.when_false),
        };
        (r#type, outcomes.negate_unless(is_and))
    }

    fn equality(&mut self, binary: &Binary, strict: bool, equal: bool) -> (Type, Outcomes) {
        let (lhs, rhs) = (binary.lhs, binary.rhs);
        // `false === $a instanceof A` のような、条件と真偽値の比較。
        let compared = match (bool_literal(lhs), bool_literal(rhs)) {
            (Some(expected), None) => Some((rhs, lhs, expected)),
            (None, Some(expected)) => Some((lhs, rhs, expected)),
            _ => None,
        };
        if let Some((condition, literal, expected)) = compared {
            let (r#type, outcomes) = self.equals_bool(condition, expected, strict);
            let literal = self.expression(literal);
            let r#type = Self::combine(&binary.operator, r#type, literal);
            return (r#type, outcomes.negate_unless(equal));
        }

        let left = self.expression(lhs);
        let right = self.expression(rhs);
        let (value, other) = if target(lhs).is_some() {
            (lhs, (rhs, right.clone()))
        } else {
            (rhs, (lhs, left.clone()))
        };
        let r#type = Self::combine(&binary.operator, left, right);
        // 変数どうしの比較では、相手の型も途中のものなので、絞り込まない。
        let check = match other {
            (other, _) if target(other).is_some() => None,
            (_, other) if strict => Some(Check::Is {
                exact: other.scalar().is_some(),
                r#type: other,
            }),
            (_, other) => other.scalar().map(Check::Equal),
        };
        let outcomes = match check {
            Some(check) => self.split(value, &check),
            None => Outcomes::same(std::mem::take(&mut self.scope.types)),
        };
        (r#type, outcomes.negate_unless(equal))
    }

    /// `expression` が `expected` と等しいか。`match (true)` の条件も同じ。
    pub(super) fn equals_bool(
        &mut self,
        expression: &Expression,
        expected: bool,
        strict: bool,
    ) -> (Type, Outcomes) {
        if !strict || self.is_boolean(expression) {
            let (r#type, outcomes) = self.condition(expression);
            return (r#type, outcomes.negate_unless(expected));
        }
        // 真とみなされる値でも、`true` とは限らない。
        let r#type = self.expression(expression);
        let check = Check::Is {
            r#type: Type::BoolLiteral(expected),
            exact: true,
        };
        (r#type, self.split(expression, &check))
    }

    /// 必ず真偽値になる式。
    fn is_boolean(&self, expression: &Expression) -> bool {
        use BinaryOperator as Op;
        match expression {
            Expression::Parenthesized(inner) => self.is_boolean(inner.expression),
            Expression::UnaryPrefix(unary) => matches!(unary.operator, UnaryPrefixOperator::Not(_)),
            Expression::Binary(binary) => matches!(
                binary.operator,
                Op::And(_)
                    | Op::LowAnd(_)
                    | Op::Or(_)
                    | Op::LowOr(_)
                    | Op::Identical(_)
                    | Op::NotIdentical(_)
                    | Op::Equal(_)
                    | Op::NotEqual(_)
                    | Op::AngledNotEqual(_)
                    | Op::Instanceof(_)
            ),
            Expression::Construct(construct) => {
                matches!(construct, Construct::Isset(_) | Construct::Empty(_))
            }
            Expression::Call(Call::Function(call)) => self
                .builtin(call)
                .is_some_and(|name| type_check(&name).is_some()),
            _ => false,
        }
    }

    /// `instanceof` の右辺から確かめること。
    fn checked_class(&self, written: &Expression, class: Type) -> Option<Check> {
        let class = match class {
            class @ Type::Class { .. } => class,
            Type::ClassString(Some(name)) => Type::class(&name),
            Type::StringLiteral(name) => Type::class(name.trim_start_matches('\\')),
            _ => return None,
        };
        // トレイトの中の `self` は、使う側のクラスを指す。
        let declared = self.index.class(class.class_name()?);
        if declared.is_some_and(|class| class.kind == ClassKind::Trait) {
            return None;
        }
        Some(Check::Is {
            r#type: class,
            // `static` や変数は、子クラスを指すことがある。
            exact: matches!(
                written,
                Expression::Identifier(_) | Expression::Self_(_) | Expression::Parent(_)
            ),
        })
    }

    /// `expression` が変数なら、`check` の結果ごとに絞り込む。
    fn split(&mut self, expression: &Expression, check: &Check) -> Outcomes {
        let mut outcomes = Outcomes::same(std::mem::take(&mut self.scope.types));
        if let Some(key) = target(expression) {
            let before = outcomes.when_true.get(&*key).unwrap_or(&Type::Missing);
            let holds = self.narrow(before, check, true);
            let fails = self.narrow(before, check, false);
            // 分からない変数も入れて、後で合わせたときに、片方の型だけにならないようにする。
            let key: Arc<str> = key.into();
            outcomes.when_true.insert(key.clone(), holds);
            outcomes.when_false.insert(key, fails);
        }
        outcomes
    }

    /// `expression` に値があるときの変数。途中のものも null ではない。
    fn exists(&self, expression: &Expression, types: &mut Env) {
        if let Some(key) = target(expression)
            && let Some(before) = types.get(&*key)
        {
            let narrowed = self.narrow(before, &Check::NotNull, true);
            types.insert(key.into(), narrowed);
        }
        match expression {
            Expression::ArrayAccess(access) => self.exists(access.array, types),
            Expression::Access(Access::Property(access)) => self.exists(access.object, types),
            Expression::Access(Access::NullSafeProperty(access)) => {
                self.exists(access.object, types);
            }
            _ => {}
        }
    }

    /// 名前空間の中で上書きされていない、標準の関数の名前（小文字）。
    fn builtin(&self, call: &FunctionCall) -> Option<String> {
        let Expression::Identifier(name) = call.function else {
            return None;
        };
        let mut candidates = self.names.function(name);
        let name = candidates.pop()?;
        let overridden = candidates.iter().any(|n| self.index.function(n).is_some());
        (!overridden).then(|| name.to_ascii_lowercase())
    }

    /// 真とみなされるときの `r#type`。
    pub(super) fn when_truthy(&self, r#type: &Type) -> Type {
        known(&self.narrow(r#type, &Check::Truthy, true))
    }

    /// 関数の引数と、呼び出しの結果。`assert()` の後は、条件が成り立っている。
    pub(super) fn function_arguments(
        &mut self,
        call: &FunctionCall,
        member: &Member<'a>,
    ) -> (Vec<Type>, Type) {
        let arguments = &call.argument_list;
        if self.builtin(call).as_deref() != Some("assert") {
            return self.apply(arguments, member);
        }
        let mut types = Vec::new();
        for argument in &arguments.arguments {
            let value = argument.value();
            if types.is_empty() {
                let (r#type, outcomes) = self.condition(value);
                self.scope.types = outcomes.when_true;
                types.push(r#type);
            } else {
                types.push(self.expression(value));
            }
        }
        (types, member.r#type.clone())
    }

    /// 評価の途中でほかのコードが動き、プロパティが変わることがあるか。
    pub(super) fn may_change_properties(&self, expression: &Expression) -> bool {
        match expression {
            Expression::Call(Call::Function(call)) => self
                .builtin(call)
                .is_none_or(|name| name != "assert" && type_check(&name).is_none()),
            Expression::Call(_)
            | Expression::Instantiation(_)
            | Expression::AnonymousClass(_)
            | Expression::Pipe(_)
            | Expression::Yield(_) => true,
            Expression::Construct(construct) => !matches!(
                construct,
                Construct::Isset(_) | Construct::Empty(_) | Construct::Print(_)
            ),
            _ => false,
        }
    }

    /// 絞り込んだプロパティの型を捨て、宣言された型に戻す。
    pub(super) fn forget_properties(&mut self) {
        self.scope.types.retain(|name, _| !is_property(name));
    }

    /// 読んだ `$this` のプロパティの型。絞り込んだ後なら、その型。
    pub(super) fn property_value(&mut self, access: &Access, declared: Type) -> Type {
        match property(access) {
            // 参照を通して変わりうるものは、宣言された型のほかは分からない。
            Some(key) if !self.scope.shared.contains_key(&key) => {
                known(self.scope.types.entry(key.into()).or_insert(declared))
            }
            _ => declared,
        }
    }

    /// 2 つの経路のどちらかを通った後の変数。
    ///
    /// 片方にしかない変数は、もう片方では未定義なので、ある方の型とする。
    pub(super) fn join(&self, mut left: Env, mut right: Env) -> Env {
        // プロパティは、片方にしかなければ、もう片方では宣言された型のまま。
        left.retain(|name, _| !is_property(name) || right.contains_key(name));
        right.retain(|name, _| !is_property(name) || left.contains_key(name));
        for (name, r#type) in right {
            match left.get_mut(&name) {
                Some(before) if *before != r#type => *before = self.either(before, &r#type),
                Some(_) => {}
                None => {
                    left.insert(name, r#type);
                }
            }
        }
        left
    }

    /// 分岐の後の変数を、`before` から変わっていなければ、書かれた順の型に戻す。
    pub(super) fn settle(&mut self, before: &Env) {
        for (name, r#type) in &mut self.scope.types {
            if let Some(before) = before.get(name)
                && before != r#type
            {
                let (old, new) = (members(before), members(r#type));
                if old.len() == new.len() && new.iter().all(|t| old.contains(t)) {
                    *r#type = before.clone();
                }
            }
        }
    }

    /// どちらかの型。片方でも分からなければ、分からない。
    fn either(&self, left: &Type, right: &Type) -> Type {
        if *left == Type::Missing || *right == Type::Missing {
            return Type::Missing;
        }
        let mut types = members(left);
        for r#type in members(right) {
            self.add(&mut types, r#type);
        }
        unite(types)
    }

    /// ほかの型に含まれるものを除きながら加える。
    fn add(&self, types: &mut Vec<Type>, r#type: Type) {
        if types.iter().any(|t| self.covers(t, &r#type)) {
            return;
        }
        types.retain(|t| !self.covers(&r#type, t));
        types.push(r#type);
    }

    /// `check` が成り立つとき（`holds`）か、成り立たないときの型。
    fn narrow(&self, before: &Type, check: &Check, holds: bool) -> Type {
        if *before == Type::Never {
            return Type::Never;
        }
        let mut kept = members(before);
        let count = kept.len();
        match (check, holds) {
            (Check::Is { r#type, .. }, true) => {
                let wanted = members(r#type);
                if wanted.iter().any(is_unknown) {
                    return before.clone();
                }
                let mut met = Vec::new();
                for member in &kept {
                    for wanted in &wanted {
                        if let Some(both) = self.meet(member, wanted) {
                            self.add(&mut met, both);
                        }
                    }
                }
                // 宣言と食い違うときは、実行時に確かめた方が正しい。
                return if met.is_empty() {
                    r#type.clone()
                } else {
                    unite(met)
                };
            }
            (Check::Is { r#type, exact }, false) => {
                let removed = members(r#type);
                kept.retain(|t| !exact || !removed.iter().any(|r| self.covers(r, t)));
            }
            (Check::Equal(value), _) => kept.retain(|t| match t.scalar() {
                Some(scalar) => (scalar.loose_compare(value) == Some(Ordering::Equal)) == holds,
                None => !(holds && *value == Scalar::Null && is_truthy(t)),
            }),
            (Check::Truthy, true) => kept.retain(|t| t.is_empty_value() != Trinary::True),
            (Check::Truthy, false) => kept.retain(|t| !is_truthy(t)),
            (Check::NotNull, true) => kept.retain(|t| *t != Type::Null),
            (Check::NotNull, false) => {}
        }
        if kept.len() == count {
            before.clone()
        } else {
            unite(kept)
        }
    }

    /// `member` のうち、`wanted` でもある部分。どちらでもある値がなければ `None`。
    fn meet(&self, member: &Type, wanted: &Type) -> Option<Type> {
        if is_unknown(member) || self.covers(member, wanted) && !self.covers(wanted, member) {
            return Some(wanted.clone());
        }
        if self.covers(wanted, member) {
            return Some(member.clone());
        }
        match (member, wanted) {
            (Type::TypedCallable { .. }, _) => self.meet(&Type::Callable, wanted),
            (Type::TypedIterable { .. }, _) => self.meet(&Type::Iterable, wanted),
            _ if is_object(member) && is_object(wanted) => {
                let mut parts = match member {
                    Type::Intersection(parts) => parts.clone(),
                    other => vec![other.clone()],
                };
                if parts.iter().any(|part| self.are_unrelated(part, wanted)) {
                    return None;
                }
                parts.retain(|part| !self.covers(part, wanted));
                parts.push(wanted.clone());
                Some(Type::intersection(parts).reduce())
            }
            (Type::Callable, Type::String | Type::Array { .. })
            | (Type::Callable | Type::Iterable, _)
                if is_object(wanted) || !matches!(member, Type::Iterable) =>
            {
                Some(wanted.clone())
            }
            (_, Type::Callable) => (is_object(member)
                || member.is_array()
                || matches!(
                    member,
                    Type::String | Type::StringLiteral(_) | Type::ClassString(_) | Type::Iterable
                ))
            .then(|| member.clone()),
            (_, Type::Iterable) => is_object(member).then(|| member.clone()),
            _ if member.is_array() && wanted.is_array() => Some(member.clone()),
            _ => None,
        }
    }

    /// `specific` の値が、すべて `general` の値でもあるか。確かでなければ偽。
    fn covers(&self, general: &Type, specific: &Type) -> bool {
        match (general, specific) {
            _ if general == specific => true,
            (Type::Mixed, _) => *specific != Type::Missing,
            (Type::Intersection(parts), _) => parts.iter().all(|part| self.covers(part, specific)),
            (_, Type::Intersection(parts)) => parts.iter().any(|part| self.covers(general, part)),
            (Type::Object, Type::Class { .. })
            | (Type::String, Type::ClassString(_))
            | (
                Type::Iterable,
                Type::Array { .. } | Type::ArrayLiteral(_) | Type::TypedIterable { .. },
            )
            | (Type::Callable, Type::TypedCallable { .. }) => true,
            (Type::Callable, Type::Class { name, .. }) => &**name == "Closure",
            (Type::Array { value, .. }, _) if **value == Type::Missing => specific.is_array(),
            (
                Type::Class { name, arguments },
                Type::Class {
                    name: specific_name,
                    ..
                },
            ) => arguments.is_empty() && self.is_a(specific_name, name) == Some(true),
            (Type::IntLiteral { value, .. }, Type::IntLiteral { value: other, .. }) => {
                value == other
            }
            _ => *general == specific.generalize(),
        }
    }

    /// どちらでもあるオブジェクトを作れないか。
    fn are_unrelated(&self, left: &Type, right: &Type) -> bool {
        let (Some(left), Some(right)) = (left.class_name(), right.class_name()) else {
            return false;
        };
        let is_class = |name: &str| {
            self.index
                .classes(name)
                .all(|(_, class)| matches!(class.kind, ClassKind::Class | ClassKind::Enum))
        };
        self.is_a(left, right) == Some(false)
            && self.is_a(right, left) == Some(false)
            && is_class(left)
            && is_class(right)
    }

    /// `class` が `ancestor` か、その子孫か。たどれない宣言があれば `None`。
    pub(super) fn is_a(&self, class: &str, ancestor: &str) -> Option<bool> {
        let mut waiting = vec![class];
        // 祖先は少ないので、表を作るより速い。
        let mut seen: Vec<&str> = Vec::new();
        let mut complete = true;
        while let Some(name) = waiting.pop() {
            if name.eq_ignore_ascii_case(ancestor) {
                return Some(true);
            }
            if seen.contains(&name) {
                continue;
            }
            seen.push(name);
            let mut declarations = self.index.classes(name).peekable();
            complete &= declarations.peek().is_some();
            for (_, class) in declarations {
                waiting.extend(class.parents.iter().chain(&class.interfaces).map(|n| &**n));
            }
        }
        complete.then_some(false)
    }
}

/// `is_string()` などの確かめること。
fn type_check(name: &str) -> Option<Check> {
    let r#type = match name {
        "is_null" => Type::Null,
        "is_bool" => Type::Bool,
        "is_int" | "is_integer" | "is_long" => Type::Int,
        "is_float" | "is_double" => Type::Float,
        "is_string" => Type::String,
        "is_array" => Type::array_of(Type::Missing),
        "is_object" => Type::Object,
        "is_callable" => Type::Callable,
        "is_iterable" => Type::Iterable,
        "is_scalar" => Type::Union(vec![Type::Int, Type::Float, Type::String, Type::Bool]),
        "is_numeric" => Type::Union(vec![Type::Int, Type::Float, Type::String]),
        _ => return None,
    };
    Some(Check::Is {
        // 数として読めない文字列もある。
        exact: name != "is_numeric",
        r#type,
    })
}

/// 絞り込める式の、[`Env`] での名前。代入の値は、代入した変数の値でもある。
fn target(expression: &Expression) -> Option<String> {
    match expression {
        Expression::Parenthesized(inner) => target(inner.expression),
        Expression::Variable(Variable::Direct(variable)) => Some(variable_name(variable)),
        Expression::Assignment(assignment) => target(assignment.lhs),
        Expression::Access(access) => property(access),
        _ => None,
    }
}

/// `$this` のプロパティの、[`Env`] での名前。
pub(super) fn property(access: &Access) -> Option<String> {
    let Access::Property(access) = access else {
        return None;
    };
    match (access.object, &access.property) {
        (
            Expression::Variable(Variable::Direct(object)),
            ClassLikeMemberSelector::Identifier(name),
        ) if variable_name(object) == "this" => Some(format!("{PROPERTY}{}", text(name.value))),
        _ => None,
    }
}

fn is_property(name: &str) -> bool {
    name.starts_with(PROPERTY)
}

/// 真偽値のリテラル。
pub(super) fn bool_literal(expression: &Expression) -> Option<bool> {
    match expression {
        Expression::Parenthesized(inner) => bool_literal(inner.expression),
        Expression::Literal(Literal::True(_)) => Some(true),
        Expression::Literal(Literal::False(_)) => Some(false),
        _ => None,
    }
}

/// 変数を読んだときの型。
pub(super) fn known(r#type: &Type) -> Type {
    match r#type {
        Type::Never => Type::Missing,
        other => other.clone(),
    }
}

/// 合併に含まれる型。
fn members(r#type: &Type) -> Vec<Type> {
    match r#type {
        Type::Union(types) => types.clone(),
        Type::Nullable(inner) => std::iter::once(Type::Null).chain(members(inner)).collect(),
        Type::Never => Vec::new(),
        other => vec![other.clone()],
    }
}

fn unite(types: Vec<Type>) -> Type {
    if types.is_empty() {
        Type::Never
    } else {
        Type::union(types).reduce()
    }
}

fn is_unknown(r#type: &Type) -> bool {
    matches!(r#type, Type::Missing | Type::Mixed)
}

fn is_object(r#type: &Type) -> bool {
    matches!(
        r#type,
        Type::Class { .. } | Type::Object | Type::Intersection(_)
    )
}

fn is_truthy(r#type: &Type) -> bool {
    is_object(r#type) || r#type.is_empty_value() == Trinary::False
}
