//! 渡した値を、型宣言が必ず拒むか。
//!
//! 合うかではなく、合わないと言い切れるかを決める。分からない型と、変換されることのある値は、拒まれないとする。

use mago_syntax::cst::{Expression, Literal, Program, Statement};

use super::{Diagnostic, Kind, arguments, is_made_by};
use crate::index::{Class, ClassKind, Index, Parameter};
use crate::infer::{Observer, Received, Symbol};
use crate::parse::TextRange;
use crate::types::Type;

/// 必ず拒まれる値。
pub(super) struct Mismatch {
    /// 値の範囲。
    pub range: TextRange,
    place: Place,
    accepted: Type,
    given: Type,
}

/// 値を受け取る所。
enum Place {
    Argument {
        /// 呼んだ名前の範囲。
        call: TextRange,
        called: Symbol,
        is_exact: bool,
        parameter: String,
    },
    Return,
}

impl Mismatch {
    /// 型違いに関わるクラス。
    pub(super) fn classes(&self) -> impl Iterator<Item = &str> {
        let owner = match &self.place {
            Place::Argument {
                called: Symbol::Method { class, .. },
                ..
            } => Some(&**class),
            _ => None,
        };
        let accepted = match &self.accepted {
            Type::Union(types) => types.as_slice(),
            other => std::slice::from_ref(other),
        };
        let accepted = accepted.iter().filter_map(|t| t.class_name());
        owner.into_iter().chain(accepted.map(|name| &**name))
    }

    pub(super) fn diagnostic(&self) -> Diagnostic {
        let (accepted, given) = (&self.accepted, self.given.generalize());
        let (kind, message) = match &self.place {
            Place::Argument {
                called, parameter, ..
            } => (
                Kind::ArgumentType,
                format!(
                    "`{called}` の引数 `${parameter}` は `{accepted}` なので、`{given}` は渡せません"
                ),
            ),
            Place::Return => (
                Kind::ReturnType,
                format!("戻り値の型は `{accepted}` なので、`{given}` は返せません"),
            ),
        };
        Diagnostic {
            range: self.range,
            kind,
            message,
        }
    }

    /// 呼んだ名前の範囲。
    pub(super) fn call(&self) -> Option<TextRange> {
        match &self.place {
            Place::Argument { call, .. } => Some(*call),
            Place::Return => None,
        }
    }
}

/// 必ず拒まれる引数と戻り値を集める。
pub(super) struct Mismatches<'a> {
    index: &'a Index,
    /// 呼ぶ側のファイルに `strict_types=1` がある。
    is_strict: bool,
    pub found: Vec<Mismatch>,
}

impl<'a> Mismatches<'a> {
    pub(super) fn new(program: &Program, index: &'a Index) -> Self {
        Self {
            index,
            is_strict: is_strict(program),
            found: Vec::new(),
        }
    }
}

impl Observer for Mismatches<'_> {
    fn received(&mut self, received: Received) {
        let owner = self.owner(received.called);
        for ((argument, parameter), given) in arguments::pairs(&received).zip(received.types) {
            let Some(parameter) = parameter.filter(|p| !p.by_reference) else {
                continue;
            };
            if *given == Type::Null && arguments::is_builtin(self.index, received.called) {
                // 標準の関数は、警告だけで受け取る。
                continue;
            }
            if let Some(accepted) = self.rejects(parameter, &owner, given) {
                self.found.push(Mismatch {
                    range: TextRange::of(argument.value()),
                    place: Place::Argument {
                        call: received.range,
                        called: received.called.clone(),
                        is_exact: received.is_exact,
                        parameter: parameter.name.to_string(),
                    },
                    accepted: accepted.reduce(),
                    given: given.clone(),
                });
            }
        }
    }

    fn returning(&mut self, value: TextRange, given: &Type, declared: &Type) {
        // 値を返せない関数の誤りと、`yield` のある関数の戻り値は、型では決まらない。
        if matches!(declared, Type::Void | Type::Never) || may_be_generator(declared) {
            return;
        }
        if self.judge().rejects(declared, given) {
            self.found.push(Mismatch {
                range: value,
                place: Place::Return,
                accepted: declared.clone().reduce(),
                given: given.clone(),
            });
        }
    }
}

/// `yield` のある関数に書ける型か。
fn may_be_generator(declared: &Type) -> bool {
    match declared {
        Type::Union(types) => types.iter().any(may_be_generator),
        Type::Nullable(inner) => may_be_generator(inner),
        Type::Iterable | Type::Object | Type::Mixed => true,
        other => other.class_name().is_some_and(|name| {
            let mut generators = ["Generator", "Iterator", "Traversable"].iter();
            generators.any(|generator| generator.eq_ignore_ascii_case(name))
        }),
    }
}

impl Mismatches<'_> {
    /// 上書きしたメソッドが呼ばれても、拒まれるか。
    pub(super) fn is_certain(&self, found: &Mismatch) -> bool {
        let Place::Argument {
            called,
            is_exact,
            parameter: name,
            ..
        } = &found.place
        else {
            return true;
        };
        arguments::is_certain(self.index, called, *is_exact, |class, method| {
            let mut parameters = method.parameters.iter();
            let parameter = parameters.find(|parameter| *parameter.name == **name);
            parameter.is_some_and(|parameter| {
                self.rejects(parameter, &bound(class), &found.given)
                    .is_some()
            })
        })
    }

    /// `given` を必ず拒むなら、受け取る型。`owner` は、宣言の中の `self` の指すクラス。
    fn rejects(&self, parameter: &Parameter, owner: &Type, given: &Type) -> Option<Type> {
        if !given.is_defined() {
            return None;
        }
        let accepted = parameter.checked()?.bind(owner, owner);
        self.judge().rejects(&accepted, given).then_some(accepted)
    }

    fn judge(&self) -> Judge<'_> {
        Judge {
            index: self.index,
            is_strict: self.is_strict,
        }
    }

    fn owner(&self, called: &Symbol) -> Type {
        let Symbol::Method { class, .. } = called else {
            return Type::Missing;
        };
        self.index.class(class).map_or(Type::Missing, bound)
    }
}

/// `class` の中の `self` の指すクラス。トレイトでは、使うクラスなので分からない。
fn bound(class: &Class) -> Type {
    if class.kind == ClassKind::Trait {
        Type::Missing
    } else {
        Type::class(&class.name)
    }
}

fn is_strict(program: &Program) -> bool {
    let mut declares = program.statements.iter().filter_map(|statement| {
        let Statement::Declare(declare) = statement else {
            return None;
        };
        Some(&declare.items)
    });
    declares.any(|items| {
        items.iter().any(|item| {
            let is_one = matches!(
                item.value,
                Expression::Literal(Literal::Integer(value)) if value.value == Some(1)
            );
            item.name.value.eq_ignore_ascii_case(b"strict_types") && is_one
        })
    })
}

struct Judge<'a> {
    index: &'a Index,
    is_strict: bool,
}

impl Judge<'_> {
    /// `given` のどの値も、`accepted` のどれにも入らないか。
    fn rejects(&self, accepted: &Type, given: &Type) -> bool {
        match (accepted, given) {
            (_, Type::Union(types)) => {
                !types.is_empty() && types.iter().all(|given| self.rejects(accepted, given))
            }
            (_, Type::Nullable(inner)) => {
                self.rejects(accepted, &Type::Null) && self.rejects(accepted, inner)
            }
            (Type::Union(types), _) => types.iter().all(|t| self.rejects(t, given)),
            (Type::Nullable(inner), _) => {
                self.rejects(&Type::Null, given) && self.rejects(inner, given)
            }
            _ => self.rejects_value(accepted, given),
        }
    }

    fn rejects_value(&self, accepted: &Type, given: &Type) -> bool {
        match given {
            Type::Null => is_known(accepted) && *accepted != Type::Null,
            Type::Bool | Type::BoolLiteral(_) => match accepted {
                Type::Bool => false,
                Type::Int | Type::Float | Type::String => self.is_strict,
                _ => is_known(accepted),
            },
            Type::Int | Type::IntLiteral { .. } => match accepted {
                Type::Int | Type::Float => false,
                Type::Bool | Type::String => self.is_strict,
                _ => is_known(accepted),
            },
            Type::Float | Type::FloatLiteral(_) => match accepted {
                Type::Float => false,
                // 小数のない値は、整数に変換される。
                Type::Int | Type::Bool | Type::String => self.is_strict,
                _ => is_known(accepted),
            },
            Type::String | Type::StringLiteral(_) | Type::ClassString(_) => match accepted {
                Type::String | Type::Callable => false,
                Type::Bool => self.is_strict,
                Type::Int | Type::Float => self.is_strict || is_word(given),
                _ => is_known(accepted),
            },
            Type::Array { .. } | Type::ArrayLiteral(_) => match accepted {
                Type::Array { .. } | Type::Iterable | Type::Callable => false,
                _ => is_known(accepted),
            },
            Type::Class { name, .. } | Type::EnumCase { class: name, .. } => {
                self.rejects_object(accepted, name)
            }
            Type::Closure { .. } => self.rejects_object(accepted, "Closure"),
            _ => false,
        }
    }

    /// クラス `given` か、その子クラスのオブジェクトが、`accepted` に入らないか。
    fn rejects_object(&self, accepted: &Type, given: &str) -> bool {
        match accepted {
            Type::Null | Type::Bool | Type::Int | Type::Float | Type::Array { .. } => true,
            // `__toString` があれば、文字列に変換される。
            Type::String => {
                let class = self.sole(given);
                self.is_strict || class.is_some_and(|class| class.kind == ClassKind::Enum)
            }
            Type::Class { name, .. } => self.are_unrelated(name, given),
            _ => false,
        }
    }

    /// どちらのクラスでもあるオブジェクトは、ありえないか。
    fn are_unrelated(&self, accepted: &str, given: &str) -> bool {
        if accepted.eq_ignore_ascii_case(given) {
            return false;
        }
        let (Some(accepted), Some(given)) = (self.sole(accepted), self.sole(given)) else {
            return false;
        };
        let is_above = |above: &Class, class: &Class| {
            let ancestors = self.index.ancestors(class);
            !ancestors.unknown.is_empty()
                || above.name.eq_ignore_ascii_case(&class.name)
                || ancestors
                    .classes
                    .iter()
                    .any(|(_, class)| class.name.eq_ignore_ascii_case(&above.name))
        };
        // 親は 1 つなので、インターフェースでない 2 つのクラスは、片方がもう片方の子でなければ重ならない。
        let is_class = |class: &Class| matches!(class.kind, ClassKind::Class | ClassKind::Enum);
        let is_closed = |class: &Class| class.r#final || class.kind == ClassKind::Enum;
        let is_disjoint = is_class(accepted) && is_class(given)
            || is_closed(given) && accepted.kind != ClassKind::Trait
            || is_closed(accepted) && given.kind == ClassKind::Interface;
        is_disjoint
            && !is_above(accepted, given)
            && !is_above(given, accepted)
            // すべてのファイルの単語を引くので、最後に調べる。
            && ![accepted, given]
                .iter()
                .any(|class| is_made_by(self.index, "class_alias", &class.name))
    }

    /// 名前の指すものが決まる `name` の宣言。
    fn sole(&self, name: &str) -> Option<&Class> {
        let mut declared = self.index.classes(name);
        let (_, class) = declared.next()?;
        declared.next().is_none().then_some(class)
    }
}

/// どんな値を受け取るかが分かる型か。
fn is_known(accepted: &Type) -> bool {
    matches!(
        accepted,
        Type::Null
            | Type::Bool
            | Type::Int
            | Type::Float
            | Type::String
            | Type::Array { .. }
            | Type::Iterable
            | Type::Callable
            | Type::Object
            | Type::Class { .. }
    )
}

/// 数に変換できないと分かる文字列。
fn is_word(given: &Type) -> bool {
    let Type::StringLiteral(value) = given else {
        return matches!(given, Type::ClassString(_));
    };
    let value = value.trim_ascii();
    let start = value.trim_start_matches(['+', '-']);
    !start.starts_with(|c: char| c.is_ascii_digit() || c == '.')
}
