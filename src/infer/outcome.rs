// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/Resolver @ 8244fb37

//! 関数の中身から分かる戻り値。

use mago_syntax::cst::{Expression, IfBody, Literal, Statement, SwitchBody, SwitchCase};

use super::Flow;
use crate::types::Type;

/// 評価した `return` と `yield`。
#[derive(Default)]
pub(super) struct Outcome {
    returned: Vec<Type>,
    /// キーは、書かれていなければ `None`。
    yielded: Vec<(Option<Type>, Type)>,
    is_generator: bool,
}

impl Outcome {
    /// 値のない `return` は `void`。
    pub(super) fn returned(&mut self, r#type: Type) {
        self.returned.push(r#type);
    }

    pub(super) fn yielded(&mut self, key: Option<Type>, value: Type) {
        self.is_generator = true;
        self.yielded.push((key, value));
    }

    /// `yield from` の値の要素を、そのまま渡す。
    ///
    /// Phpactor は渡した先の型をそのまま返すが、`return` の値は渡されない。
    pub(super) fn delegated(&mut self, iterated: &Type) {
        self.is_generator = true;
        if !matches!(iterated, Type::ArrayLiteral(items) if items.is_empty()) {
            self.yielded
                .push((Some(iterated.key_type()), iterated.value_type()));
        }
    }

    /// `flow` は、`body` の後に続きが実行されるか。
    pub(super) fn r#type(self, flow: Flow, body: &[Statement]) -> Type {
        let returned = returned(self.returned, flow, body);
        if self.is_generator {
            let returned = match returned {
                Type::Void | Type::Never => Type::Missing,
                returned => returned,
            };
            let (keys, values): (Vec<_>, Vec<_>) = self.yielded.into_iter().unzip();
            // キーのない `yield` のキーは整数。
            let key = keys
                .iter()
                .any(Option::is_some)
                .then(|| Type::known_union(keys.into_iter().map(|key| key.unwrap_or(Type::Int))));
            return Type::generator(key, Type::known_union(values), returned);
        }
        returned
    }
}

/// 関数が `return` で返す値。
fn returned(mut types: Vec<Type>, flow: Flow, body: &[Statement]) -> Type {
    if types.iter().all(|t| *t == Type::Void) {
        return if types.is_empty() && flow == Flow::Leaves {
            Type::Never
        } else {
            Type::Void
        };
    }
    if flow == Flow::Next {
        if may_not_finish(body) {
            return Type::Missing;
        }
        types.push(Type::Null);
    }
    // `return;` で受け取る値は null。
    let values = types.into_iter().map(|t| match t {
        Type::Void => Type::Null,
        other => other,
    });
    Type::known_union(values.filter(|t| *t != Type::Never))
}

/// 最後まで進んだように見えても、実際には必ず途中で抜けるかもしれない文。
///
/// `while (true)` や、すべての `case` で抜ける `switch` の、続きの有無までは調べていない。
fn may_not_finish(statements: &[Statement]) -> bool {
    let one = |statement: &Statement| may_not_finish(std::slice::from_ref(statement));
    match statements.last() {
        Some(Statement::Block(block)) => may_not_finish(block.statements.as_slice()),
        Some(Statement::DoWhile(_)) => true,
        Some(Statement::For(r#for)) => r#for.conditions.is_empty(),
        Some(Statement::While(r#while)) => {
            matches!(r#while.condition, Expression::Literal(Literal::True(_)))
        }
        Some(Statement::Switch(switch)) => {
            let cases = match &switch.body {
                SwitchBody::BraceDelimited(body) => body.cases.as_slice(),
                SwitchBody::ColonDelimited(body) => body.cases.as_slice(),
            };
            cases
                .iter()
                .any(|case| matches!(case, SwitchCase::Default(_)))
        }
        Some(Statement::If(r#if)) => match &r#if.body {
            IfBody::Statement(body) => {
                one(body.statement)
                    || body.else_if_clauses.iter().any(|c| one(c.statement))
                    || body.else_clause.as_ref().is_some_and(|c| one(c.statement))
            }
            IfBody::ColonDelimited(body) => {
                may_not_finish(body.statements.as_slice())
                    || body
                        .else_if_clauses
                        .iter()
                        .any(|c| may_not_finish(c.statements.as_slice()))
                    || body
                        .else_clause
                        .as_ref()
                        .is_some_and(|c| may_not_finish(c.statements.as_slice()))
            }
        },
        Some(Statement::Try(r#try)) => {
            may_not_finish(r#try.block.statements.as_slice())
                || r#try
                    .catch_clauses
                    .iter()
                    .any(|c| may_not_finish(c.block.statements.as_slice()))
        }
        _ => false,
    }
}
