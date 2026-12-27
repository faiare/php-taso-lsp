//! 参照を探す要求（参照の一覧・同じ記号の強調・改名）への答え。

use std::path::Path;
use std::sync::atomic::AtomicBool;

use lsp_server::{ErrorCode, ResponseError};
use lsp_types::{DocumentHighlight, PrepareRenameResponse};
use mago_syntax::cst::Program;
use serde_json::{Value, json};

use super::error;
use super::php_files;
use super::pointed::Pointed;
use super::query::{Answer, Client, Snapshot};
use super::uri;
use super::writer::Writer;
use crate::infer::Symbol;
use crate::locale::{Locale, localized};
use crate::parse::TextRange;
use crate::references::{Location, Project, References, Stopped, find, find_in_file, short};
use crate::rename::{Refusal, Rename, prepare, rename};

/// 途中でやめたら `None`。
type Outcome<T> = Option<Result<T, ResponseError>>;

/// 尋ねられた名前と、探すのに要るもの。
pub struct Search<'a> {
    pub snapshot: &'a Snapshot,
    pub client: Client,
    /// 開いていればその内容、なければディスクの内容。
    pub read: &'a (dyn Fn(&Path) -> Option<Vec<u8>> + Sync),
    pub cancelled: &'a AtomicBool,
    pub path: &'a Path,
    pub text: &'a str,
    pub program: &'a Program<'a>,
    pub offset: u32,
    pub pointed: Option<Pointed>,
}

impl Search<'_> {
    pub fn references(&self, include_declaration: bool) -> Outcome<Value> {
        let found = match self.found(find)? {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        // 一覧では区別を伝えられないので、確かなものを先に並べる。
        let mut places = Vec::new();
        if include_declaration {
            places.extend(found.declarations);
        }
        places.extend(found.references);
        places.extend(found.maybe);
        let mut writer = self.writer();
        let places: Vec<lsp_types::Location> = places
            .iter()
            .filter_map(|place| {
                Some(lsp_types::Location {
                    uri: self.snapshot.uri(&place.path)?,
                    range: writer.range(place)?,
                })
            })
            .collect();
        Some(Ok(json!(places)))
    }

    pub fn highlights(&self) -> Outcome<Value> {
        let found = match self.found(find_in_file)? {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        // 種類を書かなければ「同じ文字」で、分からないものも含められる。
        let mut places = [found.declarations, found.references, found.maybe].concat();
        places.sort_unstable();
        let highlight = |place: &Location| DocumentHighlight {
            range: self
                .client
                .encoding
                .range(self.text.as_bytes(), place.range.bytes()),
            kind: None,
        };
        let highlights: Vec<_> = places.iter().map(highlight).collect();
        Some(Ok(json!(highlights)))
    }

    pub fn prepare_rename(&self) -> Outcome<Value> {
        if self.pointed.is_none() {
            return Some(Ok(Value::Null));
        }
        let (symbol, name) = match self.renamed() {
            Ok(renamed) => renamed,
            Err(error) => return Some(Err(error)),
        };
        if let Err(refusal) = prepare(&self.project(), self.path, &symbol) {
            return refused(&refusal, self.client.locale);
        }
        Some(Ok(json!(PrepareRenameResponse::RangeWithPlaceholder {
            range: self
                .client
                .encoding
                .range(self.text.as_bytes(), name.bytes()),
            placeholder: self.written(name).to_owned(),
        })))
    }

    pub fn rename(&self, new_name: &str) -> Outcome<Answer> {
        let (symbol, _) = match self.renamed() {
            Ok(renamed) => renamed,
            Err(error) => return Some(Err(error)),
        };
        let new_name = match symbol {
            Symbol::Variable(_) | Symbol::Property { .. } => {
                new_name.strip_prefix('$').unwrap_or(new_name)
            }
            _ => new_name,
        };
        let mut result = match rename(&self.project(), self.path, &symbol, new_name) {
            Ok(result) => result,
            Err(refusal) => return refused(&refusal, self.client.locale),
        };
        // まだ保存していないファイルの名前は、変えられない。
        result.files.retain(|(from, _)| from.exists());
        let mut writer = self.writer();
        let notice = self.notice(&result, &mut writer);
        let edits = result.edits.iter().map(|place| (place, new_name));
        let Some(edit) = writer.workspace_edit(edits, &result.files) else {
            return Some(Err(failed(&unreadable(self.client.locale))));
        };
        Some(Ok(Answer {
            value: json!(edit),
            notice,
        }))
    }

    fn project(&self) -> Project<'_> {
        self.snapshot.project(self.read, self.cancelled)
    }

    fn written(&self, range: TextRange) -> &str {
        &self.text[range.start as usize..range.end as usize]
    }

    /// 尋ねられた名前の参照。指すものが分からなければ空。
    fn found(
        &self,
        find: impl Fn(&Project, &Path, &Symbol) -> Result<References, Stopped>,
    ) -> Outcome<References> {
        let symbol = self
            .pointed
            .as_ref()
            .and_then(|pointed| Some((pointed.name, pointed.searched(self.program)?)));
        let Some((name, symbol)) = symbol else {
            return Some(Ok(References::default()));
        };
        let project = self.project();
        let result = find(&project, self.path, &symbol).and_then(|mut found| {
            // コンストラクターの引数で宣言したプロパティは、変数も宣言している。
            let property = match symbol {
                Symbol::Variable(declared) if declared.end == name.end => self.promoted(declared),
                _ => None,
            };
            if let Some(property) = property {
                found.merge(find(&project, self.path, &property)?);
            }
            Ok(found)
        });
        match result {
            Ok(found) => Some(Ok(found)),
            Err(Stopped::Cancelled) => None,
            Err(stopped) => Some(Err(failed(&stopped.text(self.client.locale)))),
        }
    }

    /// `declared` の引数が宣言しているプロパティ。
    fn promoted(&self, declared: TextRange) -> Option<Symbol> {
        let classes = &self.snapshot.index.file(self.path)?.classes;
        classes.iter().find_map(|class| {
            let mut properties = class.properties.iter();
            let property = properties.find(|property| property.range.end == declared.end)?;
            Some(Symbol::Property {
                class: class.name.clone(),
                name: property.name.clone(),
            })
        })
    }

    /// 名前を変える記号と、その書かれた範囲（`$` と名前空間を除く）。
    fn renamed(&self) -> Result<(Symbol, TextRange), ResponseError> {
        let locale = self.client.locale;
        let Some(pointed) = &self.pointed else {
            return Err(failed(&localized!(
                locale,
                "There is nothing to rename here",
                "ここには、名前を変えられるものがない"
            )));
        };
        if php_files::contains(self.path) {
            return Err(failed(&localized!(
                locale,
                "Built-in PHP declarations cannot be renamed",
                "PHP の標準の宣言は変えられない"
            )));
        }
        let whole = self.written(pointed.name);
        let written = short(whole).trim_start_matches('$');
        let name = pointed.name.last(written.len());
        if whole.contains('\\') && self.offset < name.start {
            return Err(failed(&localized!(
                locale,
                "Namespaces cannot be renamed",
                "名前空間の名前は変えられない"
            )));
        }
        if self.snapshot.has_lost(whole) {
            return Err(failed(&lost(locale)));
        }
        if whole == "$this" {
            return Err(failed(&Refusal::Predefined(whole.into()).text(locale)));
        }
        let Some(symbol) = pointed.searched(self.program) else {
            return Err(failed(&localized!(
                locale,
                "{whole} cannot be renamed because it is unclear what it refers to",
                "{whole} の指すものが分からないので変えられない"
            )));
        };
        // `use T { run as go; }` の `go()` や `self` から変えると、書かれていない名前が変わる。
        let same = match &symbol {
            Symbol::Variable(_) => true,
            Symbol::Class(name) | Symbol::Function(name) | Symbol::Method { name, .. } => {
                short(name).eq_ignore_ascii_case(written)
            }
            Symbol::Property { name, .. }
            | Symbol::Constant { name, .. }
            | Symbol::GlobalConstant(name) => short(name) == written,
        };
        if same {
            Ok((symbol, name))
        } else {
            Err(failed(&localized!(
                locale,
                "{written} is another way to write {symbol}, so it cannot be renamed from here",
                "{written} は {symbol} の別の書き方なので、ここからは名前を変えられない"
            )))
        }
    }

    /// 変えなかったものがあれば、利用者に見せる文。
    fn notice(&self, result: &Rename, writer: &mut Writer) -> Option<String> {
        let locale = self.client.locale;
        let mut lines = Vec::new();
        lines.extend(writer.left(&result.maybe));
        lines.extend(writer.remaining(&result.remaining));
        if !result.unknown_ancestors.is_empty() {
            let missing = result
                .unknown_ancestors
                .join(&localized!(locale, ", ", "、"));
            lines.push(localized!(
                locale,
                "Overrides could not be checked because these were not found: {missing}",
                "{missing} が見つからないので、上書きの関係を確かめられませんでした"
            ));
        }
        if !self.client.renames_files {
            for (from, to) in &result.files {
                let to = to.file_name().unwrap_or_default().display();
                let from = writer.relative(from);
                lines.push(localized!(
                    locale,
                    "The file was not renamed: {from} → {to}",
                    "ファイルの名前は変えていません: {from} → {to}"
                ));
            }
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn writer(&self) -> Writer<'_> {
        Writer::new(self.snapshot, self.client)
    }
}

pub(super) fn failed(message: &str) -> ResponseError {
    error(ErrorCode::RequestFailed, &uri::readable(message))
}

/// 編集を作るためのファイルを読めないことを知らせる文。
pub(super) fn unreadable(locale: Locale) -> String {
    localized!(
        locale,
        "Cannot read a file to change",
        "変えるファイルを読めない"
    )
}

/// 片側だけの文字を、もとの値で書けないことを知らせる文。
pub(super) fn lost(locale: Locale) -> String {
    localized!(
        locale,
        "Cannot change this while half of an emoji remains in an open document",
        "絵文字の片側だけの文字が残っているので変えられない"
    )
}

fn refused<T>(refusal: &Refusal, locale: Locale) -> Outcome<T> {
    match refusal {
        Refusal::Stopped(Stopped::Cancelled) => None,
        refusal => Some(Err(failed(&refusal.text(locale)))),
    }
}
