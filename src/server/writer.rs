//! 名前を変える編集と、変えなかったものを知らせる文を、相手の受け取れる形にする。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lsp_types::{
    DocumentChangeOperation, DocumentChanges, OneOf, OptionalVersionedTextDocumentIdentifier,
    Range, RenameFile, ResourceOp, TextDocumentEdit, TextEdit, WorkspaceEdit,
};

use super::query::{Client, Snapshot};
use super::uri;
use crate::references::Location;

/// 変えなかったもののうち、場所まで知らせる数。
const SHOWN: usize = 5;

pub struct Writer<'a> {
    snapshot: &'a Snapshot,
    client: Client,
    /// 位置を数えるために読んだファイル。
    sources: HashMap<PathBuf, Vec<u8>>,
}

impl<'a> Writer<'a> {
    pub fn new(snapshot: &'a Snapshot, client: Client) -> Self {
        Self {
            snapshot,
            client,
            sources: HashMap::new(),
        }
    }

    /// 読めないファイルなら `None`。
    pub fn range(&mut self, place: &Location) -> Option<Range> {
        if !self.sources.contains_key(&place.path) {
            let source = self.snapshot.source(&place.path)?.into_owned();
            self.sources.insert(place.path.clone(), source);
        }
        let source = &self.sources[&place.path];
        Some(self.client.encoding.range(source, place.range))
    }

    /// 作業フォルダーからのパス。複数あれば、フォルダーの名前から書く。
    pub fn relative(&self, path: &Path) -> String {
        let folders = &self.snapshot.folders;
        let is_only = folders.iter().nth(1).is_none();
        let shown = folders.split(path).and_then(|(folder, inner)| {
            if is_only {
                Some(inner)
            } else {
                path.strip_prefix(folder.parent()?).ok()
            }
        });
        uri::readable(&shown.unwrap_or(path).to_string_lossy())
    }

    /// 指すものが分からないので変えなかった、`maybe` を知らせる文。
    pub fn left(&mut self, maybe: &[Location]) -> Option<String> {
        (!maybe.is_empty()).then(|| {
            format!(
                "同じ名前で、指すものが分からない {} か所は変えていません: {}",
                maybe.len(),
                self.lines(maybe)
            )
        })
    }

    /// 索引に入らないファイルとコメントに残る、前の名前を知らせる文。
    pub fn remaining(&mut self, places: &[Location]) -> Option<String> {
        (!places.is_empty()).then(|| {
            format!(
                "コメントや PHP 以外のファイルに残る前の名前 {} か所は変えていません: {}",
                places.len(),
                self.lines(places)
            )
        })
    }

    /// ファイルと行。
    fn lines(&mut self, places: &[Location]) -> String {
        let mut lines: Vec<String> = Vec::new();
        for place in places {
            let path = self.relative(&place.path);
            lines.push(match self.range(place) {
                Some(range) => format!("{path}:{}", range.start.line + 1),
                None => path,
            });
        }
        lines.dedup();
        some(lines, "行")
    }

    /// `edits` は、置き換える範囲と新しい内容で、ファイルの順。`files` は、続けて行うファイルの名前の変更。
    ///
    /// 読めないファイルがあれば `None`。
    pub fn workspace_edit<'e>(
        &mut self,
        edits: impl Iterator<Item = (&'e Location, &'e str)>,
        files: &[(PathBuf, PathBuf)],
    ) -> Option<WorkspaceEdit> {
        let mut documents: Vec<(&Path, Vec<TextEdit>)> = Vec::new();
        for (place, text) in edits {
            let edit = TextEdit::new(self.range(place)?, text.to_owned());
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
            for (from, to) in files {
                let operation = ResourceOp::Rename(RenameFile {
                    old_uri: self.snapshot.uri(from)?,
                    new_uri: uri::from_path(to)?,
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
}

/// 初めの [`SHOWN`] 個と、残りの数。
pub fn some(mut places: Vec<String>, unit: &str) -> String {
    let rest = places.len().saturating_sub(SHOWN);
    places.truncate(SHOWN);
    let mut shown = places.join("、");
    if rest > 0 {
        shown += &format!("、ほか {rest} {unit}");
    }
    shown
}
