//! コードの間に見せるものへの答え。中身は [`crate::hints`] が決める。

use lsp_types::{InlayHint, InlayHintKind};
use mago_syntax::cst::Program;
use serde_json::{Value, json};

use super::position::Cursor;
use super::query::Client;
use crate::hints::{HintKind, hints};
use crate::index::Index;
use crate::parse::TextRange;

pub fn answer(program: &Program, index: &Index, client: Client, range: TextRange) -> Value {
    let mut cursor = Cursor::new(client.encoding, program.source_text);
    let found = hints(program, index, range).into_iter();
    let found = found.map(|hint| {
        let (kind, full) = match hint.kind {
            HintKind::Parameter => (InlayHintKind::PARAMETER, None),
            HintKind::Returned { full } => (InlayHintKind::TYPE, full),
        };
        InlayHint {
            position: cursor.to(hint.at),
            label: hint.label.into(),
            kind: Some(kind),
            text_edits: None,
            tooltip: full.map(Into::into),
            padding_left: None,
            // `name: 値` の間。
            padding_right: (kind == InlayHintKind::PARAMETER).then_some(true),
            data: None,
        }
    });
    json!(found.collect::<Vec<_>>())
}
