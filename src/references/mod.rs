//! 参照の検索。
//!
//! 候補のファイルを索引の単語（[`Index::files_with`]）で絞り、そのファイルだけを評価して確かめる。
//! 持ち主の型が分からない参照は、黙って除かずに [`References::maybe`] で返す。
//!
//! `new Foo` は、クラスの参照とし、コンストラクターの参照とはしない。

mod documented;
mod scan;
mod strings;
mod target;
mod variables;

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use mago_allocator::LocalArena;
use mago_syntax::cst::Program;
use rayon::prelude::*;

use crate::folders::Folders;
use crate::framework;
use crate::index::Index;
use crate::infer::Symbol;
use crate::locale::{Locale, localized};
use crate::parse::{Syntax, TextRange};

pub(crate) use documented::{Named, documented};
pub(crate) use scan::Hits;
pub(crate) use target::{
    Member, MemberKind, Target, constant_name, name_of_constant, receivers, short,
};
pub(crate) use variables::{Occurrences, Scopes, braced_name};

/// 検索の対象。
#[derive(Clone, Copy)]
pub struct Project<'a> {
    pub index: &'a Index,
    /// プロジェクトのフォルダー。この外と、直下の `vendor` は、プロジェクトの外とみなす。なければ、索引に
    /// あるものすべてを中とみなす。
    pub folders: &'a Folders,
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

impl Stopped {
    /// 利用者に見せる文。
    #[must_use]
    pub fn text(&self, locale: Locale) -> String {
        match self {
            Self::Cancelled => localized!(locale, "Cancelled", "取り消した"),
            Self::Unreadable(path) => {
                let path = path.display();
                localized!(locale, "Cannot read {path}", "{path} を読めない")
            }
        }
    }
}

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text(Locale::default()))
    }
}

impl Error for Stopped {}

/// 記号の名前のあるファイルを調べる。2 つ目の値が `true` なら、プロジェクトの外のファイルも含める。
type Scan<'a> = dyn Fn(&Target, bool) -> Result<Vec<(PathBuf, Hits)>, Stopped> + 'a;

/// `symbol` の参照。`file` は、記号を尋ねたファイル。変数は、このファイルと、名前付き引数だけを探す。
///
/// 上書きの関係にある別の宣言への参照は、含まない。
///
/// # Errors
///
/// 取り消したときと、候補のファイルを読めないとき。
pub fn find(project: &Project, file: &Path, symbol: &Symbol) -> Result<References, Stopped> {
    collect(
        project,
        file,
        symbol,
        BTreeSet::new(),
        &|target, outside| project.scan(target, outside, None),
    )
}

/// [`find`] のうち、`file` の中のもの。ほかのファイルは調べない。
///
/// # Errors
///
/// [`find`] と同じ。
pub fn find_in_file(
    project: &Project,
    file: &Path,
    symbol: &Symbol,
) -> Result<References, Stopped> {
    // 別名は、ほかのファイルで付けていることがある。
    let aliases = match Target::of(symbol, project.index) {
        Some(Target::Member(member)) => member.aliases(project.index),
        _ => BTreeSet::new(),
    };
    let mut found = collect(project, file, symbol, aliases, &|target, _| {
        let hits = project.with_program(file, |program| {
            scan::scan(program, project.index, target, None)
        });
        Ok(vec![(file.to_owned(), hits?)])
    })?;
    found.declarations.retain(|place| place.path == file);
    Ok(found)
}

/// `aliases` は、すでに分かっている、トレイトのメソッドの別名（小文字）。
fn collect(
    project: &Project,
    file: &Path,
    symbol: &Symbol,
    mut aliases: BTreeSet<String>,
    scan: &Scan,
) -> Result<References, Stopped> {
    let Some(target) = Target::of(symbol, project.index) else {
        return variable(project, file, symbol, scan);
    };
    let declarations = project.declarations(symbol);
    let outside = project.reaches_outside(symbol);
    let mut found = References::default();
    aliases.extend(framework::other_names(project.index, symbol));
    let mut files = Vec::new();
    for (path, hits) in scan(&target, outside)? {
        aliases.extend(hits.aliases.iter().map(|name| name.to_ascii_lowercase()));
        files.push((path, hits));
    }
    found.add(files);
    if let Target::Member(member) = &target {
        for alias in aliases {
            let renamed = Target::Member(member.renamed(alias));
            found.add(scan(&renamed, outside)?);
        }
    }
    if let Symbol::Property { class, name } = symbol {
        for location in &declarations {
            // コンストラクターの引数で宣言したものは、名前付き引数でも使う。
            let promoted = project.with_program(&location.path, |program| {
                Scopes::of(program).at(location.range).is_some()
            })?;
            if promoted {
                let constructor = Target::method(class, "__construct", project.index);
                found.add(scan(&Target::argument(constructor, name), false)?);
            }
        }
    }
    // `define` の文字列は、宣言。
    found.maybe.retain(|place| !declarations.contains(place));
    found.declarations = declarations;
    found.sort();
    Ok(found)
}

fn variable(
    project: &Project,
    file: &Path,
    symbol: &Symbol,
    scan: &Scan,
) -> Result<References, Stopped> {
    let Symbol::Variable(declared) = symbol else {
        return Ok(References::default());
    };
    let locate = |range| Location {
        path: file.to_owned(),
        range,
    };
    let mut found = References::default();
    let variable = project.with_program(file, |program| Scopes::of(program).at(*declared))?;
    if let Some(variable) = variable {
        for function in variable.functions(project.index, file) {
            found.add(scan(&Target::argument(function, &variable.name), false)?);
        }
        let (declarations, references): (Vec<_>, Vec<_>) = variable
            .ranges
            .into_iter()
            .partition(|range| range.end == declared.end);
        let declarations = declarations.into_iter().map(locate);
        found.declarations.extend(declarations);
        found.references.extend(references.into_iter().map(locate));
        found.maybe.extend(variable.maybe.into_iter().map(locate));
    }
    found.sort();
    Ok(found)
}

impl References {
    /// `other` を加える。
    pub(crate) fn merge(&mut self, other: Self) {
        self.declarations.extend(other.declarations);
        self.references.extend(other.references);
        self.maybe.extend(other.maybe);
        self.sort();
    }

    fn add(&mut self, files: Vec<(PathBuf, Hits)>) {
        for (path, hits) in files {
            let locate = |range| Location {
                path: path.clone(),
                range,
            };
            let references = hits.references.into_iter().chain(hits.aliased);
            self.references.extend(references.map(locate));
            self.maybe.extend(hits.maybe.into_iter().map(locate));
        }
    }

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
    ///
    /// 保存していない文書は、絶対パスでない名前を持ち、中とみなす。
    #[must_use]
    pub fn is_outside(&self, path: &Path) -> bool {
        match self.folders.split(path) {
            Some((_, inner)) => inner.starts_with("vendor"),
            None => path.is_absolute() && self.folders.iter().next().is_some(),
        }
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
        Ok(use_program(Syntax::of(path).parse(&arena, &source)))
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

    /// `function` に渡す、名前付き引数 `name`。
    pub(crate) fn arguments(
        &self,
        function: Target,
        name: &str,
    ) -> Result<Vec<(PathBuf, Hits)>, Stopped> {
        self.scan(&Target::argument(function, name), false, None)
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
        let (mut class, mut function, mut constant) = (None, None, None);
        match symbol {
            Symbol::Function(name) => function = Some(&**name),
            Symbol::GlobalConstant(name) => constant = Some(&**name),
            Symbol::Class(class_name)
            | Symbol::Method {
                class: class_name, ..
            }
            | Symbol::Property {
                class: class_name, ..
            }
            | Symbol::Constant {
                class: class_name, ..
            } => class = Some(&**class_name),
            Symbol::Variable(_) => {}
        }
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
        let constants = constant
            .into_iter()
            .flat_map(|name| self.index.constants(name));
        classes
            .filter_map(move |(path, class)| match &member {
                Some((kind, name)) => Some((path, kind.declared(class, name)?.0)),
                None => Some((path, class.range.last(short(&class.name).len()))),
            })
            .chain(functions.map(|(path, function)| (path, function.range)))
            .chain(constants.map(|(path, constant)| (path, constant_name(constant))))
    }
}
