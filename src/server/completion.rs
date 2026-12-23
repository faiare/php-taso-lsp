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
use super::position::Encoding;
use super::query::{Snapshot, declaring_files, describe, method_parameters, parameters, same};
use crate::completion::{Edit, ItemKind, complete, signature};
use crate::index::{Index, summarize};
use crate::infer::Symbol;
use crate::parse::{TextRange, parse};
use crate::types::Type;

/// `text` の `offset` の候補。説明は、選ばれたものだけを [`resolve`] で足す。
///
/// `typed` は、打って補完を始めた文字。
pub fn items(
    index: &Index,
    text: &str,
    offset: usize,
    typed: Option<char>,
    encoding: Encoding,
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
    let edit = |edit: Edit| TextEdit {
        range: encoding.range(text.as_bytes(), edit.range),
        new_text: edit.text,
    };
    let items = found.items.into_iter().enumerate();
    let items = items.map(|(order, item)| CompletionItem {
        kind: Some(kind(item.kind)),
        detail: item.detail,
        sort_text: Some(format!("{order:05}")),
        text_edit: Some(CompletionTextEdit::Edit(edit(Edit {
            range: found.range,
            text: item.text,
        }))),
        additional_text_edits: item.import.map(|import| vec![edit(import)]),
        data: item.symbol.as_ref().and_then(to_data),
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
fn to_data(symbol: &Symbol) -> Option<Value> {
    Some(match symbol {
        Symbol::Class(name) => json!(["class", name]),
        Symbol::Function(name) => json!(["function", name]),
        Symbol::GlobalConstant(name) => json!(["constant", name]),
        Symbol::Method { class, name } => json!(["method", name, class]),
        Symbol::Property { class, name } => json!(["property", name, class]),
        Symbol::Constant { class, name } => json!(["class constant", name, class]),
        Symbol::Variable(_) => return None,
    })
}

/// 印の指すもの。メンバーは、宣言しているクラスのものにする。
fn from_data(index: &Index, data: &Value) -> Option<Symbol> {
    let text = |at: usize| data.get(at)?.as_str();
    let name = text(1)?;
    Some(match text(0)? {
        "class" => Symbol::Class(name.into()),
        "function" => Symbol::Function(name.into()),
        "constant" => Symbol::GlobalConstant(name.into()),
        "method" => {
            let found = index.method(text(2)?, name)?;
            Symbol::Method {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            }
        }
        "property" => {
            let found = index.property(text(2)?, name)?;
            Symbol::Property {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            }
        }
        "class constant" => {
            let found = index.constant(text(2)?, name)?;
            Symbol::Constant {
                class: found.owner.name.clone(),
                name: found.member.name.clone(),
            }
        }
        _ => return None,
    })
}

/// 候補に、宣言の形と docblock の説明を足す。
pub fn resolve(snapshot: &Snapshot, mut item: CompletionItem, markdown: bool) -> Value {
    let data = item.data.as_ref();
    let symbol = data.and_then(|data| from_data(&snapshot.index, data));
    if let Some(symbol) = symbol {
        let line = describe(&snapshot.index, "", Some(&symbol), &Type::Missing);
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

/// `offset` を囲む呼び出しの案内。
pub fn signature_help(index: &Index, text: &str, offset: usize) -> Option<Value> {
    let found = signature(index, text, offset)?;
    let parameters = match &found.symbol {
        Symbol::Function(name) => {
            let function = index.function(name)?;
            let types = function.parameters.iter().map(|p| p.r#type.clone());
            parameters(function, types)
        }
        Symbol::Method { class, name } => method_parameters(index, &index.method(class, name)?),
        _ => return None,
    };
    let declared = describe(index, "", Some(&found.symbol), &Type::Missing)?;
    let written = parameters.get(found.supplied..)?;
    let label = declared.replacen(&parameters.join(", "), &written.join(", "), 1);
    let parameters = written.iter().cloned().map(|label| ParameterInformation {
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
