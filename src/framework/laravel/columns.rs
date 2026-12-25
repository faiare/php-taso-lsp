//! モデルの表の列。

use std::sync::Arc;

use super::{Laravel, MODEL, nullable};
use crate::framework::facts::ClassFacts;
use crate::framework::naming;
use crate::framework::schema::{ColumnKind, Columns};
use crate::index::Class;
use crate::types::Type;

const PIVOT: &str = "Illuminate\\Database\\Eloquent\\Relations\\Pivot";
const SOFT_DELETES: &str = "Illuminate\\Database\\Eloquent\\SoftDeletes";

impl<'a> Laravel<'a> {
    /// モデル `class` の表の列。表が見つからなければ `None`。
    pub(super) fn columns(&self, class: &str) -> Option<Arc<Columns>> {
        if let Some(columns) = self.columns.borrow().get(class) {
            return columns.clone();
        }
        let find = || {
            let (file, declared) = self.index.classes(class).next()?;
            let (file, table) = (file?, self.table(declared)?);
            // `データベース.表` と書いてあれば、表の名前だけでも探す。
            let short = table.rsplit('.').next().unwrap_or(&table);
            let columns = self.index.columns(file, &table);
            columns.or_else(|| self.index.columns(file, short)).cloned()
        };
        let columns = find();
        self.columns
            .borrow_mut()
            .insert(class.to_owned(), columns.clone());
        columns
    }

    pub(super) fn column(&self, class: &str, name: &str) -> Option<ColumnKind> {
        let columns = self.columns(class)?;
        let (_, kind) = columns.iter().find(|(column, _)| **column == *name)?;
        Some(*kind)
    }

    /// `table` が、モデル `class` の表の名前か。
    pub(super) fn is_table_of(&self, table: &str, class: &str) -> bool {
        let class = self.index.class(class);
        class.and_then(|class| self.table(class)).as_deref() == Some(table)
    }

    fn table(&self, class: &'a Class) -> Option<Arc<str>> {
        if let Some(written) = self.written(class, |facts| facts.table.clone()) {
            return written;
        }
        let short = class.name.rsplit('\\').next().unwrap_or(&class.name);
        if self.index.is_subclass(&class.name, PIVOT) {
            return naming::pivot_table(short).map(Arc::from);
        }
        Some(naming::table(short).into())
    }

    /// Laravel そのもののクラスより手前で、最も近いクラスに書かれたこと。
    fn written<T>(
        &self,
        class: &'a Class,
        read: impl Fn(&'a ClassFacts) -> Option<T>,
    ) -> Option<T> {
        let mut lineage = self.index.lineage(class);
        lineage.find_map(|(class, _)| {
            let is_own = !class.name.starts_with(super::ELOQUENT);
            class
                .framework
                .as_deref()
                .filter(|_| is_own)
                .and_then(&read)
        })
    }

    /// 変換のない列 `name` を読んだ値の型。保存する前はどの列も null なので、いつも null を含める。
    pub(super) fn column_type(&self, class: &str, name: &str, kind: ColumnKind) -> Type {
        if self.is_date(class, name) {
            let found = self.declared(MODEL, "asDateTime");
            return found.map_or(Type::Missing, |found| nullable(found.r#type));
        }
        nullable(match kind {
            ColumnKind::Integer => Type::Int,
            ColumnKind::Float => Type::Float,
            ColumnKind::Boolean => Type::known_union([Type::Bool, Type::Int]),
            // Laravel 9 までは、`$dates` に書いた列も日時にする。
            ColumnKind::String if self.index.property(class, "dates").is_some() => {
                return Type::Missing;
            }
            ColumnKind::String => Type::String,
            ColumnKind::Unknown => return Type::Missing,
        })
    }

    /// 書かなくても日時にする列か。
    fn is_date(&self, class: &str, name: &str) -> bool {
        let named = |constant: &str, default: &str| {
            let found = self.index.constant(class, constant);
            let value = found.and_then(|found| found.member.value.as_ref());
            let Some(value) = value else {
                return name == default;
            };
            let source = value.source.trim_ascii();
            let quoted = [&b"'"[..], b"\""]
                .iter()
                .find_map(|quote| source.strip_prefix(*quote)?.strip_suffix(*quote));
            quoted == Some(name.as_bytes())
        };
        let has_timestamps = || {
            let class = self.index.class(class);
            let written = class.and_then(|class| self.written(class, |facts| facts.timestamps));
            written.unwrap_or(true)
        };
        (named("CREATED_AT", "created_at") || named("UPDATED_AT", "updated_at")) && has_timestamps()
            || named("DELETED_AT", "deleted_at") && self.index.is_subclass(class, SOFT_DELETES)
    }
}
