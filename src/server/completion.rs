//! 補完と引数の案内を、LSP の形にする。

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionList, CompletionTextEdit, MarkupContent,
    MarkupKind, ParameterInformation, ParameterLabel, SignatureHelp, SignatureInformation,
    TextEdit,
};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;

use super::documentation;
use super::query::{Client, Snapshot, describe, method_parameters, parameters};
use crate::completion::{Edit, Item, ItemKind, complete, signature};
use crate::index::Index;
use crate::infer::{KeyKind, Symbol};
use crate::keys::App;
use crate::parse::{Syntax, TextRange};
use crate::types::Type;

/// `text` の `offset` の候補。説明は、選ばれたものだけを [`resolve`] で足す。
///
/// メソッドと関数の署名は、`detail` を後から受け取ると宣言していない相手には、最初から付ける。
/// ほかのものの `detail` も、後から受け取れない相手には、最初から付ける。
///
/// `typed` は、打って補完を始めた文字。
pub fn items(
    snapshot: &Snapshot,
    path: &Path,
    text: &str,
    offset: usize,
    typed: Option<char>,
    client: Client,
) -> Value {
    let index = &*snapshot.index;
    // `$a >` や `case 1:` を打っても、候補を開かない。
    let before = &text[..offset];
    let starts_nothing = match typed {
        Some('>') => !before.ends_with("->"),
        Some(':') => !before.ends_with("::"),
        _ => false,
    };
    if starts_nothing {
        return json!(CompletionList::default());
    }
    let mut found = complete(index, Syntax::of(path), text, offset);
    if let Some(kind) = found.key {
        let prefix = &text[found.range.start as usize..found.range.end as usize];
        found.items = keys(snapshot, path, kind, prefix);
    } else if let Some(component) = &found.attribute_of {
        let prefix = &text[found.range.start as usize..found.range.end as usize];
        found.items = attributes(snapshot, path, component, prefix);
    } else if !found.is_text && matches!(typed, Some('\'' | '"' | '.' | '-')) {
        // 文字列かタグの中でだけ、候補を開く。
        return json!(CompletionList::default());
    }
    found.items.retain(|item| {
        let import = item.import.as_ref();
        !snapshot.has_lost(&item.text) && import.is_none_or(|edit| !snapshot.has_lost(&edit.text))
    });
    let range = |range: TextRange| client.encoding.range(text.as_bytes(), range.bytes());
    // 行と列は先頭から数えるので、候補ごとに求めない。
    let replaced = range(found.range);
    let import = |edit: Edit| TextEdit {
        range: range(edit.range),
        new_text: edit.text,
    };
    let detail = |item: &mut Item| {
        let is_called = matches!(item.kind, ItemKind::Method | ItemKind::Function);
        let symbol = item.symbol.as_ref();
        let is_needed = if is_called {
            !client.resolves_detail
        } else {
            !client.accepts_late_detail
        };
        let symbol = symbol.filter(|_| is_needed);
        let symbol = symbol.and_then(|symbol| declared(index, symbol));
        let before = item.detail.take();
        match symbol {
            Some(symbol) => detailed(index, &symbol, item.supplied, before),
            None => before,
        }
    };
    let items = found.items.into_iter().enumerate();
    let items = items.map(|(order, mut item)| CompletionItem {
        kind: Some(kind(item.kind, client.knows_every_kind)),
        detail: detail(&mut item),
        sort_text: Some(format!("{order:05}")),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
            range: replaced,
            new_text: item.text,
        })),
        additional_text_edits: item.import.map(|edit| vec![import(edit)]),
        data: item
            .symbol
            .as_ref()
            .and_then(|symbol| to_data(symbol, item.supplied)),
        label: item.label,
        ..CompletionItem::default()
    });
    json!(CompletionList {
        is_incomplete: found.is_incomplete,
        items: items.collect(),
    })
}

/// 設定やビューの名前の候補。
fn keys(snapshot: &Snapshot, path: &Path, kind: KeyKind, prefix: &str) -> Vec<Item> {
    let read = |path: &Path| snapshot.source(path).map(Cow::into_owned);
    let Some(app) = App::of(path, &snapshot.index, &read) else {
        return Vec::new();
    };
    // テンプレートのタグは `x-` から書く。
    let mark = if kind == KeyKind::Component { "x-" } else { "" };
    let prefix = prefix.strip_prefix(mark).unwrap_or_default();
    let mut seen = HashSet::new();
    let found = app.starting_with(kind, prefix).into_iter();
    let mut names: Vec<String> = found.map(|key| key.name).collect();
    names.retain(|name| seen.insert(name.clone()));
    names.sort();
    let items = names
        .into_iter()
        .map(|name| Item::new(&format!("{mark}{name}"), ItemKind::Key));
    items.collect()
}

/// コンポーネントが受け取る属性の候補。
fn attributes(snapshot: &Snapshot, path: &Path, component: &str, prefix: &str) -> Vec<Item> {
    let read = |path: &Path| snapshot.source(path).map(Cow::into_owned);
    let Some(app) = App::of(path, &snapshot.index, &read) else {
        return Vec::new();
    };
    let names = app.attributes(component).into_iter();
    let names = names.filter(|name| name.starts_with(prefix));
    names
        .map(|name| Item::new(&name, ItemKind::Argument))
        .collect()
}

/// `knows_every_kind` でない相手は、`Reference` までの種類しか知らない。
fn kind(kind: ItemKind, knows_every_kind: bool) -> CompletionItemKind {
    match kind {
        ItemKind::Constant | ItemKind::EnumCase if !knows_every_kind => CompletionItemKind::VALUE,
        ItemKind::Keyword | ItemKind::Tag => CompletionItemKind::KEYWORD,
        ItemKind::Variable | ItemKind::Argument => CompletionItemKind::VARIABLE,
        ItemKind::Method => CompletionItemKind::METHOD,
        ItemKind::Property => CompletionItemKind::PROPERTY,
        ItemKind::Constant => CompletionItemKind::CONSTANT,
        ItemKind::EnumCase => CompletionItemKind::ENUM_MEMBER,
        ItemKind::Function => CompletionItemKind::FUNCTION,
        ItemKind::Class | ItemKind::Trait => CompletionItemKind::CLASS,
        ItemKind::Interface => CompletionItemKind::INTERFACE,
        ItemKind::Enum => CompletionItemKind::ENUM,
        ItemKind::Key => CompletionItemKind::VALUE,
        ItemKind::Namespace => CompletionItemKind::MODULE,
    }
}

/// 相手が [`resolve`] に送り返す印。
fn to_data(symbol: &Symbol, supplied: usize) -> Option<Value> {
    Some(match symbol {
        Symbol::Class(name) => json!(["class", name]),
        Symbol::Function(name) => json!(["function", name]),
        Symbol::GlobalConstant(name) => json!(["constant", name]),
        Symbol::Method { class, name } => json!(["method", name, class, supplied]),
        Symbol::Property { class, name } => json!(["property", name, class]),
        Symbol::Constant { class, name } => json!(["class constant", name, class]),
        Symbol::Variable(_) => return None,
    })
}

/// 印の指すもの。
fn from_data(data: &Value) -> Option<Symbol> {
    let text = |at: usize| data.get(at)?.as_str();
    let name = text(1)?.into();
    let class = || Some(text(2)?.into());
    Some(match text(0)? {
        "class" => Symbol::Class(name),
        "function" => Symbol::Function(name),
        "constant" => Symbol::GlobalConstant(name),
        "method" => Symbol::Method {
            class: class()?,
            name,
        },
        "property" => Symbol::Property {
            class: class()?,
            name,
        },
        "class constant" => Symbol::Constant {
            class: class()?,
            name,
        },
        _ => return None,
    })
}

/// メンバーを、宣言しているクラスのものにする。
fn declared(index: &Index, symbol: &Symbol) -> Option<Symbol> {
    Some(match symbol {
        Symbol::Method { class, name } => {
            let found = index.method(class, name)?;
            Symbol::Method {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            }
        }
        Symbol::Property { class, name } => {
            let found = index.property(class, name)?;
            Symbol::Property {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            }
        }
        Symbol::Constant { class, name } => {
            let found = index.constant(class, name)?;
            Symbol::Constant {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            }
        }
        other => other.clone(),
    })
}

/// 宣言の形（`App\Post::send(string $to): bool`）。
fn declaration(index: &Index, symbol: &Symbol) -> Option<String> {
    describe(index, "", Some(symbol), &Type::Missing)
}

/// 候補に、宣言の形と docblock の説明を足す。
///
/// ほかの項目は変えてはいけない。`lsp-types` の知らない項目も落とさないよう、届いたままの形で扱う。
pub fn resolve(snapshot: &Snapshot, mut item: Value, client: Client) -> Value {
    let data = &item["data"];
    let symbol = from_data(data);
    let symbol = symbol.and_then(|symbol| declared(&snapshot.index, &symbol));
    if let Some(symbol) = symbol {
        let index = &snapshot.index;
        if client.accepts_late_detail {
            let supplied = data.get(3).and_then(Value::as_u64).unwrap_or(0);
            let supplied = usize::try_from(supplied).unwrap_or(0);
            let before = item["detail"].as_str().map(str::to_owned);
            if let Some(detail) = detailed(index, &symbol, supplied, before) {
                item["detail"] = detail.into();
            }
        }
        if client.accepts_late_documentation
            && let Some(value) = documentation::description(snapshot, &symbol)
        {
            let kind = if client.markdown_documentation {
                MarkupKind::Markdown
            } else {
                MarkupKind::PlainText
            };
            item["documentation"] = json!(MarkupContent { kind, value });
        }
    }
    item
}

/// 宣言の形で詳しくした `detail`。`before` は、候補を並べたときに付けたもの。
fn detailed(
    index: &Index,
    symbol: &Symbol,
    supplied: usize,
    before: Option<String>,
) -> Option<String> {
    let line = match symbol {
        // クラスの名前は、もう書いてある。
        Symbol::Class(_) if before.is_some() => None,
        Symbol::Method { .. } => call(index, symbol, supplied).map(|(line, _)| line),
        _ => declaration(index, symbol),
    };
    line.or(before)
}

/// 関数かメソッドを呼ぶ形と、書く引数。先頭の `supplied` 個は、フレームワークが渡すので除く。
fn call(index: &Index, symbol: &Symbol, supplied: usize) -> Option<(String, Vec<String>)> {
    let mut parameters = match symbol {
        Symbol::Function(name) => {
            let function = index.function(name)?;
            let types = index.accepted(None, function).into_iter();
            parameters(function, types.map(|accepted| accepted.r#type))
        }
        Symbol::Method { class, name } => method_parameters(index, &index.method(class, name)?),
        _ => return None,
    };
    let declared = declaration(index, symbol)?;
    if supplied == 0 {
        return Some((declared, parameters));
    }
    let all = parameters.join(", ");
    parameters.drain(..supplied.min(parameters.len()));
    let line = declared.replacen(&all, &parameters.join(", "), 1);
    Some((line, parameters))
}

/// `offset` を囲む呼び出しの案内。
pub fn signature_help(index: &Index, syntax: Syntax, text: &str, offset: usize) -> Option<Value> {
    let found = signature(index, syntax, text, offset)?;
    let (label, parameters) = call(index, &found.symbol, found.supplied)?;
    let parameters = parameters.into_iter().map(|label| ParameterInformation {
        label: ParameterLabel::Simple(label),
        documentation: None,
    });
    let active = u32::try_from(found.active).ok();
    Some(json!(SignatureHelp {
        signatures: vec![SignatureInformation {
            label,
            documentation: None,
            parameters: Some(parameters.collect()),
            active_parameter: None,
        }],
        active_signature: Some(0),
        active_parameter: active,
    }))
}
