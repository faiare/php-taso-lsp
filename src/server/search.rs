//! 参照を探す要求（参照の一覧・同じ記号の強調・改名）への答え。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use lsp_server::{ErrorCode, ResponseError};
use lsp_types::{
    DocumentChangeOperation, DocumentChanges, DocumentHighlight, OneOf,
    OptionalVersionedTextDocumentIdentifier, PrepareRenameResponse, RenameFile, ResourceOp,
    TextDocumentEdit, TextEdit, WorkspaceEdit,
};
use mago_syntax::cst::Program;
use serde_json::{Value, json};

use super::error;
use super::php_files;
use super::pointed::Pointed;
use super::query::{Answer, Client, Snapshot};
use crate::infer::Symbol;
use crate::parse::TextRange;
use crate::references::{Location, Project, References, Stopped, find, find_in_file, short};
use crate::rename::{Refusal, Rename, prepare, rename};

/// 変えなかった参照のうち、場所まで知らせる数。
const SHOWN: usize = 5;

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
        let mut sources = Sources::new();
        let places: Vec<lsp_types::Location> = places
            .iter()
            .filter_map(|place| {
                Some(lsp_types::Location {
                    uri: self.snapshot.uri(&place.path)?,
                    range: self.range(&mut sources, place)?,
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
                .range(self.text.as_bytes(), place.range),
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
            return refused(&refusal);
        }
        Some(Ok(json!(PrepareRenameResponse::RangeWithPlaceholder {
            range: self.client.encoding.range(self.text.as_bytes(), name),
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
        let result = match rename(&self.project(), self.path, &symbol, new_name) {
            Ok(result) => result,
            Err(refusal) => return refused(&refusal),
        };
        let mut sources = HashMap::new();
        let notice = self.notice(&result, &mut sources);
        let Some(edit) = self.workspace_edit(&result, new_name, &mut sources) else {
            return Some(Err(failed("変えるファイルを読めない")));
        };
        Some(Ok(Answer {
            value: json!(edit),
            notice,
        }))
    }

    fn project(&self) -> Project<'_> {
        Project {
            index: &self.snapshot.index,
            // 作業フォルダーがなければ、索引には開いたファイルしかない。どれも変えてよい。
            root: self.snapshot.root.as_deref().unwrap_or(Path::new("/")),
            read: self.read,
            cancelled: self.cancelled,
        }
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
            Err(stopped) => Some(Err(failed(&stopped.to_string()))),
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
        let Some(pointed) = &self.pointed else {
            return Err(failed("ここには、名前を変えられるものがない"));
        };
        if php_files::contains(self.path) {
            return Err(failed("PHP の標準の宣言は変えられない"));
        }
        let whole = self.written(pointed.name);
        let written = short(whole).trim_start_matches('$');
        let name = pointed.name.last(written.len());
        if whole.contains('\\') && self.offset < name.start {
            return Err(failed("名前空間の名前は変えられない"));
        }
        if whole == "$this" {
            return Err(failed(&Refusal::Predefined(whole.into()).to_string()));
        }
        let Some(symbol) = pointed.searched(self.program) else {
            return Err(failed(&format!(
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
            Err(failed(&format!(
                "{written} は {symbol} の別の書き方なので、ここからは名前を変えられない"
            )))
        }
    }

    /// 変えなかったものがあれば、利用者に見せる文。
    fn notice(&self, result: &Rename, sources: &mut Sources) -> Option<String> {
        let mut lines = Vec::new();
        if !result.maybe.is_empty() {
            let mut places: Vec<String> = Vec::new();
            for place in &result.maybe {
                let path = self.relative(&place.path);
                places.push(match self.range(sources, place) {
                    Some(range) => format!("{path}:{}", range.start.line + 1),
                    None => path,
                });
            }
            places.dedup();
            let rest = places.len().saturating_sub(SHOWN);
            places.truncate(SHOWN);
            let mut places = places.join("、");
            if rest > 0 {
                places += &format!("、ほか {rest} 行");
            }
            lines.push(format!(
                "同じ名前で、指すものが分からない {} か所は変えていません: {places}",
                result.maybe.len()
            ));
        }
        if !result.unknown_ancestors.is_empty() {
            lines.push(format!(
                "{} が見つからないので、上書きの関係を確かめられませんでした",
                result.unknown_ancestors.join("、")
            ));
        }
        if !self.client.renames_files {
            for (from, to) in &result.files {
                let to = to.file_name().unwrap_or_default().display();
                lines.push(format!(
                    "ファイルの名前は変えていません: {} → {to}",
                    self.relative(from)
                ));
            }
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn relative(&self, path: &Path) -> String {
        let root = self.snapshot.root.as_deref();
        let inner = root.and_then(|root| path.strip_prefix(root).ok());
        inner.unwrap_or(path).display().to_string()
    }

    /// 編集。読めないファイルがあれば `None`。
    fn workspace_edit(
        &self,
        result: &Rename,
        new_name: &str,
        sources: &mut Sources,
    ) -> Option<WorkspaceEdit> {
        let mut documents: Vec<(&Path, Vec<TextEdit>)> = Vec::new();
        for place in &result.edits {
            let edit = TextEdit::new(self.range(sources, place)?, new_name.to_owned());
            match documents.last_mut() {
                Some((path, edits)) if *path == place.path => edits.push(edit),
                _ => documents.push((&place.path, vec![edit])),
            }
        }
        if !self.client.document_changes {
            let changes = documents
                .into_iter()
                .map(|(path, edits)| Some((self.snapshot.uri(path)?, edits)));
            return Some(WorkspaceEdit::new(changes.collect::<Option<_>>()?));
        }
        let mut operations = Vec::new();
        for (path, edits) in documents {
            operations.push(DocumentChangeOperation::Edit(TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier {
                    uri: self.snapshot.uri(path)?,
                    version: self.snapshot.version(path),
                },
                edits: edits.into_iter().map(OneOf::Left).collect(),
            }));
        }
        if self.client.renames_files {
            // 編集は前のパスで書いてあるので、名前の変更は最後に行う。
            for (from, to) in &result.files {
                let operation = ResourceOp::Rename(RenameFile {
                    old_uri: self.snapshot.uri(from)?,
                    new_uri: super::uri::from_path(to)?,
                    options: None,
                    annotation_id: None,
                });
                operations.push(DocumentChangeOperation::Op(operation));
            }
        }
        Some(WorkspaceEdit {
            document_changes: Some(DocumentChanges::Operations(operations)),
            ..WorkspaceEdit::default()
        })
    }

    fn range(&self, sources: &mut Sources, place: &Location) -> Option<lsp_types::Range> {
        if !sources.contains_key(&place.path) {
            let source = self.snapshot.source(&place.path)?.into_owned();
            sources.insert(place.path.clone(), source);
        }
        let source = &sources[&place.path];
        Some(self.client.encoding.range(source, place.range))
    }
}

/// 位置を数えるために読んだファイル。
type Sources = HashMap<PathBuf, Vec<u8>>;

fn failed(message: &str) -> ResponseError {
    error(ErrorCode::RequestFailed, message)
}

fn refused<T>(refusal: &Refusal) -> Outcome<T> {
    match refusal {
        Refusal::Stopped(Stopped::Cancelled) => None,
        refusal => Some(Err(failed(&refusal.to_string()))),
    }
}
