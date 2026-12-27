//! 色分けへの答え。名前は [`crate::tokens`] が見つける。

use lsp_types::{
    Range, SemanticToken, SemanticTokens, SemanticTokensFullOptions, SemanticTokensLegend,
    SemanticTokensOptions, SemanticTokensServerCapabilities, WorkDoneProgressOptions,
};
use mago_syntax::cst::Program;
use serde_json::{Value, json};
use taso_lsp_base::position::Positions;

use super::query::{Client, includes};
use crate::index::Index;
use crate::parse::TextRange;
use crate::tokens::{Modifiers, TokenKind, tokens};

const KINDS: [(TokenKind, &str); 11] = [
    (TokenKind::Namespace, "namespace"),
    (TokenKind::Class, "class"),
    (TokenKind::Interface, "interface"),
    (TokenKind::Enum, "enum"),
    (TokenKind::TypeParameter, "typeParameter"),
    (TokenKind::Function, "function"),
    (TokenKind::Method, "method"),
    (TokenKind::Property, "property"),
    (TokenKind::EnumMember, "enumMember"),
    (TokenKind::Parameter, "parameter"),
    (TokenKind::Variable, "variable"),
];

const MODIFIERS: [(Modifiers, &str); 7] = [
    (Modifiers::DECLARATION, "declaration"),
    (Modifiers::READONLY, "readonly"),
    (Modifiers::STATIC, "static"),
    (Modifiers::DEPRECATED, "deprecated"),
    (Modifiers::ABSTRACT, "abstract"),
    (Modifiers::DOCUMENTATION, "documentation"),
    (Modifiers::DEFAULT_LIBRARY, "defaultLibrary"),
];

/// 相手の知っている種類と修飾。[`KINDS`] と [`MODIFIERS`] のそれぞれについて、使えるか。
#[derive(Clone, Copy)]
pub struct Legend {
    kinds: [bool; KINDS.len()],
    modifiers: [bool; MODIFIERS.len()],
    full: bool,
    range: bool,
}

impl Legend {
    /// `declared` は、相手の宣言した `textDocument.semanticTokens`。使えるものがなければ `None`。
    pub fn new(declared: &Value) -> Option<Self> {
        // `true` か、設定の書かれたもの。
        let sends = |request: &str| {
            let request = &declared["requests"][request];
            *request == true || request.is_object()
        };
        let legend = Self {
            kinds: KINDS.map(|(_, name)| includes(&declared["tokenTypes"], &json!(name))),
            modifiers: MODIFIERS
                .map(|(_, name)| includes(&declared["tokenModifiers"], &json!(name))),
            full: sends("full"),
            range: sends("range"),
        };
        let is_usable = includes(&declared["formats"], &json!("relative"))
            && legend.kinds.contains(&true)
            && (legend.full || legend.range);
        is_usable.then_some(legend)
    }

    pub fn capabilities(&self) -> SemanticTokensServerCapabilities {
        let kinds = KINDS.into_iter().zip(self.kinds);
        let modifiers = MODIFIERS.into_iter().zip(self.modifiers);
        SemanticTokensOptions {
            work_done_progress_options: WorkDoneProgressOptions::default(),
            legend: SemanticTokensLegend {
                token_types: kinds
                    .filter_map(|((_, name), known)| known.then_some(name.into()))
                    .collect(),
                token_modifiers: modifiers
                    .filter_map(|((_, name), known)| known.then_some(name.into()))
                    .collect(),
            },
            range: self.range.then_some(true),
            full: self.full.then_some(SemanticTokensFullOptions::Bool(true)),
        }
        .into()
    }

    /// 凡例の中の番号。相手が知らなければ `None`。
    fn kind(&self, kind: TokenKind) -> Option<u32> {
        let at = KINDS.iter().position(|(known, _)| *known == kind)?;
        let before = self.kinds[..at].iter().filter(|known| **known).count();
        self.kinds[at].then(|| u32::try_from(before).ok())?
    }

    fn modifiers(&self, modifiers: Modifiers) -> u32 {
        let known = MODIFIERS.iter().zip(self.modifiers);
        let known = known.filter(|(_, is_known)| *is_known).enumerate();
        known
            .filter(|(_, ((modifier, _), _))| modifiers.contains(*modifier))
            .fold(0, |bits, (at, _)| bits | 1 << at)
    }
}

/// `range` に少しでも入る名前（`None` なら、すべて）。
///
/// 名前は 1 行に収まり重ならないので、`multilineTokenSupport` と `overlappingTokenSupport` のない相手にも送れる。
pub fn answer(program: &Program, index: &Index, client: Client, range: Option<TextRange>) -> Value {
    let Some(legend) = client.legend else {
        return Value::Null;
    };
    let mut found = tokens(program, index);
    if let Some(asked) = range {
        found.retain(|token| asked.start < token.range.end && token.range.start < asked.end);
    }
    let ends = found.iter();
    let ends = ends.flat_map(|token| [token.range.start as usize, token.range.end as usize]);
    let positions = Positions::new(client.encoding, program.source_text, ends);
    let mut line = 0;
    let mut start = 0;
    let mut data = Vec::new();
    for token in found {
        let Some(kind) = legend.kind(token.kind) else {
            continue;
        };
        let Range {
            start: from,
            end: to,
        } = positions.range(token.range.bytes());
        if from.line > line {
            start = 0;
        }
        data.push(SemanticToken {
            delta_line: from.line - line,
            delta_start: from.character - start,
            length: to.character - from.character,
            token_type: kind,
            token_modifiers_bitset: legend.modifiers(token.modifiers),
        });
        (line, start) = (from.line, from.character);
    }
    json!(SemanticTokens {
        result_id: None,
        data,
    })
}
