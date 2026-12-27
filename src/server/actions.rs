//! コードアクションへの答え。直し方は [`crate::actions`] が見つける。

use std::borrow::Cow;
use std::path::Path;

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOptions, CodeActionProviderCapability, Range,
    TextDocumentIdentifier, Uri,
};
use serde_json::{Value, json};

use super::php_files;
use super::query::{Client, Snapshot};
use super::writer::Writer;
use crate::actions::{Action, Kind, find};
use crate::parse::TextRange;
use crate::references::Location;

/// 尋ねられたこと。
#[derive(Clone)]
pub struct Asked {
    pub range: Range,
    /// 望む種類。なければ、どれでもよい。
    only: Option<Vec<String>>,
    /// 相手の知っている誤り。返すときに変わらないように、届いたままの形で持つ。
    diagnostics: Vec<Value>,
}

impl Asked {
    /// `lsp-types` は 3.17 までで、3.18 の診断の値を断ることがあるので、要る項目だけを読む。
    pub fn read(params: &Value) -> serde_json::Result<(Uri, Self)> {
        let document: TextDocumentIdentifier =
            serde_json::from_value(params["textDocument"].clone())?;
        let context = &params["context"];
        let asked = Self {
            range: serde_json::from_value(params["range"].clone())?,
            only: serde_json::from_value(context["only"].clone())?,
            diagnostics: serde_json::from_value(context["diagnostics"].clone())?,
        };
        Ok((document.uri, asked))
    }

    /// `quickfix` を望めば、その下の `quickfix.…` も含む。空の種類は、すべてを含む。
    fn wants(&self, kind: Kind) -> bool {
        let kind = described(kind).0;
        let kind = kind.as_str();
        self.only.as_ref().is_none_or(|only| {
            only.iter().any(|wanted| {
                let rest = kind.strip_prefix(wanted.as_str());
                wanted.is_empty()
                    || rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            })
        })
    }
}

/// `CodeAction` を受け取れない相手には、返せるものがない。
pub fn capabilities(client: Client) -> Option<CodeActionProviderCapability> {
    client.code_actions.then(|| {
        CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![
                CodeActionKind::QUICKFIX,
                CodeActionKind::SOURCE_ORGANIZE_IMPORTS,
            ]),
            ..CodeActionOptions::default()
        })
    })
}

/// 提案の種類と、直す診断の `code`。
fn described(kind: Kind) -> (CodeActionKind, &'static [&'static str]) {
    match kind {
        Kind::Import => (
            CodeActionKind::QUICKFIX,
            &[
                "undefined-class",
                "undefined-function",
                "undefined-constant",
            ],
        ),
        Kind::RemoveImport => (CodeActionKind::QUICKFIX, &["unused-import"]),
        Kind::OrganizeImports => (CodeActionKind::SOURCE_ORGANIZE_IMPORTS, &["unused-import"]),
        Kind::Implement => (CodeActionKind::QUICKFIX, &[]),
    }
}

/// ファイル `path` への提案。
pub fn answer(
    snapshot: &Snapshot,
    path: &Path,
    text: &str,
    client: Client,
    asked: &Asked,
) -> Value {
    // 標準の宣言のファイルは、書き換えられない。
    if php_files::contains(path) {
        return json!([]);
    }
    let offset =
        |position| u32::try_from(client.encoding.offset(text, position)).unwrap_or(u32::MAX);
    let start = offset(asked.range.start);
    let range = TextRange {
        start,
        end: offset(asked.range.end).max(start),
    };
    let read = |path: &Path| snapshot.source(path).map(Cow::into_owned);
    let wants = |kind| asked.wants(kind);
    // 範囲によらない提案は、はっきり求められたときだけ。
    let everywhere = asked.only.is_some() && asked.wants(Kind::OrganizeImports);
    let found = find(
        &snapshot.index,
        path,
        text,
        range,
        &read,
        &wants,
        everywhere,
    );
    let mut writer = Writer::new(snapshot, client);
    let found = found.into_iter().filter_map(|action| {
        if action
            .edits
            .iter()
            .any(|edit| snapshot.has_lost(&edit.text))
        {
            return None;
        }
        let edits = action.edits.iter().map(|edit| {
            let place = Location {
                path: path.to_owned(),
                range: edit.range,
            };
            (place, edit.text.as_str())
        });
        let edits: Vec<(Location, &str)> = edits.collect();
        let edits = edits.iter().map(|(place, text)| (place, *text));
        let edit = writer.workspace_edit(edits, &[])?;
        let mut written = json!(CodeAction {
            title: action.title.text(client.locale),
            kind: Some(described(action.kind).0),
            edit: Some(edit),
            is_preferred: (client.prefers_actions && action.is_only).then_some(true),
            ..CodeAction::default()
        });
        let fixed = fixed(&action, text, client, asked);
        if !fixed.is_empty() {
            written["diagnostics"] = json!(fixed);
        }
        Some(written)
    });
    found.collect()
}

/// 相手の知っている誤りのうち、`action` で直るもの。
fn fixed<'a>(action: &Action, text: &str, client: Client, asked: &'a Asked) -> Vec<&'a Value> {
    if asked.diagnostics.is_empty() {
        return Vec::new();
    }
    let codes = described(action.kind).1;
    let ranges = action.fixes.iter();
    let ranges = ranges.map(|range| json!(client.encoding.range(text.as_bytes(), range.bytes())));
    let ranges: Vec<Value> = ranges.collect();
    let known = asked.diagnostics.iter().filter(|diagnostic| {
        diagnostic["source"] == env!("CARGO_PKG_NAME")
            && diagnostic["code"]
                .as_str()
                .is_some_and(|code| codes.contains(&code))
            && ranges.contains(&diagnostic["range"])
    });
    known.collect()
}
