// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! 配列の作成、要素への代入、分割代入。

use foldhash::HashMap;
use std::collections::hash_map::Entry;

use mago_syntax::cst::{ArrayElement, Expression, ForeachTarget, Variable};

use super::Analyzer;
use super::callable::referenced;
use crate::names::variable_name;
use crate::types::{ArrayKey, Type};

impl Analyzer<'_> {
    /// `foreach ($array as &$value)` の後の配列。要素は、`$value` に入れた値に変わっていることがある。
    pub(super) fn finish_references(
        &mut self,
        array: &Expression,
        target: &ForeachTarget,
        before: &Type,
    ) {
        let value = match target {
            ForeachTarget::Value(target) => target.value,
            ForeachTarget::KeyValue(target) => target.value,
        };
        let Some(value) = referenced(value) else {
            return;
        };
        let after = match value {
            Expression::Variable(Variable::Direct(value)) => {
                self.scope.value(&variable_name(value))
            }
            _ => Type::Missing,
        };
        if before.is_array() {
            let values = [before.value_type(), after].map(|t| t.generalize());
            let changed = Type::Array {
                key: Some(Box::new(before.key_type().generalize())),
                value: Box::new(Type::known_union(values)),
            };
            self.assign(array, changed);
        }
    }

    pub(super) fn assign_item(&mut self, target: &Expression, change: impl FnOnce(&Type) -> Type) {
        let array = match self.expression(target) {
            // 未定義の変数と null は、代入すると配列になる。
            Type::Null => Type::ArrayLiteral([].into()),
            array if array.is_array() => array,
            // `ArrayAccess` を実装したオブジェクトかもしれないので、変えない。
            _ => {
                if let Expression::Variable(Variable::Direct(variable)) = target
                    && let Some(written) = self.scope.written.get_mut(&variable_name(variable))
                {
                    // 外側の配列に、要素が足される。
                    written.push(Type::Missing);
                }
                return;
            }
        };
        let changed = change(&array);
        self.assign(target, changed);
    }

    pub(super) fn destructure<'a>(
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
            let item = self.unchecked(item);
            self.assign(target, item);
        }
    }

    pub(super) fn unset(&mut self, target: &Expression) {
        match target {
            Expression::Variable(Variable::Direct(variable)) => {
                self.scope.types.remove(&*variable_name(variable));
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

    pub(super) fn array<'a>(
        &mut self,
        elements: impl Iterator<Item = &'a ArrayElement<'a>>,
    ) -> Type {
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
                            unknown_keys.push(key.generalize().as_key());
                            unknown_values.push(value.generalize());
                        }
                    }
                }
                ArrayElement::Value(element) => {
                    let value = self.expression(element.value);
                    if let Some(source) = referenced(element.value) {
                        self.share_reference(source);
                    }
                    items.push(value);
                }
                ArrayElement::Variadic(element) => {
                    let spread = self.expression(element.value);
                    if let Type::ArrayLiteral(spread) = &spread {
                        items.spread(spread);
                    } else {
                        unknown_keys.push(spread.key_type());
                        unknown_values.push(spread.value_type());
                    }
                }
                ArrayElement::Missing(_) => {}
            }
        }
        let literal = items.into_type();
        if unknown_values.is_empty() {
            return literal;
        }
        if literal != Type::ArrayLiteral([].into()) {
            unknown_keys.push(literal.key_type().generalize());
            unknown_values.push(literal.value_type().generalize());
        }
        Type::Array {
            key: Some(Box::new(Type::known_union(unknown_keys))),
            value: Box::new(Type::known_union(unknown_values)),
        }
    }
}

/// 作っている途中の配列。要素の多い配列でも、キーをすぐに探せるようにする。
#[derive(Default)]
pub(super) struct Items {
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

    /// 別の配列の要素を足す。整数のキーは付け直す。
    pub(super) fn spread(&mut self, items: &[(ArrayKey, Type)]) {
        for (key, value) in items {
            match key {
                ArrayKey::Int(_) => self.push(value.clone()),
                ArrayKey::String(_) => self.set(key.clone(), value.clone()),
            }
        }
    }

    pub(super) fn into_type(self) -> Type {
        Type::ArrayLiteral(self.list.into())
    }
}
