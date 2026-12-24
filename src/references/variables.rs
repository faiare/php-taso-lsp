//! 変数の範囲と、その中の変数。
//!
//! 変数の範囲は構文だけで決まるので、推論を使わない。推論が評価しない場所の変数も漏らさない。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use mago_span::HasSpan;
use mago_syntax::cst::{
    Argument, Expression, Global, Identifier, IndirectVariable, Node, Program, TriviaKind, Variable,
};

use super::target::Target;
use crate::index::{Index, is_word_byte};
use crate::names::{text, variable_name};
use crate::parse::TextRange;

/// 1 つのファイルの、変数の範囲すべて。
pub(crate) struct Scopes<'a> {
    program: &'a Program<'a>,
    scopes: Vec<Scope>,
}

struct Scope {
    range: TextRange,
    parent: usize,
    kind: Kind,
    /// 変数の名前（`$` は付けない）から、名前だけの範囲。
    variables: HashMap<String, Vec<TextRange>>,
    /// `global` で、ファイルの一番外の変数を指すもの。
    globals: HashSet<String>,
    /// `compact()` に渡した文字列。
    compacted: Vec<(String, TextRange)>,
    /// テンプレートの `<x-alert :$post>`。属性の名前も兼ねる。
    attributes: Vec<TextRange>,
    parameters: Vec<Parameter>,
}

enum Kind {
    /// 外側の変数が見えない。関数とメソッドは、名前の範囲も持つ。
    Closed(Option<TextRange>),
    /// クロージャ。`use` に書いた変数だけが、外側とつながる。
    Closure(HashSet<String>),
    /// アロー関数。引数でなければ、外側の変数とつながる。
    Arrow,
}

#[derive(Clone)]
pub(crate) struct Parameter {
    /// 名前だけの範囲。
    pub range: TextRange,
    /// プロパティも宣言しているか。
    pub promoted: bool,
    /// 関数かメソッドの名前の範囲。クロージャでは `None`。
    function: Option<TextRange>,
    name: String,
}

/// 1 つの変数の、出てくる場所すべて。
pub(crate) struct Occurrences {
    pub name: String,
    /// 名前だけの範囲。ソースの順。
    pub ranges: Vec<TextRange>,
    /// `compact()` の文字列と、docblock の中の同じ名前。
    pub maybe: Vec<TextRange>,
    /// [`Self::ranges`] のうち、属性の名前も兼ねるもの（`<x-alert :$post>`）。書き換えると、渡す先が変わる。
    pub attributes: Vec<TextRange>,
    pub parameters: Vec<Parameter>,
    scopes: Vec<usize>,
}

impl Occurrences {
    /// この変数が引数になっている、関数とメソッド。
    pub(crate) fn functions(&self, index: &Index, file: &Path) -> Vec<Target> {
        let Some(summary) = index.file(file) else {
            return Vec::new();
        };
        let names = self.parameters.iter().filter_map(|p| p.function);
        names
            .filter_map(|at| {
                let mut functions = summary.functions.iter();
                if let Some(function) = functions.find(|function| function.range == at) {
                    return Some(Target::Function(function.name.to_string()));
                }
                summary.classes.iter().find_map(|class| {
                    let method = class.methods.iter().find(|method| method.range == at)?;
                    Some(Target::method(&class.name, &method.name, index))
                })
            })
            .collect()
    }
}

impl<'a> Scopes<'a> {
    pub(crate) fn of(program: &'a Program<'a>) -> Self {
        let whole = TextRange {
            start: 0,
            end: u32::try_from(program.source_text.len()).unwrap_or(u32::MAX),
        };
        let mut scopes = Self {
            program,
            scopes: vec![Scope::new(whole, 0, Kind::Closed(None))],
        };
        Node::Program(program).visit_children(|child| scopes.visit(child, 0));
        scopes
    }

    /// `position` にある変数。
    pub(crate) fn at(&self, position: TextRange) -> Option<Occurrences> {
        let (scope, name) = self.scopes.iter().enumerate().find_map(|(at, scope)| {
            let mut variables = scope.variables.iter();
            variables.find_map(|(name, ranges)| {
                let here = |range: &TextRange| {
                    range.end == position.end && range.start.abs_diff(position.start) <= 1
                };
                ranges.iter().any(here).then(|| (at, name.clone()))
            })
        })?;
        let scopes = self.connected(scope, &name);
        let mut ranges: Vec<TextRange> = scopes
            .iter()
            .filter_map(|at| self.scopes[*at].variables.get(&name))
            .flatten()
            .copied()
            .collect();
        ranges.sort_unstable();
        let compacted = scopes.iter().flat_map(|at| &self.scopes[*at].compacted);
        let mut maybe: Vec<TextRange> = compacted
            .filter(|(written, _)| *written == name)
            .map(|(_, range)| *range)
            .collect();
        maybe.extend(self.documented(&scopes, &name));
        maybe.sort_unstable();
        let parameters = scopes.iter().flat_map(|at| &self.scopes[*at].parameters);
        let attributes = scopes.iter().flat_map(|at| &self.scopes[*at].attributes);
        let attributes = attributes.filter(|range| ranges.contains(range)).copied();
        Some(Occurrences {
            attributes: attributes.collect(),
            ranges,
            maybe,
            parameters: parameters.filter(|p| p.name == name).cloned().collect(),
            name,
            scopes,
        })
    }

    /// `occurrences` と同じ範囲に、すでにある `name` の場所。
    pub(crate) fn taken(&self, occurrences: &Occurrences, name: &str) -> Option<TextRange> {
        let mut scopes = occurrences.scopes.iter();
        scopes.find_map(|at| self.scopes[*at].variables.get(name)?.first().copied())
    }

    /// `name` という変数を、`start` と共有する範囲。
    fn connected(&self, start: usize, name: &str) -> Vec<usize> {
        let linked = |at: usize| {
            let scope = &self.scopes[at];
            if scope.globals.contains(name) {
                return Some(0);
            }
            let shared = match &scope.kind {
                Kind::Closed(_) => false,
                Kind::Closure(used) => used.contains(name),
                Kind::Arrow => scope.parameters.iter().all(|p| p.name != name),
            };
            shared.then_some(scope.parent)
        };
        // 内側の範囲は必ず外側より後ろにあるので、前から 1 回で決まる。
        let mut roots: Vec<usize> = Vec::with_capacity(self.scopes.len());
        for at in 0..self.scopes.len() {
            let root = linked(at).filter(|outer| *outer < at);
            roots.push(root.map_or(at, |outer| roots[outer]));
        }
        (0..self.scopes.len())
            .filter(|at| roots[*at] == roots[start])
            .collect()
    }

    /// `scopes` の docblock の中の `$name`。
    fn documented(&self, scopes: &[usize], name: &str) -> Vec<TextRange> {
        let mut found = Vec::new();
        for trivia in &self.program.trivia {
            if trivia.kind != TriviaKind::DocBlockComment {
                continue;
            }
            let doc = TextRange::of(trivia);
            let owner = self.documenting(doc);
            if !scopes.contains(&owner) {
                continue;
            }
            for (at, _) in trivia.value.iter().enumerate().filter(|(_, b)| **b == b'$') {
                let written = trivia.value[at + 1..].strip_prefix(name.as_bytes());
                let ends =
                    written.is_some_and(|rest| rest.first().is_none_or(|b| !is_word_byte(*b)));
                if ends {
                    let start = doc.start as usize + at + 1;
                    found.push(TextRange::at(start, name.len()));
                }
            }
        }
        found
    }

    /// docblock が説明している範囲。すぐ後ろの関数か、なければ囲んでいるもの。
    fn documenting(&self, doc: TextRange) -> usize {
        let source = self.program.source_text;
        let next = self.scopes.iter().skip(1).position(|scope| {
            let between = source.get(doc.end as usize..scope.range.start as usize);
            between.is_some_and(|gap| gap.iter().all(u8::is_ascii_whitespace))
        });
        next.map_or_else(
            || {
                // 内側の範囲ほど後ろにある。
                let around =
                    |scope: &Scope| scope.range.start <= doc.start && doc.end <= scope.range.end;
                self.scopes.iter().rposition(around).unwrap_or(0)
            },
            |at| at + 1,
        )
    }

    fn open(&mut self, node: &impl HasSpan, parent: usize, kind: Kind) -> usize {
        self.scopes
            .push(Scope::new(TextRange::of(node), parent, kind));
        self.scopes.len() - 1
    }

    fn visit(&mut self, node: Node<'a, 'a>, scope: usize) {
        let inner = match node {
            Node::Function(function) => {
                let name = TextRange::of(&function.name);
                self.open(function, scope, Kind::Closed(Some(name)))
            }
            Node::Method(method) => {
                let name = TextRange::of(&method.name);
                self.open(method, scope, Kind::Closed(Some(name)))
            }
            Node::PropertyHook(hook) => self.open(hook, scope, Kind::Closed(None)),
            Node::Closure(closure) => {
                let used = closure.use_clause.iter().flat_map(|c| c.variables.iter());
                let mut names = HashSet::new();
                for used in used {
                    names.insert(variable_name(&used.variable));
                    self.scopes[scope].add(&used.variable);
                }
                self.open(closure, scope, Kind::Closure(names))
            }
            Node::ArrowFunction(function) => self.open(function, scope, Kind::Arrow),
            // `use` の変数は、外側の範囲に入れてある。
            Node::ClosureUseClause(_) => return,
            Node::DirectVariable(variable) => {
                self.scopes[scope].add(variable);
                return;
            }
            Node::FunctionLikeParameter(parameter) => {
                let Kind::Closed(function) = self.scopes[scope].kind else {
                    self.parameter(parameter, None, scope);
                    return node.visit_children(|child| self.visit(child, scope));
                };
                self.parameter(parameter, function, scope);
                scope
            }
            // プロパティの名前は、変数ではない。
            Node::PropertyAbstractItem(_) => return,
            Node::PropertyConcreteItem(item) => {
                return self.visit(Node::Expression(item.value), scope);
            }
            Node::StaticPropertyAccess(access)
                if matches!(access.property, Variable::Direct(_)) =>
            {
                return self.visit(Node::Expression(access.class), scope);
            }
            Node::Global(global) => {
                self.global(global, scope);
                scope
            }
            Node::IndirectVariable(variable) => {
                if let Some(name) = braced_name(variable) {
                    self.scopes[scope].insert(text(name.value()), TextRange::of(name));
                }
                scope
            }
            Node::FunctionCall(call) => {
                let name = match call.function {
                    Expression::Identifier(name) => name.last_segment(),
                    _ => b"",
                };
                if name.eq_ignore_ascii_case(b"compact") {
                    for argument in &call.argument_list.arguments {
                        if let Argument::Positional(argument) = argument {
                            self.compacted(Node::Expression(argument.value), scope);
                        }
                    }
                }
                if name.starts_with(b"x-") {
                    for argument in &call.argument_list.arguments {
                        if let Argument::Positional(argument) = argument
                            && let Expression::Variable(Variable::Direct(variable)) = argument.value
                        {
                            let name = variable_name(variable);
                            let range = TextRange::of(variable).last(name.len());
                            self.scopes[scope].attributes.push(range);
                        }
                    }
                }
                scope
            }
            _ => scope,
        };
        node.visit_children(|child| self.visit(child, inner));
    }

    fn parameter(
        &mut self,
        parameter: &mago_syntax::cst::FunctionLikeParameter,
        function: Option<TextRange>,
        scope: usize,
    ) {
        let name = variable_name(&parameter.variable);
        self.scopes[scope].parameters.push(Parameter {
            range: TextRange::of(&parameter.variable).last(name.len()),
            promoted: parameter.is_promoted_property(),
            function,
            name,
        });
    }

    fn global(&mut self, global: &Global, scope: usize) {
        for variable in &global.variables {
            if let Variable::Direct(variable) = variable {
                self.scopes[scope].globals.insert(variable_name(variable));
            }
        }
    }

    fn compacted(&mut self, node: Node<'a, 'a>, scope: usize) {
        if let Node::LiteralString(string) = node {
            if let Some((content, range)) = string_content(string) {
                self.scopes[scope].compacted.push((text(content), range));
            }
            return;
        }
        node.visit_children(|child| self.compacted(child, scope));
    }
}

impl Scope {
    fn new(range: TextRange, parent: usize, kind: Kind) -> Self {
        Self {
            range,
            parent,
            kind,
            variables: HashMap::new(),
            globals: HashSet::new(),
            compacted: Vec::new(),
            attributes: Vec::new(),
            parameters: Vec::new(),
        }
    }

    fn add(&mut self, variable: &mago_syntax::cst::DirectVariable) {
        let name = variable_name(variable);
        let range = TextRange::of(variable).last(name.len());
        self.insert(name, range);
    }

    fn insert(&mut self, name: String, range: TextRange) {
        self.variables.entry(name).or_default().push(range);
    }
}

/// 文字列の中の `${name}` と `${name[0]}` の名前。`$name` と同じ変数を指す。
pub(crate) fn braced_name<'a>(variable: &IndirectVariable<'a>) -> Option<&'a Identifier<'a>> {
    let inner = match variable.expression {
        Expression::ArrayAccess(access) => access.array,
        other => other,
    };
    // 文字列の外では、`${NAME}` は定数の値を名前とする変数で、別の節になる。
    match inner {
        Expression::Identifier(name) => Some(name),
        _ => None,
    }
}

/// 引用符の中の、書かれたままの文字と、その範囲。
pub(super) fn string_content<'a>(
    string: &mago_syntax::cst::LiteralString<'a>,
) -> Option<(&'a [u8], TextRange)> {
    let content = string.raw.get(1..string.raw.len().checked_sub(1)?)?;
    let range = TextRange::of(string);
    Some((
        content,
        TextRange::at(range.start as usize + 1, content.len()),
    ))
}
