//! コードの間に見せる、引数の名前と、書いていない戻り値の型。
//!
//! 引数の名前は、受け取る宣言が 1 つに決まる呼び出しだけで出す。読めば分かる所では出さない（[`says`] と
//! [`Collector::received`]）。

use std::collections::BTreeMap;

use foldhash::HashMap;
use mago_syntax::comments::docblock::get_docblock_before_position;
use mago_syntax::cst::{
    Access, Argument, Call, ClassLikeConstantSelector, ClassLikeMemberSelector, Expression,
    FunctionLikeParameterList, Literal, MethodBody, Node, Program, Return, Trivia, UnaryPrefix,
    UnaryPrefixOperator, Variable, YieldValue,
};

use crate::docblock::{TagKind, tags};
use crate::index::{ClassKind, Index};
use crate::infer::{Observer, Received, Symbol, analyze};
use crate::names::{string_content, text};
use crate::parse::TextRange;
use crate::types::Type;

/// 見せる型の長さの上限（文字の数）。
const MAX_TYPE: usize = 40;

/// コードの間に見せる文 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// この位置の前に見せる。
    pub at: u32,
    pub kind: HintKind,
    /// 空ではない。
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HintKind {
    /// 引数の名前（`name:`）。
    Parameter,
    /// 戻り値の型（`: int`）。見せる文を短くしたときは、全体を持つ。
    Returned { full: Option<String> },
}

/// `range` の中に見せるもの。位置の順。
#[must_use]
pub fn hints(program: &Program, index: &Index, range: TextRange) -> Vec<Hint> {
    let mut bodies = Bodies {
        trivia: program.trivia.as_slice(),
        range,
        inside: None,
        found: HashMap::default(),
        values: HashMap::default(),
    };
    Node::Program(program).visit_children(|child| bodies.visit(child));
    let mut collector = Collector {
        range,
        bodies: bodies.found,
        values: bodies.values,
        names: BTreeMap::new(),
        returned: BTreeMap::new(),
    };
    analyze(program, index, &mut collector);
    let names = collector.names.into_iter();
    let names = names.filter_map(|(at, name)| {
        Some(Hint {
            at,
            kind: HintKind::Parameter,
            label: format!("{}:", name?),
        })
    });
    let returned = collector.returned.into_iter();
    let returned = returned.filter(|(_, r#type)| is_shown(r#type, index));
    let returned = returned.map(|(at, r#type)| {
        let full = r#type.to_string();
        let label = shortened(&full);
        Hint {
            at,
            label: format!(": {label}"),
            kind: HintKind::Returned {
                full: (label != full).then_some(full),
            },
        }
    });
    let mut found: Vec<Hint> = names.chain(returned).collect();
    found.sort_by_key(|hint| hint.at);
    found
}

fn includes(range: TextRange, at: u32) -> bool {
    range.start <= at && at <= range.end
}

/// 戻り値の型を書いていない関数の、中身の範囲から、型を見せる位置。
struct Bodies<'a> {
    trivia: &'a [Trivia<'a>],
    range: TextRange,
    /// いまいる関数の、型を見せる位置。
    inside: Option<u32>,
    found: HashMap<TextRange, u32>,
    /// `return` と `yield` の値の範囲から、それを囲む関数の、型を見せる位置。
    values: HashMap<TextRange, u32>,
}

impl Bodies<'_> {
    fn visit(&mut self, node: Node) {
        let outside = self.inside;
        if matches!(
            node,
            Node::Function(_)
                | Node::Method(_)
                | Node::PropertyHook(_)
                | Node::Closure(_)
                | Node::ArrowFunction(_)
        ) {
            self.inside = None;
        }
        match node {
            Node::Return(Return {
                value: Some(value), ..
            })
            | Node::YieldValue(YieldValue {
                value: Some(value), ..
            }) => self.value(value),
            Node::YieldPair(pair) => {
                self.value(pair.key);
                self.value(pair.value);
            }
            Node::Function(function) if function.return_type_hint.is_none() => {
                let body = TextRange::of(&function.body);
                self.add(node, end(&function.parameter_list), body);
            }
            Node::Method(method) if method.return_type_hint.is_none() => {
                // 戻り値の型を書けないもの。
                let is_fixed = [&b"__construct"[..], b"__destruct"]
                    .iter()
                    .any(|name| method.name.value.eq_ignore_ascii_case(name));
                if let MethodBody::Concrete(body) = &method.body
                    && !is_fixed
                {
                    self.add(node, end(&method.parameter_list), TextRange::of(body));
                }
            }
            Node::Closure(closure) if closure.return_type_hint.is_none() => {
                let used = closure.use_clause.as_ref();
                let after =
                    used.map_or(end(&closure.parameter_list), |used| TextRange::of(used).end);
                self.add(node, after, TextRange::of(&closure.body));
            }
            Node::ArrowFunction(function) if function.return_type_hint.is_none() => {
                let value = TextRange::of(function.expression);
                self.add(node, end(&function.parameter_list), value);
            }
            _ => {}
        }
        node.visit_children(|child| self.visit(child));
        self.inside = outside;
    }

    fn value(&mut self, value: &Expression) {
        if let Some(at) = self.inside {
            self.values.insert(TextRange::of(value), at);
        }
    }

    fn add(&mut self, function: Node, at: u32, body: TextRange) {
        if !includes(self.range, at) {
            return;
        }
        let start = TextRange::of(&function).start;
        let docblock = get_docblock_before_position(self.trivia, start);
        let is_documented = docblock.is_some_and(|docblock| {
            let text = String::from_utf8_lossy(docblock.value);
            tags(&text).any(|tag| matches!(tag.kind, TagKind::Return(_)))
        });
        if !is_documented {
            self.found.insert(body, at);
            self.inside = Some(at);
        }
    }
}

fn end(list: &FunctionLikeParameterList) -> u32 {
    TextRange::of(list).end
}

struct Collector {
    range: TextRange,
    bodies: HashMap<TextRange, u32>,
    values: HashMap<TextRange, u32>,
    /// 引数の始まりから、受け取る引数の名前。評価するたびに違えば `None`。
    names: BTreeMap<u32, Option<String>>,
    returned: BTreeMap<u32, Type>,
}

impl Collector {
    fn returned(&mut self, body: TextRange, r#type: &Type) {
        if let Some(at) = self.bodies.get(&body) {
            let before = self.returned.remove(at);
            let types = before.into_iter().chain([widened(r#type)]);
            self.returned.insert(*at, Type::known_union(types));
        }
    }
}

impl Observer for Collector {
    /// アロー関数の値と、一部でも分からない `return` の値。
    ///
    /// `return $a ? 1 : gone();` の関数の型は、推論では `int` になる。
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        if let Some(at) = self.values.get(&range)
            && is_partly_unknown(r#type)
        {
            self.returned.insert(*at, Type::Missing);
        }
        self.returned(range, r#type);
    }

    fn returned(&mut self, body: TextRange, r#type: &Type) {
        self.returned(body, r#type);
    }

    fn received(&mut self, received: Received) {
        for (argument, parameter) in received.pairs() {
            let Argument::Positional(argument) = argument else {
                continue;
            };
            let value = argument.value;
            let at = TextRange::of(value).start;
            let Some(parameter) = parameter.filter(|_| includes(self.range, at)) else {
                continue;
            };
            let name = plain(&parameter.name);
            // 可変長の引数の名前は、並び全体のもの。1 文字の名前は、何も伝えない。
            let is_told = parameter.variadic
                || name.chars().nth(1).is_none()
                || matches!(value, Expression::Closure(_) | Expression::ArrowFunction(_))
                || matches!(value, Expression::Error(_))
                || says(value).is_some_and(|said| plain(&said) == name)
                || (received.arguments.len() == 1 && is_plain_alone(value, received.called, &name));
            if is_told {
                continue;
            }
            let shown = Some(parameter.name.to_string());
            let known = self.names.entry(at).or_insert_with(|| shown.clone());
            if *known != shown {
                *known = None;
            }
        }
    }
}

/// 大文字と小文字、`_` の有無を除いた名前。
fn plain(name: &str) -> String {
    let letters = name.chars().filter(|c| *c != '_');
    letters.flat_map(char::to_lowercase).collect()
}

/// 1 つだけの引数が、名前がなくても分かるか。
///
/// 数・真偽値・null だけでは、何のことか分からない。`setActive(true)` のように、呼ぶ名前が伝えていればよい。
fn is_plain_alone(value: &Expression, called: &Symbol, name: &str) -> bool {
    let value = match value {
        Expression::UnaryPrefix(UnaryPrefix {
            operator: UnaryPrefixOperator::Negation(_) | UnaryPrefixOperator::Plus(_),
            operand,
        }) => operand,
        value => value,
    };
    let is_bare =
        matches!(value, Expression::Literal(literal) if !matches!(literal, Literal::String(_)));
    let called = match called {
        Symbol::Function(name) => name.rsplit('\\').next().unwrap_or(name),
        Symbol::Method { name, .. } => name,
        _ => "",
    };
    !is_bare || plain(called).contains(name)
}

/// 値を書いた式が伝える名前。`$user->name` では `name`、`$user->getName()` では `name`。
fn says(value: &Expression) -> Option<String> {
    let member = |selector: &ClassLikeMemberSelector| match selector {
        ClassLikeMemberSelector::Identifier(name) => Some(text(name.value)),
        _ => None,
    };
    let variable = |variable: &Variable| match variable {
        Variable::Direct(variable) => Some(crate::names::variable_name(variable)),
        _ => None,
    };
    match value {
        Expression::Parenthesized(inner) => says(inner.expression),
        Expression::Variable(value) => variable(value),
        Expression::Access(access) => match access {
            Access::Property(access) => member(&access.property),
            Access::NullSafeProperty(access) => member(&access.property),
            Access::StaticProperty(access) => variable(&access.property),
            Access::ClassConstant(access) => match &access.constant {
                ClassLikeConstantSelector::Identifier(name) => Some(text(name.value)),
                _ => None,
            },
        },
        Expression::ConstantAccess(constant) => Some(text(constant.name.last_segment())),
        Expression::ArrayAccess(access) => match access.index {
            Expression::Literal(Literal::String(key)) => Some(string_content(key)?.0),
            _ => None,
        },
        Expression::Call(call) => {
            let name = match call {
                Call::Function(call) => match call.function {
                    Expression::Identifier(name) => text(name.last_segment()),
                    _ => return None,
                },
                Call::Method(call) => member(&call.method)?,
                Call::NullSafeMethod(call) => member(&call.method)?,
                Call::StaticMethod(call) => member(&call.method)?,
            };
            let got = name.strip_prefix("get").filter(|rest| !rest.is_empty());
            Some(got.map_or(name.clone(), str::to_owned))
        }
        _ => None,
    }
}

fn is_partly_unknown(r#type: &Type) -> bool {
    r#type.contains(&|r#type| *r#type == Type::Missing)
}

/// リテラルを、その値の属する型にする。`Generator<1>` のような、型引数の中のものも含む。
///
/// 一部でも分からなければ `Missing`。`generalize` は、合併の中の分からないものを除いてしまう。
fn widened(r#type: &Type) -> Type {
    if is_partly_unknown(r#type) {
        return Type::Missing;
    }
    match r#type.generalize() {
        Type::Class { name, arguments } => Type::Class {
            name,
            arguments: arguments.iter().map(Type::generalize).collect(),
        },
        other => other,
    }
}

/// 見せてよい型か。トレイトの名前は、型にならない。
fn is_shown(r#type: &Type, index: &Index) -> bool {
    let is_trait = |name: &str| {
        let class = index.class(name);
        class.is_some_and(|class| class.kind == ClassKind::Trait)
    };
    *r#type != Type::Missing
        && !r#type.has_placeholders()
        && !r#type.contains(&|r#type| matches!(r#type, Type::Class { name, .. } if is_trait(name)))
}

/// 名前空間を除き、長すぎれば後ろを省く。
fn shortened(r#type: &str) -> String {
    let mut short = String::new();
    // いま読んでいる名前の始まり。
    let mut start = 0;
    for character in r#type.chars() {
        if character == '\\' {
            short.truncate(start);
            continue;
        }
        short.push(if character.is_control() {
            ' '
        } else {
            character
        });
        if !character.is_alphanumeric() && character != '_' {
            start = short.len();
        }
    }
    if short.chars().count() > MAX_TYPE {
        short = short.chars().take(MAX_TYPE - 1).collect();
        short.push('…');
    }
    short
}
