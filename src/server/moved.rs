//! ファイルを移す前に尋ねられる、参照の書き換え（`workspace/willRenameFiles`）。

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use lsp_server::ResponseError;
use lsp_types::{
    FileOperationFilter, FileOperationPattern, FileOperationPatternKind,
    FileOperationRegistrationOptions, FileRename, WorkspaceFileOperationsServerCapabilities,
};
use serde_json::json;

use super::query::{Answer, Client, Snapshot};
use super::search::{failed, lost, unreadable};
use super::uri;
use super::writer::{Writer, some};
use crate::locale::{Locale, localized};
use crate::references::Stopped;
use crate::rename::{Moved, moved};

/// 尋ねてほしいもの。PHP のファイルと、中にそれがあるかもしれないディレクトリ。
pub fn capabilities() -> WorkspaceFileOperationsServerCapabilities {
    let filter = |glob: &str, matches| FileOperationFilter {
        scheme: Some("file".into()),
        pattern: FileOperationPattern {
            glob: glob.into(),
            matches: Some(matches),
            options: None,
        },
    };
    let filters = vec![
        filter("**/*.php", FileOperationPatternKind::File),
        filter("**", FileOperationPatternKind::Folder),
    ];
    WorkspaceFileOperationsServerCapabilities {
        will_rename: Some(FileOperationRegistrationOptions { filters }),
        ..WorkspaceFileOperationsServerCapabilities::default()
    }
}

/// 前と後のパス。ファイルでない URI は除く。
pub fn paths(files: &[FileRename]) -> Vec<(PathBuf, PathBuf)> {
    let path = |uri: &str| uri::to_path(&uri.parse().ok()?);
    files
        .iter()
        .filter_map(|file| Some((path(&file.old_uri)?, path(&file.new_uri)?)))
        .collect()
}

/// `moves` を移す前に行う編集。取り消したら `None`。
pub fn will_rename(
    snapshot: &Snapshot,
    client: Client,
    read: &(dyn Fn(&Path) -> Option<Vec<u8>> + Sync),
    cancelled: &AtomicBool,
    moves: &[(PathBuf, PathBuf)],
) -> Option<Result<Answer, ResponseError>> {
    let result = match moved(&snapshot.project(read, cancelled), moves) {
        Ok(result) => result,
        Err(Stopped::Cancelled) => return None,
        Err(stopped) => return Some(Err(failed(&stopped.text(client.locale)))),
    };
    if result.edits.iter().any(|(_, text)| snapshot.has_lost(text)) {
        return Some(Err(failed(&lost(client.locale))));
    }
    let mut writer = Writer::new(snapshot, client);
    let notice = notice(&result, &mut writer, client.locale);
    let edits = result.edits.iter().map(|(place, text)| (place, &**text));
    let Some(edit) = writer.workspace_edit(edits, &[]) else {
        return Some(Err(failed(&unreadable(client.locale))));
    };
    Some(Ok(Answer {
        value: json!(edit),
        notice,
    }))
}

/// 変えなかったものがあれば、利用者に見せる文。
fn notice(result: &Moved, writer: &mut Writer, locale: Locale) -> Option<String> {
    let mut lines = Vec::new();
    if !result.kept.is_empty() {
        let kept = result.kept.iter();
        let kept = kept.map(|(path, reason)| {
            let (path, reason) = (writer.relative(path), reason.text(locale));
            localized!(locale, "{path} ({reason})", "{path}（{reason}）")
        });
        let kept = some(kept.collect(), locale);
        lines.push(localized!(
            locale,
            "Class names and references were not updated for some files: {kept}",
            "クラスの名前と参照を変えていないファイルがあります: {kept}"
        ));
    }
    lines.extend(writer.left(&result.maybe));
    lines.extend(writer.remaining(&result.remaining));
    (!lines.is_empty()).then(|| lines.join("\n"))
}
