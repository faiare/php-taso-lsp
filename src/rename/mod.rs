//! 名前の変更。
//!
//! 編集を答えるだけで、ファイルは変えない。確かな参照だけを変え、同じ名前だが分からないものは
//! [`Rename::maybe`] で知らせる。

mod family;
mod moved;
mod name;
mod remaining;
mod rewrite;

use std::collections::{BTreeMap, HashSet};
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::framework;
use crate::index::Index;
use crate::infer::Symbol;
use crate::locale::{Locale, localized};
use crate::parse::TextRange;
use crate::references::{
    Hits, Location, Member, MemberKind, Occurrences, Project, Scopes, Stopped, Target,
    constant_name, short,
};
use family::Family;
pub use moved::{Kept, Moved, moved};
use remaining::{Names, mentions};

/// 改名の結果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rename {
    /// 新しい名前に置き換える範囲。ファイルと位置の順。
    pub edits: Vec<Location>,
    /// 同じ名前だが、その記号を指すか分からないので、変えないもの。別の綴りで使っているものも含む。
    pub maybe: Vec<Location>,
    /// 索引に入らないファイルとコメントに書かれた、変える前の完全な名前。変えないもの。範囲は名前空間を含む。
    pub remaining: Vec<Location>,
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

impl Refusal {
    /// 利用者に見せる文。
    #[must_use]
    pub fn text(&self, locale: Locale) -> String {
        let place = |location: &Option<Location>| match location {
            Some(location) => location.path.display().to_string(),
            None => localized!(locale, "a built-in PHP declaration", "PHP の標準の宣言"),
        };
        match self {
            Self::Stopped(stopped) => stopped.text(locale),
            Self::InvalidName(name) => localized!(
                locale,
                "{name} is not a valid PHP name",
                "{name} は、PHP の名前として使えない"
            ),
            Self::Predefined(name) => localized!(
                locale,
                "{name} cannot be renamed because PHP gives it a special meaning",
                "{name} は、PHP が意味を決めている名前なので変えられない"
            ),
            Self::NotDeclared(name) => localized!(
                locale,
                "{name} cannot be renamed because its declaration was not found",
                "{name} の宣言が見つからないので変えられない"
            ),
            Self::Outside { symbol, location } => {
                let place = place(location);
                localized!(
                    locale,
                    "Cannot rename because {symbol}, which is outside the project, would also change ({place})",
                    "プロジェクトの外の {symbol} も変えることになるので変えられない（{place}）"
                )
            }
            Self::Conflict { name, location } => {
                let place = place(location);
                localized!(
                    locale,
                    "{name} already exists ({place})",
                    "{name} は、すでに使われている（{place}）"
                )
            }
            Self::Outdated(path) => {
                let path = path.display();
                localized!(
                    locale,
                    "{path} changed during the search. Try again",
                    "{path} の内容が、調べた後に変わった。もう一度行う"
                )
            }
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text(Locale::default()))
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
        Symbol::GlobalConstant(constant) => renaming.constant(constant)?,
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
    let mut result = renaming.finish(&old_name, symbol)?;
    if let Symbol::Class(name) | Symbol::Function(name) | Symbol::GlobalConstant(name) = symbol {
        let known = result.edits.iter().chain(&result.maybe);
        let names = Names::new([&**name], HashSet::new());
        result.remaining = mentions(project, &names, known)?;
    }
    Ok(result)
}

/// `symbol` の名前を変えられるか。新しい名前が決まる前に、宣言だけで分かることを確かめる。
///
/// # Errors
///
/// どんな名前にも変えられないとき。
pub fn prepare(project: &Project, file: &Path, symbol: &Symbol) -> Result<(), Refusal> {
    let mut renaming = Renaming {
        project,
        new_name: "",
        result: Rename::default(),
    };
    match symbol {
        Symbol::Variable(declared) => {
            let (found, _) = renaming.occurrences(file, *declared)?;
            let Some(found) = found else {
                return Err(Refusal::NotDeclared(format!("@{}", declared.start)));
            };
            if name::is_predefined(&found.name) {
                return Err(Refusal::Predefined(format!("${}", found.name)));
            }
            match renaming.promoted_owner(file, &found)? {
                Some(class) => {
                    renaming.family(MemberKind::Property, &class, &found.name)?;
                }
                None => return Ok(()),
            }
        }
        Symbol::Class(class) => {
            renaming.class_declarations(class)?;
        }
        Symbol::Function(function) => {
            renaming.declarations(function, &functions(project.index, function))?;
        }
        Symbol::GlobalConstant(constant) => {
            renaming.declarations(constant, &constants(project.index, constant))?;
        }
        Symbol::Method { class, name } => {
            if name::is_magic(name) {
                return Err(Refusal::Predefined(name.to_string()));
            }
            renaming.family(MemberKind::Method, class, name)?;
        }
        Symbol::Property { class, name } => {
            renaming.family(MemberKind::Property, class, name)?;
        }
        Symbol::Constant { class, name } => {
            renaming.family(MemberKind::Constant, class, name)?;
        }
    }
    Ok(())
}

struct Renaming<'a> {
    project: &'a Project<'a>,
    new_name: &'a str,
    result: Rename,
}

impl<'a> Renaming<'a> {
    fn index(&self) -> &'a Index {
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
        if let Some(class) = self.promoted_owner(file, &found)? {
            return self.member(MemberKind::Property, &class, &found.name);
        }
        if let Some(range) = taken {
            return Err(self.conflict(file, range));
        }
        for function in found.functions(self.index(), file) {
            self.arguments(function, &found.name)?;
        }
        self.add_variable(file, &found);
        Ok(found.name)
    }

    /// コンストラクターの引数で、プロパティも宣言しているなら、そのクラス。プロパティとして変える。
    fn promoted_owner(&self, file: &Path, found: &Occurrences) -> Result<Option<String>, Refusal> {
        let Some(parameter) = found.parameters.iter().find(|p| p.promoted) else {
            return Ok(None);
        };
        let classes = self.index().file(file).map(|summary| &summary.classes);
        let class = classes.into_iter().flatten().find(|class| {
            let property = MemberKind::Property.declared(class, &found.name);
            property.is_some_and(|(range, _)| range == parameter.range)
        });
        match class {
            Some(class) => Ok(Some(class.name.to_string())),
            None => Err(Refusal::NotDeclared(format!("${}", found.name))),
        }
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
        let mut edited = found.ranges.clone();
        edited.retain(|range| !found.attributes.contains(range));
        self.edit(file, &edited);
        let maybe = found.maybe.iter().chain(&found.attributes);
        let maybe = maybe.map(|range| located(file, *range));
        self.result.maybe.extend(maybe);
    }

    /// `function` に渡す、名前付き引数。
    fn arguments(&mut self, function: Target, name: &str) -> Result<(), Refusal> {
        for (path, hits) in self.project.arguments(function, name)? {
            self.add(&path, hits);
        }
        Ok(())
    }

    fn class(&mut self, class: &str) -> Result<String, Refusal> {
        let old_name = short(class).to_owned();
        let declared = self.class_declarations(class)?;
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

    fn class_declarations(&mut self, class: &str) -> Result<Vec<Declared>, Refusal> {
        let declared = self.index().classes(class);
        let declared: Vec<Declared> = declared
            .map(|(path, class)| (path.map(Path::to_owned), class.range))
            .collect();
        self.declarations(class, &declared)?;
        Ok(declared)
    }

    fn function(&mut self, function: &str) -> Result<String, Refusal> {
        let index = self.index();
        self.global(function, &Target::Function(function.to_owned()), |name| {
            functions(index, name)
        })
    }

    fn constant(&mut self, constant: &str) -> Result<String, Refusal> {
        let index = self.index();
        let target = Target::GlobalConstant(constant.to_owned());
        self.global(constant, &target, |name| constants(index, name))
    }

    /// 関数か、クラスの外の定数。`declared` は、完全な名前の宣言の場所。
    fn global(
        &mut self,
        symbol: &str,
        target: &Target,
        declared: impl Fn(&str) -> Vec<Declared>,
    ) -> Result<String, Refusal> {
        self.declarations(symbol, &declared(symbol))?;
        let old_name = short(symbol);
        // 名前空間の中の宣言は、外の同じ名前のものを使う場所を奪う。
        if !target.same_name(old_name, self.new_name) {
            for name in [&*sibling(symbol, self.new_name), self.new_name] {
                if let Some((path, range)) = declared(name).first() {
                    return Err(conflict(name, path.as_deref(), *range));
                }
            }
        }
        self.names(target)?;
        Ok(old_name.to_owned())
    }

    /// クラス・関数・定数の宣言を変える。
    fn declarations(&mut self, symbol: &str, declared: &[Declared]) -> Result<(), Refusal> {
        if declared.is_empty() {
            return Err(Refusal::NotDeclared(symbol.to_owned()));
        }
        for (path, range) in declared {
            let path = self.inside(symbol, path.as_deref(), *range)?.to_owned();
            self.edit(&path, &[*range]);
        }
        Ok(())
    }

    /// クラス・関数・定数の、書かれた名前を変える。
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

    /// 一緒に変える宣言。どれもプロジェクトの中にあること。
    fn family(&self, kind: MemberKind, class: &str, name: &str) -> Result<Family<'a>, Refusal> {
        let family = family::of(self.index(), kind, class, name);
        if family.declarations.is_empty() {
            return Err(Refusal::NotDeclared(format!("{class}::{name}")));
        }
        for declaration in &family.declarations {
            let symbol = format!("{}::{name}", declaration.class.name);
            self.inside(&symbol, declaration.path, declaration.range)?;
        }
        Ok(family)
    }

    fn member(&mut self, kind: MemberKind, class: &str, name: &str) -> Result<String, Refusal> {
        let project = self.project;
        let family = self.family(kind, class, name)?;
        let owners = || family.declarations.iter().map(|d| &*d.class.name);
        if !kind.same_name(name, self.new_name) {
            for owner in owners() {
                self.check_member(kind, owner)?;
                // 子から見えない宣言は、子の同じ名前のものとは別。
                if !family.hidden {
                    for (_, class) in project.index.descendants(owner) {
                        self.check_member(kind, &class.name)?;
                    }
                }
            }
        }

        let member = Member::new(kind, name, owners(), project.index);
        // フレームワークが別の綴りで呼ぶもの（スコープなど）は、新しい綴りが決まらないので知らせるだけ。
        if kind == MemberKind::Method {
            for owner in owners() {
                let symbol = Symbol::Method {
                    class: owner.into(),
                    name: name.into(),
                };
                for other in framework::other_names(project.index, &symbol) {
                    let target = Target::Member(member.renamed(other));
                    for (path, hits) in project.scan(&target, false, None)? {
                        let found = hits.references.into_iter().chain(hits.maybe);
                        let found = found.map(|range| located(&path, range));
                        self.result.maybe.extend(found);
                    }
                }
            }
        }
        for (path, hits) in project.scan(&Target::Member(member), false, None)? {
            self.add(&path, hits);
        }
        for declaration in &family.declarations {
            let Some(path) = declaration.path else {
                continue;
            };
            self.edit(path, &[declaration.range]);
            if kind == MemberKind::Property {
                self.promoted(path, declaration.range, &declaration.class.name)?;
            }
        }
        self.result.unknown_ancestors = family.unknown;
        Ok(name.to_owned())
    }

    /// `class` から、新しい名前のメンバーがすでに使えないこと。
    fn check_member(&self, kind: MemberKind, class: &str) -> Result<(), Refusal> {
        let Some((owner, declared)) = kind.owner(self.index(), class, self.new_name) else {
            return Ok(());
        };
        let (path, _) = self
            .index()
            .classes(&owner.name)
            .find(|(_, class)| std::ptr::eq(*class, owner))
            .unwrap_or((None, owner));
        let (range, private) = kind.declared(owner, declared).unwrap_or_default();
        if !owner.name.eq_ignore_ascii_case(class) && family::is_hidden(owner, private) {
            return Ok(());
        }
        let name = format!("{}::{declared}", owner.name);
        Err(conflict(&name, path, range))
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
        let constructor = Target::method(class, "__construct", self.index());
        self.arguments(constructor, &found.name)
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
        let edits = &self.result.edits;
        // `define` の文字列は、宣言として変える。
        self.result
            .maybe
            .retain(|place| edits.binary_search(place).is_err());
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

/// 宣言のファイルと、名前の範囲。PHP の標準の宣言では、ファイルは `None`。
type Declared = (Option<PathBuf>, TextRange);

fn functions(index: &Index, name: &str) -> Vec<Declared> {
    let declared = index.functions(name);
    declared
        .map(|(path, function)| (path.map(Path::to_owned), function.range))
        .collect()
}

fn constants(index: &Index, name: &str) -> Vec<Declared> {
    let declared = index.constants(name);
    declared
        .map(|(path, constant)| (path.map(Path::to_owned), constant_name(constant)))
        .collect()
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
