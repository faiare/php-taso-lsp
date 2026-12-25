//! ファイルを移すときの、名前空間・クラスの名前・参照の書き換え。
//!
//! 編集は、移す前のパスで答える。移した先の名前が `composer.json` の `psr-4` から確かに決まるファイルだけを
//! 書き換え、決まらないものは [`Moved::kept`] で知らせる。
//!
//! 一緒に移すファイルの名前の変更をすべて決めてから、参照を 1 度に書き換える。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use mago_syntax::cst::{Program, Statement};
use rayon::prelude::*;

use super::remaining::{Names, mentions};
use super::rewrite::{
    Declaration, Relocation, Renames, block_at, block_starts, declarations, join, key,
    namespace_of, rewrite,
};
use super::{located, name};
use crate::composer::{Autoload, Named};
use crate::index::Index;
use crate::infer::Symbol;
use crate::locale::{Locale, localized};
use crate::names::ImportKind;
use crate::parse::TextRange;
use crate::references::{Location, Project, Stopped, Target, constant_name, short};

/// ファイルを移すときの編集。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Moved {
    /// 置き換える範囲と、新しい内容。移す前のファイルと位置の順。同じ位置のものは、書く順。
    pub edits: Vec<(Location, String)>,
    /// 前の名前に見えるが、指すものが分からないので、変えないもの。
    pub maybe: Vec<Location>,
    /// 索引に入らないファイルとコメントに書かれた、前の完全な名前と、クラスの残らない名前空間。変えないもの。
    /// 範囲は名前空間を含む。
    pub remaining: Vec<Location>,
    /// 名前を変えなかったファイル（移す前のパス）と、その理由。
    pub kept: Vec<(PathBuf, Kept)>,
}

/// 移すファイルの名前を変えなかった理由。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    /// 索引にない。すでに移した後か、調べないファイル。
    NotIndexed,
    /// プロジェクトの外のファイル。
    Outside,
    /// 移した先が、`psr-4` のどのディレクトリにもない。
    NotAutoloaded,
    /// ファイルの名前と場所に合うクラスがない。
    Mismatched,
    /// 移した先のパスが、クラスの名前にならない。
    InvalidName(String),
    /// 移した先の名前が、すでに使われている。
    Conflict(String),
    /// 名前空間の宣言を書ける場所がない。
    NoPlace,
    /// UTF-8 でないので、位置を決められない。
    NotUtf8,
}

impl Kept {
    /// 利用者に見せる文。
    #[must_use]
    pub fn text(&self, locale: Locale) -> String {
        match self {
            Self::NotIndexed => localized!(
                locale,
                "the original file is not indexed",
                "移す前のファイルが索引にない"
            ),
            Self::Outside => {
                localized!(locale, "outside the project", "プロジェクトの外のファイル")
            }
            Self::NotAutoloaded => localized!(
                locale,
                "the destination is not covered by psr-4 in composer.json",
                "移した先が composer.json の psr-4 にない"
            ),
            Self::Mismatched => localized!(
                locale,
                "the file path does not match the class name",
                "ファイルのパスとクラスの名前が合っていない"
            ),
            Self::InvalidName(name) => localized!(
                locale,
                "{name} is not a valid class name",
                "{name} は、クラスの名前として使えない"
            ),
            Self::Conflict(name) => localized!(
                locale,
                "{name} already exists",
                "{name} は、すでに使われている"
            ),
            Self::NoPlace => localized!(
                locale,
                "there is no place for a namespace declaration",
                "名前空間を書ける場所がない"
            ),
            Self::NotUtf8 => localized!(locale, "not UTF-8", "UTF-8 でない"),
        }
    }
}

/// 移すことで名前の変わるファイル。
struct Step {
    path: PathBuf,
    relocation: Relocation,
    renames: Vec<(Declaration, String)>,
}

/// `moves` の前のパスを後のパスに移すときの編集。ディレクトリなら、中のファイルをすべて移す。
///
/// まだ移していないものとして、`project` を調べる。
///
/// # Errors
///
/// 取り消したときと、候補のファイルを読めないとき。
pub fn moved(project: &Project, moves: &[(PathBuf, PathBuf)]) -> Result<Moved, Stopped> {
    let mut result = Moved::default();
    let autoload = Autoload::read(project.folders.iter().map(|folder| {
        let composer = (project.read)(&folder.join("composer.json"));
        (folder, composer.unwrap_or_default())
    }));
    let mut steps = Vec::new();
    for (from, to) in destinations(project.index, moves, &mut result) {
        if project.is_outside(&from) {
            result.kept.push((from, Kept::Outside));
            continue;
        }
        match project.with_program(&from, |program| plan(&autoload, program, &from, &to))? {
            Ok(Some((relocation, renames))) => steps.push(Step {
                path: from,
                relocation,
                renames,
            }),
            Ok(None) => {}
            Err(kept) => result.kept.push((from, kept)),
        }
    }
    drop_conflicts(project.index, &mut steps, &mut result.kept);
    result.kept.sort_by(|(a, _), (b, _)| a.cmp(b));

    let mut renames = Renames::default();
    for (old, new) in steps.iter().flat_map(|step| &step.renames) {
        renames.insert(old.kind, &old.name, new.clone());
    }
    let mut files: BTreeMap<PathBuf, Found> = BTreeMap::new();
    for step in &steps {
        files.entry(step.path.clone()).or_default();
        for (old, new) in &step.renames {
            for (path, range) in declared(project.index, old.kind, &old.name) {
                // 前の名前の宣言が残るので、そちらを指していた参照があるかもしれない。
                if let Some(path) = path.filter(|path| *path != step.path) {
                    result.maybe.push(located(path, range));
                }
            }
            let target = match old.kind {
                ImportKind::Class => Target::Class(old.name.clone()),
                ImportKind::Function => Target::Function(old.name.clone()),
                ImportKind::Constant => Target::GlobalConstant(old.name.clone()),
            };
            // 文章の中の短い名前は、変わらなければ直さなくてよい。
            let is_kept = !namespace_of(&old.name).is_empty() && short(&old.name) == short(new);
            for (path, hits) in project.scan(&target, false, None)? {
                if hits.references.is_empty() && hits.aliased.is_empty() && hits.maybe.is_empty() {
                    continue;
                }
                let found = files.entry(path).or_default();
                found.references.extend(hits.references);
                found.references.extend(hits.aliased);
                let maybe = hits.maybe.into_iter().map(|range| (range, is_kept));
                found.maybe.extend(maybe);
            }
        }
    }
    let relocations: HashMap<&Path, &Relocation> = steps
        .iter()
        .map(|step| (&*step.path, &step.relocation))
        .collect();
    let files: Result<Vec<_>, Stopped> = files
        .into_par_iter()
        .map(|(path, found)| {
            let relocation = relocations.get(&*path).copied();
            let (edits, maybe) = project.with_program(&path, |program| {
                found.rewrite(project.index, &renames, program, relocation)
            })?;
            Ok((path, edits, maybe))
        })
        .collect();
    for (path, edits, maybe) in files? {
        let edits = edits
            .into_iter()
            .map(|(range, text)| (located(&path, range), text));
        result.edits.extend(edits);
        let maybe = maybe.into_iter().map(|range| located(&path, range));
        result.maybe.extend(maybe);
    }
    result.maybe.sort_unstable();
    result.maybe.dedup();
    let changed = steps.iter().flat_map(|step| &step.renames);
    let names = changed.map(|(old, _)| &*old.name);
    let names = Names::new(names, emptied(project.index, &steps));
    let edits = result.edits.iter().map(|(place, _)| place);
    result.remaining = mentions(project, &names, edits.chain(&result.maybe))?;
    Ok(result)
}

/// 1 つのファイルで見つけた、前の名前。
#[derive(Default)]
struct Found {
    references: Vec<TextRange>,
    /// 2 つ目の値は、短い名前が変わらないか。
    maybe: Vec<(TextRange, bool)>,
}

impl Found {
    /// 編集と、変えなかった場所。
    fn rewrite(
        self,
        index: &Index,
        renames: &Renames,
        program: &Program,
        relocation: Option<&Relocation>,
    ) -> (Vec<(TextRange, String)>, Vec<TextRange>) {
        let bytes = program.source_text;
        let qualified = |range: &TextRange| bytes[..range.start as usize].ends_with(b"\\");
        let maybe = self.maybe.into_iter();
        let maybe = maybe.filter(|(range, is_kept)| !is_kept || qualified(range));
        let mut maybe: Vec<TextRange> = maybe.map(|(range, _)| range).collect();
        let Ok(source) = str::from_utf8(bytes) else {
            maybe.extend(self.references);
            return (Vec::new(), maybe);
        };
        let rewritten = rewrite(index, renames, program, source, relocation);
        // 参照の検索が見つけて、ここで調べなかったものを、黙って残さない。
        let missed = self.references.into_iter();
        maybe.extend(missed.filter(|range| rewritten.seen.binary_search(range).is_err()));
        maybe.extend(rewritten.unknown);
        let edits = rewritten.edits.into_iter();
        (edits.map(|edit| (edit.range, edit.text)).collect(), maybe)
    }
}

/// 移すファイルそれぞれの、前と後のパス。
fn destinations(
    index: &Index,
    moves: &[(PathBuf, PathBuf)],
    result: &mut Moved,
) -> BTreeMap<PathBuf, PathBuf> {
    let mut files = BTreeMap::new();
    // データベースの構造 `*-schema.sql` も索引にある。
    let is_php = |path: &Path| path.extension().is_some_and(|extension| extension == "php");
    for path in index.paths().filter(|path| is_php(path)) {
        // ディレクトリと、その中のファイルを別々に移すなら、内側のものに従う。
        let step = moves
            .iter()
            .filter(|(from, _)| path.starts_with(from))
            .max_by_key(|(from, _)| from.components().count());
        if let Some((from, to)) = step
            && let Ok(inner) = path.strip_prefix(from)
        {
            // 空のパスをつなぐと、終わりに `/` が付く。
            let to = if inner.as_os_str().is_empty() {
                to.clone()
            } else {
                to.join(inner)
            };
            if to != *path {
                files.insert(path.to_owned(), to);
            }
        }
    }
    for (from, to) in moves {
        if is_php(from) && from != to && !files.contains_key(from) {
            result.kept.push((from.clone(), Kept::NotIndexed));
        }
    }
    files
}

type Plan = Option<(Relocation, Vec<(Declaration, String)>)>;

/// `from` を `to` に移すときの、宣言の新しい名前。変えなくてよければ `None`。
fn plan(autoload: &Autoload, program: &Program, from: &Path, to: &Path) -> Result<Plan, Kept> {
    let declared = declarations(program);
    let classes: Vec<&Declaration> = declared
        .iter()
        .filter(|declaration| declaration.kind == ImportKind::Class)
        .collect();
    if classes.is_empty() {
        return Ok(None);
    }
    let (before, after) = (autoload.names(from), autoload.names(to));
    let is_named = |names: &[Named], class: &str| names.iter().any(|named| named.class == class);
    if classes.iter().any(|class| is_named(&after, &class.name)) {
        return Ok(None);
    }
    let stem = from.file_stem().and_then(|stem| stem.to_str());
    let main = classes
        .iter()
        .find(|class| Some(short(&class.name)) == stem)
        .filter(|class| before.is_empty() || is_named(&before, &class.name));
    let Some(main) = main else {
        // 場所と名前に関係がなかったのなら、関係のない所へ移しても変わらない。
        let related = !after.is_empty() || !before.is_empty();
        return if related {
            Err(Kept::Mismatched)
        } else {
            Ok(None)
        };
    };
    // 前と同じ前置きで表せるなら、それを選ぶ。
    let prefix = before
        .iter()
        .find(|named| named.class == main.name)
        .map(|named| named.prefix);
    let same = after.iter().find(|named| Some(named.prefix) == prefix);
    let Some(new) = same.or(after.first()) else {
        let related = !before.is_empty() || from.file_stem() != to.file_stem();
        return if related {
            Err(Kept::NotAutoloaded)
        } else {
            Ok(None)
        };
    };
    let new = &new.class;
    let mut parts = new.split('\\');
    let class = Symbol::Class(new.as_str().into());
    let is_valid =
        parts.next_back().is_some_and(|n| name::is_valid(&class, n)) && parts.all(name::is_word);
    if !is_valid {
        return Err(Kept::InvalidName(new.clone()));
    }
    if str::from_utf8(program.source_text).is_err() {
        return Err(Kept::NotUtf8);
    }

    let starts = block_starts(program);
    let block = block_at(&starts, main.range.start);
    let (old_namespace, namespace) = (namespace_of(&main.name), namespace_of(new));
    let opens_with_php = matches!(program.statements.first(), Some(Statement::OpeningTag(_)));
    if block == 0 && !namespace.is_empty() && !opens_with_php {
        return Err(Kept::NoPlace);
    }
    let main = main.range;
    let moves_namespace = namespace != old_namespace;
    let renames = declared
        .into_iter()
        .filter(|declaration| block_at(&starts, declaration.range.start) == block)
        .filter_map(|declaration| {
            let name = if declaration.range == main {
                new.clone()
            } else if moves_namespace {
                join(namespace, short(&declaration.name))
            } else {
                return None;
            };
            Some((declaration, name))
        })
        .collect();
    let namespace = namespace.to_owned();
    Ok(Some((Relocation { block, namespace }, renames)))
}

/// 新しい名前が、残る宣言か、一緒に移すほかのものと重なるファイルを、名前を変えないものとする。
fn drop_conflicts(index: &Index, steps: &mut Vec<Step>, kept: &mut Vec<(PathBuf, Kept)>) {
    // 1 つやめると、その前の名前が残って、ほかと重なることがある。
    loop {
        let leaving: HashSet<(&Path, ImportKind, String)> = steps
            .iter()
            .flat_map(|step| {
                let old = step.renames.iter().map(|(old, _)| old);
                old.map(|old| (&*step.path, old.kind, key(old.kind, &old.name)))
            })
            .collect();
        let mut taken = HashSet::new();
        let conflict = steps.iter().enumerate().find_map(|(number, step)| {
            let name = step.renames.iter().find_map(|(old, new)| {
                let new_key = key(old.kind, new);
                let stays = declared(index, old.kind, new).into_iter().any(|(path, _)| {
                    path.is_none_or(|path| !leaving.contains(&(path, old.kind, new_key.clone())))
                });
                (stays || !taken.insert((old.kind, new_key))).then(|| new.clone())
            });
            Some((number, name?))
        });
        let Some((number, name)) = conflict else {
            return;
        };
        let step = steps.remove(number);
        kept.push((step.path, Kept::Conflict(name)));
    }
}

/// 移すとクラスが 1 つも残らなくなる名前空間（小文字）。
///
/// `services.yaml` の `App\Service\:` や `composer.json` の `psr-4` などが、何も指さなくなる。
fn emptied(index: &Index, steps: &[Step]) -> HashSet<String> {
    let outer = |name: &str| {
        let parents = std::iter::successors(Some(namespace_of(name).to_owned()), |namespace| {
            Some(namespace_of(namespace).to_owned())
        });
        parents.take_while(|namespace| !namespace.is_empty())
    };
    let renames = steps.iter().flat_map(|step| &step.renames);
    let classes = renames.filter(|(old, _)| old.kind == ImportKind::Class);
    let (old, new): (HashSet<String>, Vec<String>) = classes
        .map(|(old, new)| (old.name.to_ascii_lowercase(), new.to_ascii_lowercase()))
        .unzip();
    let mut emptied: HashSet<String> = old.iter().flat_map(|name| outer(name)).collect();
    let files = index.paths().filter_map(|path| index.file(path));
    let staying = files
        .flat_map(|file| &file.classes)
        .map(|class| class.name.to_ascii_lowercase())
        .filter(|name| !old.contains(name));
    for name in new.into_iter().chain(staying) {
        if emptied.is_empty() {
            break;
        }
        for namespace in outer(&name) {
            emptied.remove(&namespace);
        }
    }
    emptied
}

/// 完全な名前の宣言すべての、ファイルと短い名前の範囲。PHP の標準の宣言では、ファイルは `None`。
fn declared<'a>(
    index: &'a Index,
    kind: ImportKind,
    name: &str,
) -> Vec<(Option<&'a Path>, TextRange)> {
    match kind {
        ImportKind::Class => index.classes(name).map(|(p, c)| (p, c.range)).collect(),
        ImportKind::Function => index.functions(name).map(|(p, f)| (p, f.range)).collect(),
        ImportKind::Constant => {
            let constants = index.constants(name);
            constants.map(|(p, c)| (p, constant_name(c))).collect()
        }
    }
}
