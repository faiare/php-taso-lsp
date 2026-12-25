//! マイグレーションと `schema:dump` から分かる、データベースの表。

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use foldhash::HashMap;

use super::{FileSummary, Index};
use crate::framework::schema::{Columns, Condition, Operation};

type Tables = HashMap<Arc<str>, Arc<Columns>>;

/// アプリの `database` ディレクトリと、その中の `migrations` と `schema` のファイル。
///
/// 索引の写しごとに作り直さないように、作った表は共有する。
#[derive(Clone, Debug, Default)]
pub(super) struct Schemas(HashMap<Arc<Path>, Schema>);

#[derive(Clone, Debug, Default)]
struct Schema {
    files: Vec<usize>,
    /// 初めて尋ねられたときに作る。
    tables: Arc<OnceLock<Tables>>,
}

impl Schemas {
    pub(super) fn add(&mut self, file: usize, path: &Path, summary: &FileSummary) {
        if let Some(directory) = database(path, summary) {
            let schema = self.0.entry(directory.into()).or_default();
            schema.files.push(file);
            schema.tables = Arc::default();
        }
    }

    pub(super) fn forget(&mut self, file: usize, path: &Path, summary: &FileSummary) {
        if let Some(directory) = database(path, summary)
            && let Some(schema) = self.0.get_mut(directory)
        {
            schema.files.retain(|other| *other != file);
            schema.tables = Arc::default();
            if schema.files.is_empty() {
                self.0.remove(directory);
            }
        }
    }
}

/// 表を決めるファイル `path` のある、`database` ディレクトリ。
fn database<'a>(path: &'a Path, summary: &FileSummary) -> Option<&'a Path> {
    let facts = summary.framework.as_ref()?;
    let directory = path.parent()?;
    let name = directory.file_name()?;
    let is_migration = facts.migration.is_some() && name.eq_ignore_ascii_case("migrations");
    (facts.snapshot.is_some() || is_migration).then(|| directory.parent())?
}

impl Index {
    /// `file` から使う表 `name` の列。
    ///
    /// `file` を含むアプリかパッケージの `database` を、内側から順に探す。
    pub(crate) fn columns(&self, file: &Path, name: &str) -> Option<&Arc<Columns>> {
        file.ancestors().skip(1).find_map(|root| {
            let names = ["database", "Database"];
            let mut schemas = names
                .iter()
                .filter_map(|name| self.schemas.0.get(&*root.join(name)));
            schemas.find_map(|schema| {
                let tables = schema.tables.get_or_init(|| self.migrated(&schema.files));
                tables.get(name)
            })
        })
    }

    /// `files` を、Laravel と同じに適用した表。書き出した構造から始め、それに含まれていないマイグレーションを、
    /// 名前の順に重ねる。
    fn migrated(&self, files: &[usize]) -> Tables {
        let files = files.iter().filter_map(|file| self.files[*file].as_ref());
        let mut files: Vec<_> = files.collect();
        files.sort_unstable_by_key(|(path, _)| path.file_name());
        let mut tables = Tables::default();
        let mut migrated = HashSet::new();
        for (_, summary) in &files {
            let facts = summary.framework.as_ref();
            if let Some(snapshot) = facts.and_then(|facts| facts.snapshot.as_ref()) {
                let known = snapshot.tables.iter();
                tables.extend(known.map(|(name, columns)| (name.clone(), columns.clone())));
                migrated.extend(snapshot.migrated.iter().map(|name| &**name));
            }
        }
        for (path, summary) in files {
            let facts = summary.framework.as_ref();
            let name = path.file_stem().and_then(|name| name.to_str());
            if let Some(operations) = facts.and_then(|facts| facts.migration.as_ref())
                && !name.is_some_and(|name| migrated.contains(name))
            {
                apply(operations, &mut tables);
            }
        }
        tables
    }
}

/// 途中で終えたら `false`。
fn apply(operations: &[Operation], tables: &mut Tables) -> bool {
    for operation in operations {
        match operation {
            Operation::Create(table) => {
                tables.insert(table.clone(), Arc::default());
            }
            Operation::Drop(table) => {
                tables.remove(table);
            }
            Operation::Rename { from, to } => {
                if let Some(columns) = tables.remove(from) {
                    tables.insert(to.clone(), columns);
                }
            }
            Operation::Add {
                table,
                column,
                kind,
            } => {
                // 作った所が読めなかった表でも、足した列はある。
                let columns = Arc::make_mut(tables.entry(table.clone()).or_default());
                match columns.iter_mut().find(|(name, _)| name == column) {
                    Some((_, known)) => *known = *kind,
                    None => columns.push((column.clone(), *kind)),
                }
            }
            Operation::Remove { table, column } => {
                if let Some(columns) = tables.get_mut(table) {
                    Arc::make_mut(columns).retain(|(name, _)| name != column);
                }
            }
            Operation::RenameColumn { table, from, to } => {
                let columns = tables.get_mut(table).map(Arc::make_mut);
                let columns = columns.into_iter().flatten();
                for (name, _) in columns.filter(|(name, _)| name == from) {
                    *name = to.clone();
                }
            }
            Operation::When {
                condition,
                then,
                otherwise,
            } => {
                let branch = if holds(condition, tables) {
                    then
                } else {
                    otherwise
                };
                if !apply(branch, tables) {
                    return false;
                }
            }
            Operation::Block(operations) => {
                apply(operations, tables);
            }
            Operation::Stop => return false,
        }
    }
    true
}

fn holds(condition: &Condition, tables: &Tables) -> bool {
    match condition {
        Condition::HasTable(table) => tables.contains_key(table),
        Condition::HasColumns(table, wanted) => tables.get(table).is_some_and(|columns| {
            let has = |wanted: &Arc<str>| columns.iter().any(|(name, _)| name == wanted);
            wanted.iter().all(has)
        }),
        Condition::Not(inner) => !holds(inner, tables),
        Condition::Both(left, right) => holds(left, tables) && holds(right, tables),
        Condition::Either(left, right) => holds(left, tables) || holds(right, tables),
    }
}
