//! 名前の変更。
//!
//! 編集を答えるだけで、ファイルは変えない。確かな参照だけを変え、同じ名前だが分からないものは
//! [`Rename::maybe`] で知らせる。

mod family;
mod name;

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::index::Index;
use crate::infer::Symbol;
use crate::parse::TextRange;
use crate::references::{
    Hits, Location, Member, MemberKind, Occurrences, Project, Scopes, Stopped, Target, short,
};

/// 改名の結果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rename {
    /// 新しい名前に置き換える範囲。ファイルと位置の順。
    pub edits: Vec<Location>,
    /// 同じ名前だが、その記号を指すか分からないので、変えないもの。
    pub maybe: Vec<Location>,
    /// クラスと同じ名前だったファイルと、新しい名前に合わせたパス（PSR-4）。
    pub files: Vec<(PathBuf, PathBuf)>,
    /// 索引にない祖先。上書きの関係を確かめられなかった。
    pub unknown_ancestors: Vec<String>,
}

/// 改名しない理由。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Stopped(Stopped),
    /// 新しい名前が、PHP の名前として正しくない。
    InvalidName(String),
    /// PHP が意味を決めている名前（`__construct`・`$this` など）。
    Predefined(String),
    /// 宣言が見つからない。
    NotDeclared(String),
    /// プロジェクトの外の宣言に関わる。PHP の標準の宣言では、場所は `None`。
    Outside {
        symbol: String,
        location: Option<Location>,
    },
    /// 新しい名前が、すでに使われている。PHP の標準の宣言では、場所は `None`。
    Conflict {
        name: String,
        location: Option<Location>,
    },
    /// 索引と、ファイルの内容が合わない。
    Outdated(PathBuf),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let place = |location: &Option<Location>| match location {
            Some(location) => location.path.display().to_string(),
            None => "PHP の標準の宣言".to_owned(),
        };
        match self {
            Self::Stopped(stopped) => stopped.fmt(f),
            Self::InvalidName(name) => write!(f, "{name} は、名前として正しくない"),
            Self::Predefined(name) => write!(f, "{name} は、PHP が意味を決めている名前"),
            Self::NotDeclared(name) => write!(f, "{name} の宣言が見つからない"),
            Self::Outside { symbol, location } => {
                let place = place(location);
                write!(f, "プロジェクトの外の {symbol} に関わる（{place}）")
            }
            Self::Conflict { name, location } => {
                write!(f, "{name} は、すでに使われている（{}）", place(location))
            }
            Self::Outdated(path) => write!(f, "{} の索引が古い", path.display()),
        }
    }
}

impl Error for Refusal {}

impl From<Stopped> for Refusal {
    fn from(stopped: Stopped) -> Self {
        Self::Stopped(stopped)
    }
}

/// `symbol` の名前を `new_name`（`$` と名前空間は付けない）に変える編集。
///
/// `file` は、記号を尋ねたファイル。メソッドなどは、上書き・実装の関係にある宣言もまとめて変える。
///
/// # Errors
///
/// 変えると壊れるときと、確かめられないとき。
pub fn rename(
    project: &Project,
    file: &Path,
    symbol: &Symbol,
    new_name: &str,
) -> Result<Rename, Refusal> {
    if !name::is_valid(symbol, new_name) {
        return Err(Refusal::InvalidName(new_name.to_owned()));
    }
    let mut renaming = Renaming {
        project,
        new_name,
        result: Rename::default(),
    };
    let old_name = match symbol {
        Symbol::Variable(declared) => renaming.variable(file, *declared)?,
        Symbol::Class(class) => renaming.class(class)?,
        Symbol::Function(function) => renaming.function(function)?,
        Symbol::Method { class, name } => {
            if name::is_magic(name) {
                return Err(Refusal::Predefined(name.to_string()));
            }
            renaming.member(MemberKind::Method, class, name)?
        }
        Symbol::Property { class, name } => renaming.member(MemberKind::Property, class, name)?,
        Symbol::Constant { class, name } => renaming.member(MemberKind::Constant, class, name)?,
    };
    if old_name == new_name {
        return Ok(Rename::default());
    }
    renaming.finish(&old_name, symbol)
}

struct Renaming<'a> {
    project: &'a Project<'a>,
    new_name: &'a str,
    result: Rename,
}

impl Renaming<'_> {
    fn index(&self) -> &Index {
        self.project.index
    }

    fn variable(&mut self, file: &Path, declared: TextRange) -> Result<String, Refusal> {
        let (found, taken) = self.occurrences(file, declared)?;
        let Some(found) = found else {
            return Err(Refusal::NotDeclared(format!("@{}", declared.start)));
        };
        if name::is_predefined(&found.name) {
            return Err(Refusal::Predefined(format!("${}", found.name)));
        }
        if let Some(parameter) = found.parameters.iter().find(|p| p.promoted) {
            // プロパティも宣言しているので、プロパティとして変える。
            let classes = self.index().file(file).map(|summary| &summary.classes);
            let class = classes.into_iter().flatten().find(|class| {
                let property = MemberKind::Property.declared(class, &found.name);
                property.is_some_and(|(range, _)| range == parameter.range)
            });
            let Some(class) = class.map(|class| class.name.clone()) else {
                return Err(Refusal::NotDeclared(format!("${}", found.name)));
            };
            return self.member(MemberKind::Property, &class, &found.name);
        }
        if let Some(range) = taken {
            return Err(self.conflict(file, range));
        }
        for parameter in &found.parameters {
            if let Some(function) = parameter.function.and_then(|at| self.declared_at(file, at)) {
                self.arguments(function, &found.name)?;
            }
        }
        self.add_variable(file, &found);
        Ok(found.name)
    }

    /// `at` の変数の場所すべてと、同じ範囲にすでにある、新しい名前の変数の場所。
    fn occurrences(
        &self,
        file: &Path,
        at: TextRange,
    ) -> Result<(Option<Occurrences>, Option<TextRange>), Stopped> {
        self.project.with_program(file, |program| {
            let scopes = Scopes::of(program);
            let found = scopes.at(at);
            let taken = found
                .as_ref()
                .filter(|found| found.name != self.new_name)
                .and_then(|found| scopes.taken(found, self.new_name));
            (found, taken)
        })
    }

    fn add_variable(&mut self, file: &Path, found: &Occurrences) {
        self.edit(file, &found.ranges);
        let maybe = found.maybe.iter().map(|range| located(file, *range));
        self.result.maybe.extend(maybe);
    }

    /// 名前が `at` にある関数かメソッド。
    fn declared_at(&self, file: &Path, at: TextRange) -> Option<Target> {
        let summary = self.index().file(file)?;
        let mut functions = summary.functions.iter();
        if let Some(function) = functions.find(|function| function.range == at) {
            return Some(Target::Function(function.name.to_string()));
        }
        summary.classes.iter().find_map(|class| {
            let method = class.methods.iter().find(|method| method.range == at)?;
            Some(self.method(&class.name, &method.name))
        })
    }

    fn method(&self, class: &str, name: &str) -> Target {
        let owners = [class].into_iter();
        Target::Member(Member::new(MemberKind::Method, name, owners, self.index()))
    }

    /// `function` に渡す、名前付き引数。
    fn arguments(&mut self, function: Target, name: &str) -> Result<(), Refusal> {
        let target = Target::Argument {
            function: Box::new(function),
            name: name.to_owned(),
        };
        for (path, hits) in self.project.scan(&target, false, None)? {
            self.add(&path, hits);
        }
        Ok(())
    }

    fn class(&mut self, class: &str) -> Result<String, Refusal> {
        let old_name = short(class).to_owned();
        let declared: Vec<_> = self
            .index()
            .classes(class)
            .map(|(path, class)| (path.map(Path::to_owned), class.range))
            .collect();
        self.declarations(class, &declared)?;
        let renamed = sibling(class, self.new_name);
        if !renamed.eq_ignore_ascii_case(class)
            && let Some((path, other)) = self.index().classes(&renamed).next()
        {
            return Err(conflict(&renamed, path, other.range));
        }
        self.names(&Target::Class(class.to_owned()))?;
        for (path, _) in declared {
            if let Some(path) = path
                && path.file_stem().is_some_and(|stem| *stem == *old_name)
            {
                let renamed = path.with_file_name(format!("{}.php", self.new_name));
                self.result.files.push((path, renamed));
            }
        }
        Ok(old_name)
    }

    fn function(&mut self, function: &str) -> Result<String, Refusal> {
        let declared: Vec<_> = self
            .index()
            .functions(function)
            .map(|(path, function)| (path.map(Path::to_owned), function.range))
            .collect();
        self.declarations(function, &declared)?;
        // 名前空間の中の関数は、外の同じ名前の関数への呼び出しを奪う。
        let renamed = sibling(function, self.new_name);
        if !renamed.eq_ignore_ascii_case(function) {
            for name in [&*renamed, self.new_name] {
                if let Some((path, other)) = self.index().functions(name).next() {
                    return Err(conflict(name, path, other.range));
                }
            }
        }
        self.names(&Target::Function(function.to_owned()))?;
        Ok(short(function).to_owned())
    }

    /// クラスか関数の宣言を変える。
    fn declarations(
        &mut self,
        symbol: &str,
        declared: &[(Option<PathBuf>, TextRange)],
    ) -> Result<(), Refusal> {
        if declared.is_empty() {
            return Err(Refusal::NotDeclared(symbol.to_owned()));
        }
        for (path, range) in declared {
            let path = self.inside(symbol, path.as_deref(), *range)?.to_owned();
            self.edit(&path, &[*range]);
        }
        Ok(())
    }

    /// クラスか関数の、書かれた名前を変える。
    fn names(&mut self, target: &Target) -> Result<(), Refusal> {
        for (path, hits) in self.project.scan(target, false, Some(self.new_name))? {
            let edited = !hits.references.is_empty()
                || self.result.edits.iter().any(|edit| edit.path == path);
            if let Some(range) = hits.taken.first().filter(|_| edited) {
                return Err(self.conflict(&path, *range));
            }
            self.add(&path, hits);
        }
        Ok(())
    }

    fn member(&mut self, kind: MemberKind, class: &str, name: &str) -> Result<String, Refusal> {
        let project = self.project;
        let family = family::of(project.index, kind, class, name);
        if family.declarations.is_empty() {
            return Err(Refusal::NotDeclared(format!("{class}::{name}")));
        }
        let mut declared = Vec::new();
        for declaration in &family.declarations {
            let symbol = format!("{}::{name}", declaration.class.name);
            let path = self.inside(&symbol, declaration.path, declaration.range)?;
            declared.push((path, declaration.range));
        }
        let owners = || family.declarations.iter().map(|d| &*d.class.name);
        if !kind.same_name(name, self.new_name) {
            for owner in owners() {
                let descendants = project.index.descendants(owner).into_iter();
                let related = descendants.map(|(_, class)| &*class.name).chain([owner]);
                for class in related {
                    self.check_member(kind, class)?;
                }
            }
        }

        let target = Target::Member(Member::new(kind, name, owners(), project.index));
        for (path, hits) in project.scan(&target, false, None)? {
            self.add(&path, hits);
        }
        for ((path, range), owner) in declared.iter().zip(owners()) {
            self.edit(path, &[*range]);
            if kind == MemberKind::Property {
                self.promoted(path, *range, owner)?;
            }
        }
        self.result.unknown_ancestors = family.unknown;
        Ok(name.to_owned())
    }

    /// `class` から、新しい名前のメンバーがすでに使えないこと。
    fn check_member(&self, kind: MemberKind, class: &str) -> Result<(), Refusal> {
        let Some(owner) = kind.owner(self.index(), class, self.new_name) else {
            return Ok(());
        };
        let (path, _) = self
            .index()
            .classes(&owner.name)
            .find(|(_, class)| std::ptr::eq(*class, owner))
            .unwrap_or((None, owner));
        let range = kind.declared(owner, self.new_name).map(|(range, _)| range);
        let name = format!("{}::{}", owner.name, self.new_name);
        Err(conflict(&name, path, range.unwrap_or_default()))
    }

    /// コンストラクターの引数で宣言したプロパティなら、引数としても変える。
    fn promoted(&mut self, file: &Path, at: TextRange, class: &str) -> Result<(), Refusal> {
        let (Some(found), taken) = self.occurrences(file, at)? else {
            return Ok(());
        };
        if let Some(range) = taken {
            return Err(self.conflict(file, range));
        }
        self.add_variable(file, &found);
        self.arguments(self.method(class, "__construct"), &found.name)
    }

    /// プロジェクトの中の宣言なら、そのファイル。
    fn inside<'p>(
        &self,
        symbol: &str,
        path: Option<&'p Path>,
        range: TextRange,
    ) -> Result<&'p Path, Refusal> {
        path.filter(|path| !self.project.is_outside(path))
            .ok_or_else(|| Refusal::Outside {
                symbol: symbol.to_owned(),
                location: path.map(|path| located(path, range)),
            })
    }

    fn conflict(&self, path: &Path, range: TextRange) -> Refusal {
        conflict(self.new_name, Some(path), range)
    }

    fn add(&mut self, path: &Path, hits: Hits) {
        self.edit(path, &hits.references);
        self.edit(path, &hits.overrides);
        let maybe = hits.maybe.into_iter().map(|range| located(path, range));
        self.result.maybe.extend(maybe);
    }

    fn edit(&mut self, path: &Path, ranges: &[TextRange]) {
        let edits = ranges.iter().map(|range| located(path, *range));
        self.result.edits.extend(edits);
    }

    /// 変える場所に、いまも元の名前があることを確かめる。
    fn finish(mut self, old_name: &str, symbol: &Symbol) -> Result<Rename, Refusal> {
        for list in [&mut self.result.edits, &mut self.result.maybe] {
            list.sort_unstable();
            list.dedup();
        }
        let ignores_case = matches!(
            symbol,
            Symbol::Class(_) | Symbol::Function(_) | Symbol::Method { .. }
        );
        let mut files: BTreeMap<&Path, Vec<TextRange>> = BTreeMap::new();
        for edit in &self.result.edits {
            files.entry(&edit.path).or_default().push(edit.range);
        }
        for (path, ranges) in files {
            let Some(source) = (self.project.read)(path) else {
                return Err(Stopped::Unreadable(path.to_owned()).into());
            };
            let same = |range: &TextRange| {
                let written = source.get(range.start as usize..range.end as usize);
                written.is_some_and(|written| {
                    written == old_name.as_bytes()
                        || ignores_case && written.eq_ignore_ascii_case(old_name.as_bytes())
                })
            };
            if !ranges.iter().all(same) {
                return Err(Refusal::Outdated(path.to_owned()));
            }
        }
        Ok(self.result)
    }
}

fn located(path: &Path, range: TextRange) -> Location {
    Location {
        path: path.to_owned(),
        range,
    }
}

fn conflict(name: &str, path: Option<&Path>, range: TextRange) -> Refusal {
    Refusal::Conflict {
        name: name.to_owned(),
        location: path.map(|path| located(path, range)),
    }
}

/// `full` と同じ名前空間の、`name` の完全な名前。
fn sibling(full: &str, name: &str) -> String {
    match full.rsplit_once('\\') {
        Some((namespace, _)) => format!("{namespace}\\{name}"),
        None => name.to_owned(),
    }
}
