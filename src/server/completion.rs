//! 補完と引数の案内を、LSP の形にする。

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionList, CompletionTextEdit, Documentation,
    MarkupContent, MarkupKind, ParameterInformation, ParameterLabel, SignatureHelp,
    SignatureInformation, TextEdit,
};
use mago_allocator::LocalArena;
use mago_syntax::comments::docblock::get_docblock_before_position;
use mago_syntax::cst::{Node, Program};
use serde_json::{Value, json};

use super::pointed::declarations;
use super::query::{
    Client, Snapshot, declaring_files, describe, method_parameters, parameters, same,
};
use crate::completion::{Edit, Item, ItemKind, complete, signature};
use crate::index::{Index, summarize};
use crate::infer::Symbol;
use crate::parse::{TextRange, parse};
use crate::types::Type;

/// `text` の `offset` の候補。説明は、選ばれたものだけを [`resolve`] で足す。
///
/// メソッドと関数の署名は、`detail` を後から受け取れない相手には、最初から付ける。
///
/// `typed` は、打って補完を始めた文字。
pub fn items(
    index: &Index,
    text: &str,
    offset: usize,
    typed: Option<char>,
    client: Client,
) -> Value {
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
    let found = complete(index, text, offset);
    let range = |range| client.encoding.range(text.as_bytes(), range);
    // 行と列は先頭から数えるので、候補ごとに求めない。
    let replaced = range(found.range);
    let import = |edit: Edit| TextEdit {
        range: range(edit.range),
        new_text: edit.text,
    };
    let detail = |item: &mut Item| {
        let is_called = matches!(item.kind, ItemKind::Method | ItemKind::Function);
        let symbol = item.symbol.as_ref();
        let symbol = symbol.filter(|_| is_called && !client.resolves_detail);
        let written = symbol.and_then(|symbol| {
            let (line, _) = call(index, &declared(index, symbol)?, item.supplied)?;
            Some(line)
        });
        written.or(item.detail.take())
    };
    let items = found.items.into_iter().enumerate();
    let items = items.map(|(order, mut item)| CompletionItem {
        kind: Some(kind(item.kind)),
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

fn kind(kind: ItemKind) -> CompletionItemKind {
    match kind {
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
pub fn resolve(snapshot: &Snapshot, mut item: CompletionItem, markdown: bool) -> Value {
    let data = item.data.as_ref();
    let symbol = data.and_then(from_data);
    let symbol = symbol.and_then(|symbol| declared(&snapshot.index, &symbol));
    if let Some(symbol) = symbol {
        let index = &snapshot.index;
        let line = match symbol {
            Symbol::Method { .. } => {
                let supplied = data.and_then(|data| data.get(3)?.as_u64()).unwrap_or(0);
                let call = call(index, &symbol, usize::try_from(supplied).unwrap_or(0));
                call.map(|(line, _)| line)
            }
            _ => declaration(index, &symbol),
        };
        // クラスの名前は、もう書いてある。
        if item.detail.is_none() || !matches!(symbol, Symbol::Class(_)) {
            item.detail = line.or(item.detail);
        }
        item.documentation = description(snapshot, &symbol).map(|value| {
            let kind = if markdown {
                MarkupKind::Markdown
            } else {
                MarkupKind::PlainText
            };
            Documentation::MarkupContent(MarkupContent { kind, value })
        });
    }
    json!(item)
}

/// 宣言の docblock の、最初のタグより前の文章。
fn description(snapshot: &Snapshot, symbol: &Symbol) -> Option<String> {
    let mut files = declaring_files(&snapshot.index, symbol).into_iter();
    files.find_map(|path| {
        let source = snapshot.source(path)?;
        let arena = LocalArena::new();
        let program = parse(&arena, &source);
        let declared = declarations(&summarize(program));
        let (name, _) = declared
            .into_iter()
            .find(|(_, other)| same(other, symbol))?;
        let docblock = docblock(program, Node::Program(program), name)?;
        Some(prose(&String::from_utf8_lossy(docblock))).filter(|text| !text.is_empty())
    })
}

/// `name` を宣言する節の、すぐ前の docblock。
fn docblock<'a>(program: &'a Program<'a>, node: Node<'a, 'a>, name: TextRange) -> Option<&'a [u8]> {
    let mut found = None;
    let declares = matches!(
        node,
        Node::Class(_)
            | Node::Interface(_)
            | Node::Trait(_)
            | Node::Enum(_)
            | Node::Function(_)
            | Node::Method(_)
            | Node::Property(_)
            | Node::ClassLikeConstant(_)
            | Node::EnumCase(_)
            | Node::Constant(_)
            | Node::FunctionLikeParameter(_)
    );
    if declares {
        let start = TextRange::of(&node).start;
        let docblock = get_docblock_before_position(program.trivia.as_slice(), start);
        found = docblock.map(|trivia| trivia.value);
    }
    node.visit_children(|child| {
        let range = TextRange::of(&child);
        if range.start <= name.start && name.end <= range.end {
            found = self::docblock(program, child, name).or(found.filter(|_| !is_member(child)));
        }
    });
    found
}

/// 外側の docblock が当てはまらない、別の宣言か。
fn is_member(node: Node) -> bool {
    matches!(
        node,
        Node::ClassLikeMember(_) | Node::FunctionLikeParameterList(_)
    )
}

fn prose(docblock: &str) -> String {
    let inner = docblock.trim_start_matches("/**").trim_end_matches("*/");
    let lines = inner.lines().map(|line| {
        let line = line.trim();
        line.strip_prefix('*').unwrap_or(line).trim()
    });
    let lines = lines.take_while(|line| !line.starts_with('@'));
    lines.collect::<Vec<_>>().join("\n").trim().to_owned()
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
pub fn signature_help(index: &Index, text: &str, offset: usize) -> Option<Value> {
    let found = signature(index, text, offset)?;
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
