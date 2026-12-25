//! マイグレーションから分かる、データベースの表。

use std::path::Path;
use std::sync::{Arc, OnceLock};

use foldhash::HashMap;

use super::{FileSummary, Index};
use crate::framework::schema::{ColumnKind, Condition, Operation};

/// 表の列。足した順に並べる。
pub(crate) type Columns = Vec<(Arc<str>, ColumnKind)>;

type Tables = HashMap<Arc<str>, Arc<Columns>>;

/// マイグレーションのディレクトリと、その中のファイル。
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
        if migration(summary).is_some()
            && let Some(directory) = path.parent()
        {
            let schema = self.0.entry(directory.into()).or_default();
            schema.files.push(file);
            schema.tables = Arc::default();
        }
    }

    pub(super) fn forget(&mut self, file: usize, path: &Path, summary: &FileSummary) {
        if migration(summary).is_some()
            && let Some(directory) = path.parent()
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

fn migration(summary: &FileSummary) -> Option<&Vec<Operation>> {
    summary.framework.as_ref()?.migration.as_ref()
}

impl Index {
    /// `file` から使う表 `name` の列。
    ///
    /// `file` を含むアプリかパッケージの `database/migrations` を、内側から順に探す。
    pub(crate) fn columns(&self, file: &Path, name: &str) -> Option<&Arc<Columns>> {
        file.ancestors().skip(1).find_map(|root| {
            let names = ["database/migrations", "Database/Migrations"];
            let mut schemas = names
                .iter()
                .filter_map(|name| self.schemas.0.get(&*root.join(name)));
            schemas.find_map(|schema| {
                let tables = schema.tables.get_or_init(|| self.migrated(&schema.files));
                tables.get(name)
            })
        })
    }

    /// `files` を、Laravel と同じに名前の順に適用した表。
    fn migrated(&self, files: &[usize]) -> Tables {
        let files = files.iter().filter_map(|file| self.files[*file].as_ref());
        let mut files: Vec<_> = files.collect();
        files.sort_unstable_by_key(|(path, _)| path.file_name());
        let mut tables = Tables::default();
        for operations in files.iter().filter_map(|(_, summary)| migration(summary)) {
            apply(operations, &mut tables);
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
