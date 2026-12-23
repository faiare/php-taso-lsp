//! 参照の検索。
//!
//! 候補のファイルを索引の単語（[`Index::files_with`]）で絞り、そのファイルだけを評価して確かめる。
//! 持ち主の型が分からない参照は、黙って除かずに [`References::maybe`] で返す。
//!
//! `new Foo` は、クラスの参照とし、コンストラクターの参照とはしない。

mod scan;
mod target;
mod variables;

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use mago_allocator::LocalArena;
use mago_syntax::cst::Program;
use rayon::prelude::*;

use crate::index::Index;
use crate::infer::Symbol;
use crate::parse::{TextRange, parse};

pub(crate) use scan::Hits;
pub(crate) use target::{Member, MemberKind, Target, short};
pub(crate) use variables::{Occurrences, Scopes};

/// 検索の対象。
#[derive(Clone, Copy)]
pub struct Project<'a> {
    pub index: &'a Index,
    /// プロジェクトのフォルダー。この外と、直下の `vendor` は、プロジェクトの外とみなす。
    pub root: &'a Path,
    /// ファイルのいまの内容。編集中のファイルでは、編集中の内容。
    pub read: &'a (dyn Fn(&Path) -> Option<Vec<u8>> + Sync),
    /// 立てると、次のファイルの前で止まる。
    pub cancelled: &'a AtomicBool,
}

/// 名前の場所。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub path: PathBuf,
    /// 名前だけの範囲（変数とプロパティの `$` と、名前空間は含まない）。
    pub range: TextRange,
}

/// 見つかった参照。どれも、ファイルと位置の順。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct References {
    /// 宣言。変数では、最初に値を入れた場所。PHP の標準の宣言はソースがないので、含まない。
    pub declarations: Vec<Location>,
    /// 確かな参照。
    pub references: Vec<Location>,
    /// 同じ名前だが、その記号を指すか分からないもの（持ち主の型が分からない、文字列や docblock の中など）。
    pub maybe: Vec<Location>,
}

/// 検索を終えられなかった理由。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    Cancelled,
    /// 候補のファイルを読めない。索引が古い。
    Unreadable(PathBuf),
}

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("取り消した"),
            Self::Unreadable(path) => write!(f, "{} を読めない", path.display()),
        }
    }
}

impl Error for Stopped {}

/// `symbol` の参照。`file` は、記号を尋ねたファイル（変数は、このファイルだけを探す）。
///
/// 上書きの関係にある別の宣言への参照は、含まない。
///
/// # Errors
///
/// 取り消したときと、候補のファイルを読めないとき。
pub fn find(project: &Project, file: &Path, symbol: &Symbol) -> Result<References, Stopped> {
    let Some(target) = Target::of(symbol, project.index) else {
        return variable(project, file, symbol);
    };
    let declarations = project.declarations(symbol);
    let mut found = References::default();
    for (path, hits) in project.scan(&target, project.reaches_outside(symbol), None)? {
        let locate = |range| Location {
            path: path.clone(),
            range,
        };
        let references = hits.references.into_iter().chain(hits.aliased);
        found.references.extend(references.map(locate));
        found.maybe.extend(hits.maybe.into_iter().map(locate));
    }
    found.declarations = declarations;
    found.sort();
    Ok(found)
}

fn variable(project: &Project, file: &Path, symbol: &Symbol) -> Result<References, Stopped> {
    let Symbol::Variable(declared) = symbol else {
        return Ok(References::default());
    };
    let locate = |range| Location {
        path: file.to_owned(),
        range,
    };
    project.with_program(file, |program| {
        let mut found = References::default();
        if let Some(variable) = Scopes::of(program).at(*declared) {
            let (declarations, references) = variable
                .ranges
                .into_iter()
                .partition::<Vec<_>, _>(|range| range.end == declared.end);
            found
                .declarations
                .extend(declarations.into_iter().map(locate));
            found.references.extend(references.into_iter().map(locate));
            found.maybe.extend(variable.maybe.into_iter().map(locate));
        }
        found
    })
}

impl References {
    fn sort(&mut self) {
        for list in [
            &mut self.declarations,
            &mut self.references,
            &mut self.maybe,
        ] {
            list.sort_unstable();
            list.dedup();
        }
    }
}

impl Project<'_> {
    /// `path` が、プロジェクトの外（依存するパッケージなど）のファイルか。
    #[must_use]
    pub fn is_outside(&self, path: &Path) -> bool {
        path.strip_prefix(self.root)
            .map_or(true, |inner| inner.starts_with("vendor"))
    }

    /// `path` を読んで、構文木を `use_program` に渡す。
    pub(crate) fn with_program<T>(
        &self,
        path: &Path,
        use_program: impl FnOnce(&Program) -> T,
    ) -> Result<T, Stopped> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(Stopped::Cancelled);
        }
        let Some(source) = (self.read)(path) else {
            return Err(Stopped::Unreadable(path.to_owned()));
        };
        let arena = LocalArena::new();
        Ok(use_program(parse(&arena, &source)))
    }

    /// `target` の名前のあるファイルを調べる。`outside` なら、プロジェクトの外のファイルも含める。
    pub(crate) fn scan(
        &self,
        target: &Target,
        outside: bool,
        new_name: Option<&str>,
    ) -> Result<Vec<(PathBuf, Hits)>, Stopped> {
        let candidates: Vec<&Path> = self
            .index
            .files_with(target.name())
            .filter(|path| outside || !self.is_outside(path))
            .collect();
        candidates
            .into_par_iter()
            .map(|path| {
                let scanned = self.with_program(path, |program| {
                    scan::scan(program, self.index, target, new_name)
                });
                Ok((path.to_owned(), scanned?))
            })
            .collect()
    }

    /// 変数でない記号の、ソースのある宣言。
    fn declarations(&self, symbol: &Symbol) -> Vec<Location> {
        self.declared(symbol)
            .filter_map(|(path, range)| {
                let path = path?.to_owned();
                Some(Location { path, range })
            })
            .collect()
    }

    /// プロジェクトの外から使われうる記号か。外にも宣言があるかで決める。
    fn reaches_outside(&self, symbol: &Symbol) -> bool {
        self.declared(symbol)
            .any(|(path, _)| path.is_none_or(|path| self.is_outside(path)))
    }

    /// 変数でない記号の宣言。PHP の標準の宣言では、ファイルは `None`。
    fn declared(&self, symbol: &Symbol) -> impl Iterator<Item = (Option<&Path>, TextRange)> {
        let (class, function) = match symbol {
            Symbol::Function(name) => (None, Some(&**name)),
            Symbol::Class(name) => (Some(&**name), None),
            Symbol::Method { class, .. }
            | Symbol::Property { class, .. }
            | Symbol::Constant { class, .. } => (Some(&**class), None),
            Symbol::Variable(_) => (None, None),
        };
        let member = match symbol {
            Symbol::Method { name, .. } => Some((MemberKind::Method, name.clone())),
            Symbol::Property { name, .. } => Some((MemberKind::Property, name.clone())),
            Symbol::Constant { name, .. } => Some((MemberKind::Constant, name.clone())),
            _ => None,
        };
        let classes = class.into_iter().flat_map(|name| self.index.classes(name));
        let functions = function
            .into_iter()
            .flat_map(|name| self.index.functions(name));
        classes
            .filter_map(move |(path, class)| match &member {
                Some((kind, name)) => Some((path, kind.declared(class, name)?.0)),
                None => Some((path, class.range.last(short(&class.name).len()))),
            })
            .chain(functions.map(|(path, function)| (path, function.range)))
    }
}
