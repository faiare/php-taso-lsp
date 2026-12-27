//! コードの間に見せるものへの答え。中身は [`crate::hints`] が決める。

use lsp_types::{InlayHint, InlayHintKind};
use mago_syntax::cst::Program;
use serde_json::{Value, json};
use taso_lsp_base::position::Positions;

use super::query::Client;
use crate::hints::{HintKind, hints};
use crate::index::Index;
use crate::parse::TextRange;

pub fn answer(program: &Program, index: &Index, client: Client, range: TextRange) -> Value {
    let found = hints(program, index, range);
    let places = found.iter().map(|hint| hint.at as usize);
    let positions = Positions::new(client.encoding, program.source_text, places);
    let found = found.into_iter().map(|hint| {
        let (kind, full) = match hint.kind {
            HintKind::Parameter => (InlayHintKind::PARAMETER, None),
            HintKind::Returned { full } => (InlayHintKind::TYPE, full),
        };
        InlayHint {
            position: positions.position(hint.at as usize),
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
