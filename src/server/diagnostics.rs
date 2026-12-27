//! 診断への答え。誤りは [`crate::diagnostics`] が見つける。

use std::borrow::Cow;
use std::path::Path;

use lsp_types::{Diagnostic, DiagnosticSeverity, DiagnosticTag, NumberOrString};
use mago_allocator::LocalArena;
use serde_json::{Value, json};

use super::php_files;
use super::query::{Client, Snapshot};
use crate::diagnostics::{Kind, diagnose, is_checked, is_complete};
use crate::parse::parse;

/// ファイル `path` の誤りすべて。調べないファイルでは空。
pub fn report(snapshot: &Snapshot, path: &Path, client: Client) -> Value {
    let folder = snapshot.folders.split(path).map(|(folder, _)| folder);
    if !is_checked(folder, path) || php_files::contains(path) {
        return full(&[]);
    }
    let Some(source) = snapshot.source(path) else {
        return full(&[]);
    };
    let arena = LocalArena::new();
    let program = parse(&arena, &source);
    let read = |path: &Path| snapshot.source(path).map(Cow::into_owned);
    let knows_every_name = || {
        let mut folders = snapshot.folders.iter();
        folders.any(|folder| is_complete(folder, path))
    };
    let found = diagnose(program, path, &snapshot.index, &read, &knows_every_name);
    let found = found.into_iter().map(|diagnostic| {
        let kind = diagnostic.message.kind();
        let (severity, code) = described(kind);
        Diagnostic {
            range: client.encoding.range(&source, diagnostic.range.bytes()),
            severity: Some(severity),
            code: Some(NumberOrString::String(code.into())),
            source: Some(env!("CARGO_PKG_NAME").into()),
            message: diagnostic.message.text(client.locale),
            tags: (client.unnecessary_tag && kind == Kind::UnusedImport)
                .then(|| vec![DiagnosticTag::UNNECESSARY]),
            ..Diagnostic::default()
        }
    });
    full(&found.collect::<Vec<_>>())
}

/// 誤りの一覧の全体を渡す答え。
pub fn full(items: &[Diagnostic]) -> Value {
    json!({ "kind": "full", "items": items })
}

fn described(kind: Kind) -> (DiagnosticSeverity, &'static str) {
    match kind {
        Kind::Syntax => (DiagnosticSeverity::ERROR, "syntax"),
        Kind::UndefinedClass => (DiagnosticSeverity::ERROR, "undefined-class"),
        Kind::UndefinedFunction => (DiagnosticSeverity::ERROR, "undefined-function"),
        Kind::UndefinedConstant => (DiagnosticSeverity::ERROR, "undefined-constant"),
        Kind::UndefinedMethod => (DiagnosticSeverity::ERROR, "undefined-method"),
        // PHP は警告だけを出して、`null` として動き続ける。
        Kind::UndefinedProperty => (DiagnosticSeverity::WARNING, "undefined-property"),
        Kind::UndefinedClassConstant => (DiagnosticSeverity::ERROR, "undefined-class-constant"),
        // PHP は警告だけを出して、`null` として動き続ける。
        Kind::UndefinedVariable => (DiagnosticSeverity::WARNING, "undefined-variable"),
        Kind::MissingArgument => (DiagnosticSeverity::ERROR, "missing-argument"),
        Kind::UnknownArgument => (DiagnosticSeverity::ERROR, "unknown-argument"),
        Kind::ReturnType => (DiagnosticSeverity::ERROR, "return-type"),
        Kind::ArgumentType => (DiagnosticSeverity::ERROR, "argument-type"),
        Kind::UndefinedView => (DiagnosticSeverity::ERROR, "undefined-view"),
        Kind::UnusedImport => (DiagnosticSeverity::HINT, "unused-import"),
    }
}
