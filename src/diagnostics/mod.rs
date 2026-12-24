//! 書いたコードの誤り。
//!
//! 誤りと言い切れるものだけを答える。名前とメンバーは、推論が見つからないと知らせたもの（[`Absent`]）から、
//! ほかの所で宣言しているかもしれないものを除いて残す。

mod arguments;
mod context;
mod imports;
mod members;
mod mismatch;
mod project;
mod syntax;
mod variables;

use std::path::Path;

use foldhash::HashSet;
use mago_syntax::cst::Program;

use crate::index::{Index, MemberKind};
use crate::infer::{Absent, KeyKind, Observer, Received, Symbol, analyze, analyze_checked};
use crate::keys::App;
use crate::names::text;
use crate::parse::TextRange;
use crate::stubs;
use crate::types::Type;
use context::Context;
use mismatch::Mismatches;
pub use project::{is_checked, is_complete};

/// ファイルの内容。読めなければ `None`。
pub type Read<'a> = dyn Fn(&Path) -> Option<Vec<u8>> + 'a;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub range: TextRange,
    pub kind: Kind,
    /// 利用者に見せる文。
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Syntax,
    UndefinedClass,
    UndefinedFunction,
    UndefinedConstant,
    UndefinedMethod,
    UndefinedProperty,
    UndefinedClassConstant,
    UndefinedVariable,
    MissingArgument,
    UnknownArgument,
    ArgumentType,
    ReturnType,
    UndefinedView,
    UnusedImport,
}

/// `program` の誤りを、位置の順に並べる。
///
/// `read` はファイルのいまの内容を返す。`knows_every_name` は、動かすときに使える宣言がすべて索引にあるか（[`is_complete`]）。索引にない名前が
/// あるときだけ尋ねる。
#[must_use]
pub fn diagnose(
    program: &Program,
    path: &Path,
    index: &Index,
    read: &Read,
    knows_every_name: &dyn Fn() -> bool,
) -> Vec<Diagnostic> {
    if program.has_errors() {
        // 書きかけの所の後では、名前も使い方も読み違えていることがある。
        return syntax::first_error(program).into_iter().collect();
    }
    let mut missing = Missing::new(program, index);
    analyze(program, index, &mut missing);
    let mut found = missing.certain(program, index, read, knows_every_name);
    let undefined = variables::undefined(program, &missing.by_value()).into_iter();
    found.extend(undefined.map(|range| {
        let name = text(&program.source_text[range.start as usize..range.end as usize]);
        Diagnostic {
            range,
            kind: Kind::UndefinedVariable,
            message: format!("変数 `{name}` に値を入れている所がありません"),
        }
    }));
    found.extend(missing.views(path, index, read));
    found.extend(imports::unused(program));
    found.sort_by_key(|diagnostic| diagnostic.range);
    found
}

/// 使っていない `use` の範囲。1 つだけを取り込む文では文の全体、並べて取り込む文では名前 1 つずつ。
///
/// 構文の誤りがあれば、読み違えていることがあるので、何も返さない。
pub(crate) fn unused_imports(program: &Program) -> Vec<TextRange> {
    if program.has_errors() {
        return Vec::new();
    }
    let unused = imports::unused(program).into_iter();
    unused.map(|diagnostic| diagnostic.range).collect()
}

/// 推論が、見つからないと知らせたもの。
struct Missing<'a> {
    names: Vec<(TextRange, Wanted)>,
    /// 指すものの分かった名前の始まり。同じ所を、違う型で 2 度評価することがある。
    known: Vec<u32>,
    /// 引数の足りない呼び出しと、宣言にない名前の引数。
    calls: Vec<Call>,
    /// 値で渡す引数と、参照で渡す引数の始まり。
    values: HashSet<u32>,
    references: HashSet<u32>,
    mismatches: Mismatches<'a>,
    /// ビューの名前と、なければ必ず例外になるか。
    views: Vec<(TextRange, String, bool)>,
}

struct Call {
    /// 知らせる範囲。
    range: TextRange,
    called: Symbol,
    is_exact: bool,
    /// 呼んだ名前。
    name: TextRange,
    /// 引数の名前。
    argument: String,
    fault: Fault,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// 足りない。`is_verified` は、宣言の型を PHP で確かめてあるか。
    Missing { is_verified: bool },
    /// 宣言にない名前。
    Unknown,
}

enum Wanted {
    Class(String),
    Function(Vec<String>),
    Constant(Vec<String>),
    Member {
        object: Type,
        kind: MemberKind,
        name: String,
    },
}

impl Observer for Missing<'_> {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        if !matches!(symbol, None | Some(Symbol::Variable(_))) {
            self.known.push(range.start);
        }
    }

    fn key(&mut self, range: TextRange, kind: KeyKind, name: &str, is_required: bool) {
        if kind == KeyKind::View {
            self.views.push((range, name.to_owned(), is_required));
        }
    }

    fn received(&mut self, received: Received) {
        self.mismatches.received(received);
        for (argument, parameter) in arguments::pairs(&received) {
            let start = TextRange::of(argument.value()).start;
            if parameter.is_some_and(|parameter| parameter.by_reference) {
                self.references.insert(start);
            } else {
                self.values.insert(start);
            }
        }
        let mut add = |range, argument, fault| {
            self.calls.push(Call {
                range,
                name: received.range,
                called: received.called.clone(),
                is_exact: received.is_exact,
                argument,
                fault,
            });
        };
        if let Some(parameter) = arguments::missing(&received) {
            let is_verified = parameter.enforced;
            let fault = Fault::Missing { is_verified };
            add(received.range, parameter.name.to_string(), fault);
        }
        if let Some(argument) = arguments::unknown(&received) {
            let name = &argument.name;
            add(TextRange::of(name), text(name.value), Fault::Unknown);
        }
    }

    fn returning(&mut self, value: TextRange, r#type: &Type, declared: &Type) {
        self.mismatches.returning(value, r#type, declared);
    }

    fn absent(&mut self, range: TextRange, absent: Absent) {
        let wanted = match absent {
            Absent::Class(name) => Wanted::Class(name.to_owned()),
            Absent::Function(names) => Wanted::Function(names.to_vec()),
            Absent::Constant(names) => Wanted::Constant(names.to_vec()),
            Absent::Member { object, kind, name } => Wanted::Member {
                object: object.clone(),
                kind,
                name: name.to_owned(),
            },
        };
        self.names.push((range, wanted));
    }
}

impl<'a> Missing<'a> {
    fn new(program: &Program, index: &'a Index) -> Self {
        Self {
            names: Vec::new(),
            known: Vec::new(),
            calls: Vec::new(),
            values: HashSet::default(),
            references: HashSet::default(),
            mismatches: Mismatches::new(program, index),
            views: Vec::new(),
        }
    }

    /// 使うと必ず例外になる、ないビュー。
    fn views(&self, path: &Path, index: &Index, read: &Read) -> Vec<Diagnostic> {
        let Some(app) = App::of(path, index, read) else {
            return Vec::new();
        };
        let missing = self.views.iter().filter(|(range, name, is_required)| {
            // `view()->exists('a')` などで、あるかを確かめていることがある。
            let mut others = self.views.iter();
            let is_tested =
                others.any(|(at, other, required)| at != range && other == name && !required);
            *is_required && !is_tested && app.lacks_view(name)
        });
        let found = missing.map(|(range, name, _)| Diagnostic {
            range: *range,
            kind: Kind::UndefinedView,
            message: format!("ビュー `{name}` がありません"),
        });
        found.collect()
    }

    fn by_value(&self) -> HashSet<u32> {
        self.values.difference(&self.references).copied().collect()
    }

    /// 必ず引数が足りない呼び出しと、必ず拒まれる引数。
    fn calls(&self, program: &Program, context: &Context, index: &Index) -> Vec<Diagnostic> {
        if context.checks_functions || context.checks_members || context.checks_version {
            // 入れた版に合わせて、渡す引数を変えていることがある。
            return Vec::new();
        }
        let certain = self.calls.iter().filter(|call| {
            // 標準の宣言は、省ける引数を省けないと書いているものや、名前の違うものがある。
            let is_verified = match call.fault {
                Fault::Missing { is_verified } => is_verified,
                Fault::Unknown => false,
            };
            !context.is_uncertain(call.name)
                && (is_verified || !arguments::is_builtin(index, &call.called))
                && arguments::is_certain(index, &call.called, call.is_exact, |_, method| match call
                    .fault
                {
                    Fault::Missing { .. } => arguments::requires(method, &call.argument),
                    Fault::Unknown => !arguments::takes(&method.parameters, &call.argument),
                })
        });
        let suspects = self.mismatches.found.iter().filter(|found| {
            !found.call().is_some_and(|call| context.is_uncertain(call))
                && !context.is_unstable(found.range)
                // 入れた版に合わせて、渡すものを変えていることがある。
                && !found.classes().any(|class| context.excuses(class))
                && self.mismatches.is_certain(found)
        });
        let suspects: HashSet<TextRange> = suspects.map(|found| found.range).collect();
        let mut rejected = Vec::new();
        if !suspects.is_empty() {
            // docblock は、実際の値と違うことがある。使わずに推論しても拒まれるものだけを残す。
            let mut proof = Mismatches::new(program, index);
            analyze_checked(program, index, &mut proof);
            rejected = proof.found;
            rejected.retain(|found| {
                suspects.contains(&found.range) && self.mismatches.is_certain(found)
            });
        }
        let found = certain.map(|call| {
            let (called, argument) = (&call.called, &call.argument);
            let (kind, message) = match call.fault {
                Fault::Missing { .. } => (
                    Kind::MissingArgument,
                    format!("`{called}` に渡す引数 `${argument}` がありません"),
                ),
                Fault::Unknown => (
                    Kind::UnknownArgument,
                    format!("`{called}` に引数 `${argument}` はありません"),
                ),
            };
            Diagnostic {
                range: call.range,
                kind,
                message,
            }
        });
        found
            .chain(rejected.iter().map(mismatch::Mismatch::diagnostic))
            .collect()
    }

    /// phar の中のクラスを使うか。その phar の中で動き、中のほかのクラスも使える。
    fn uses_archive(&self, index: &Index) -> bool {
        self.names.iter().any(|(_, wanted)| match wanted {
            Wanted::Class(name) => index.class(name).is_none() && is_in_archive(index, name),
            _ => false,
        })
    }

    /// 本当にないと言い切れるもの。
    fn certain(
        &self,
        program: &Program,
        index: &Index,
        read: &Read,
        knows_every_name: &dyn Fn() -> bool,
    ) -> Vec<Diagnostic> {
        let mut context = None;
        let mut complete = None;
        let mut in_archive = None;
        let mut found: Vec<Diagnostic> = Vec::new();
        for (range, wanted) in &self.names {
            if found.iter().any(|other| other.range == *range) || self.known.contains(&range.start)
            {
                continue;
            }
            // 索引を何度も引く `judge` は、ほかで決まらないときだけ呼ぶ。
            let context = context.get_or_insert_with(|| Context::of(program));
            let is_excused = match wanted {
                Wanted::Member { .. } => context.checks_members || context.is_uncertain(*range),
                Wanted::Class(_) => context.is_optional(*range),
                Wanted::Function(_) | Wanted::Constant(_) => context.checks_functions,
            };
            if is_excused
                || context.is_in_attribute(*range)
                || wanted.names().any(|name| context.excuses(name))
            {
                continue;
            }
            let is_name = !matches!(wanted, Wanted::Member { .. });
            if is_name && !*complete.get_or_insert_with(knows_every_name) {
                continue;
            }
            let Some((kind, message)) = wanted.judge(index, context.is_made(*range)) else {
                continue;
            };
            if kind == Kind::UndefinedClass
                && *in_archive.get_or_insert_with(|| self.uses_archive(index))
            {
                continue;
            }
            if let Wanted::Member { object, name, .. } = wanted
                && kind == Kind::UndefinedProperty
                && (context.writes_unknown
                    || context.writes(name)
                    || members::may_be_created(index, read, object, name))
            {
                continue;
            }
            found.push(Diagnostic {
                range: *range,
                kind,
                message,
            });
        }
        if !self.calls.is_empty() || !self.mismatches.found.is_empty() {
            let context = context.get_or_insert_with(|| Context::of(program));
            found.extend(self.calls(program, context, index));
        }
        found
    }
}

impl Wanted {
    fn names(&self) -> impl Iterator<Item = &str> {
        let names = match self {
            Self::Class(name) | Self::Member { name, .. } => std::slice::from_ref(name),
            Self::Function(names) | Self::Constant(names) => names,
        };
        names.iter().map(String::as_str)
    }

    /// 索引から分かる限りで、どこにもなければ、誤りの種類と文。
    fn judge(&self, index: &Index, is_exact: bool) -> Option<(Kind, String)> {
        let is_elsewhere = |name: &String| stubs::is_known_elsewhere(name);
        match self {
            Self::Class(name) => {
                // `class_alias` で付けた名前と、phar の中のクラスは、索引にない。
                if is_elsewhere(name)
                    || is_made_by(index, "class_alias", name)
                    || is_in_archive(index, name)
                {
                    return None;
                }
                let message = format!("クラス `{name}` が見つかりません");
                Some((Kind::UndefinedClass, message))
            }
            Self::Function(names) => {
                let name = names.last()?;
                if names.iter().any(is_elsewhere) {
                    return None;
                }
                let message = format!("関数 `{name}` が見つかりません");
                Some((Kind::UndefinedFunction, message))
            }
            Self::Constant(names) => {
                let name = names.last()?;
                // `defined('A') || define('A', 1)` や、関数の中の `define` は、索引にない。
                let is_made = |name| is_made_by(index, "define", name);
                if names.iter().any(is_elsewhere) || is_made(name) {
                    return None;
                }
                let message = format!("定数 `{name}` が見つかりません");
                Some((Kind::UndefinedConstant, message))
            }
            Self::Member { object, kind, name } => {
                let class = members::certain_owner(index, object, *kind, name, is_exact)?;
                let class = &class.name;
                Some(match kind {
                    MemberKind::Method => (
                        Kind::UndefinedMethod,
                        format!("`{class}` にメソッド `{name}` はありません"),
                    ),
                    MemberKind::Property => (
                        Kind::UndefinedProperty,
                        format!("`{class}` にプロパティ `${name}` はありません"),
                    ),
                    MemberKind::Constant | MemberKind::Case => (
                        Kind::UndefinedClassConstant,
                        format!("`{class}` に定数 `{name}` はありません"),
                    ),
                })
            }
        }
    }
}

/// `function` を使うファイルのどれかに、名前 `name` も出てくるか。
fn is_made_by(index: &Index, function: &str, name: &str) -> bool {
    let last = name.rsplit('\\').next().unwrap_or(name);
    let makers: HashSet<&Path> = index.files_with(function).collect();
    index.files_with(last).any(|path| makers.contains(path))
}

/// phar からクラスを読み込むファイルに、`name` の名前空間の最初の部分が出てくるか。
fn is_in_archive(index: &Index, name: &str) -> bool {
    let Some((first, _)) = name.split_once('\\') else {
        return false;
    };
    let loaders: HashSet<&Path> = index.files_with("spl_autoload_register").collect();
    let archives: HashSet<&Path> = index.files_with("phar").collect();
    let mut named = index.files_with(first);
    named.any(|path| loaders.contains(path) && archives.contains(path))
}
