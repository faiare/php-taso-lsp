//! 位置を尋ねる要求（定義とホバー）への答え。

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lsp_types::{
    ClientCapabilities, CompletionItem, GotoDefinitionResponse, Hover, HoverContents, Location,
    LocationLink, MarkupContent, MarkupKind, Position, Uri,
};
use mago_allocator::LocalArena;
use mago_syntax::cst::{Node, Program};
use serde_json::{Value, json};

use super::position::Encoding;
use super::{completion, uri};
use crate::index::{ClassKind, FileSummary, Found, Function, Index, summarize};
use crate::infer::{Observer, Symbol, analyze};
use crate::parse::{TextRange, parse};
use crate::types::Type;

/// 開いているファイル。
#[derive(Clone)]
pub struct Document {
    /// 相手の書いたままの URI。
    pub uri: Uri,
    pub text: Arc<str>,
}

/// ある時点の状態。変わらないので、別のスレッドに渡せる。
#[derive(Clone, Default)]
pub struct Snapshot {
    pub index: Arc<Index>,
    pub documents: Arc<HashMap<PathBuf, Document>>,
}

impl Snapshot {
    /// 開いていればその内容、なければディスクの内容。
    pub(super) fn source(&self, path: &Path) -> Option<Cow<'_, [u8]>> {
        match self.documents.get(path) {
            Some(document) => Some(Cow::Borrowed(document.text.as_bytes())),
            None => fs::read(path).ok().map(Cow::Owned),
        }
    }

    fn uri(&self, path: &Path) -> Option<Uri> {
        match self.documents.get(path) {
            Some(document) => Some(document.uri.clone()),
            None => uri::from_path(path),
        }
    }
}

/// 相手の受け取れる形。
#[derive(Clone, Copy)]
pub struct Client {
    pub encoding: Encoding,
    links: bool,
    markdown: bool,
}

impl Client {
    pub fn new(capabilities: &ClientCapabilities) -> Self {
        let accepted = capabilities
            .general
            .as_ref()
            .and_then(|general| general.position_encodings.as_deref());
        let document = capabilities.text_document.as_ref();
        let links = document
            .and_then(|document| document.definition?.link_support)
            .unwrap_or_default();
        let markdown = document
            .and_then(|document| document.hover.as_ref()?.content_format.as_ref())
            .is_some_and(|formats| formats.contains(&MarkupKind::Markdown));
        Self {
            encoding: Encoding::choose(accepted.unwrap_or_default()),
            links,
            markdown,
        }
    }
}

#[derive(Clone)]
pub enum Kind {
    Definition,
    Hover,
    /// `typed` は、打って補完を始めた文字。
    Completion {
        typed: Option<char>,
    },
    Signature,
    /// 候補に説明を足す。位置は使わない。
    Resolve(Box<CompletionItem>),
}

/// 何を、どこについて尋ねているか。
#[derive(Clone)]
pub struct Query {
    pub kind: Kind,
    pub path: PathBuf,
    pub position: Position,
}

impl Query {
    /// 答え。`cancelled` が立ったら、途中でやめて `None`。
    pub fn answer(
        &self,
        snapshot: &Snapshot,
        client: Client,
        cancelled: &AtomicBool,
    ) -> Option<Value> {
        let proceed = || (!cancelled.load(Ordering::Relaxed)).then_some(());
        proceed()?;
        let empty = match &self.kind {
            Kind::Definition => json!([]),
            Kind::Hover | Kind::Completion { .. } | Kind::Signature => Value::Null,
            Kind::Resolve(item) => {
                let item = CompletionItem::clone(item);
                return Some(completion::resolve(snapshot, item, client.markdown));
            }
        };
        let source = snapshot.source(&self.path);
        let Some(text) = source
            .as_deref()
            .and_then(|source| str::from_utf8(source).ok())
        else {
            return Some(empty);
        };
        let offset = client.encoding.offset(text, self.position);
        let index = &snapshot.index;
        match self.kind {
            Kind::Completion { typed } => {
                let items = completion::items(index, text, offset, typed, client.encoding);
                return Some(items);
            }
            Kind::Signature => {
                return Some(completion::signature_help(index, text, offset).unwrap_or(empty));
            }
            Kind::Definition | Kind::Hover | Kind::Resolve(_) => {}
        }
        let arena = LocalArena::new();
        let program = parse(&arena, text.as_bytes());
        // コメント・空白・文字列の中なら、評価せずに答える。
        let Some(name) = u32::try_from(offset)
            .ok()
            .and_then(|offset| name_at(program, offset))
        else {
            return Some(empty);
        };

        let mut at_name = AtName {
            name,
            symbol: None,
            expression: None,
            r#type: Type::Missing,
        };
        analyze(program, &snapshot.index, &mut at_name);
        proceed()?;
        let symbol = at_name.symbol.or_else(|| {
            // 宣言している名前そのもの。
            declarations(&summarize(program))
                .into_iter()
                .find_map(|(range, symbol)| (range == name).then_some(symbol))
        });

        let origin = client.encoding.range(text.as_bytes(), name);
        match self.kind {
            Kind::Definition => {
                let mut found: Vec<Location> = Vec::new();
                if let Some(Symbol::Variable(range)) = symbol {
                    found.extend(snapshot.uri(&self.path).map(|uri| Location {
                        uri,
                        range: client.encoding.range(text.as_bytes(), range),
                    }));
                } else if let Some(symbol) = &symbol {
                    for path in declaring_files(&snapshot.index, symbol) {
                        proceed()?;
                        found.extend(declared_in(snapshot, path, symbol, client.encoding));
                    }
                }
                let response = if client.links {
                    GotoDefinitionResponse::Link(
                        found
                            .into_iter()
                            .map(|location| LocationLink {
                                origin_selection_range: Some(origin),
                                target_uri: location.uri,
                                target_range: location.range,
                                target_selection_range: location.range,
                            })
                            .collect(),
                    )
                } else {
                    GotoDefinitionResponse::Array(found)
                };
                Some(json!(response))
            }
            _ => {
                let written = &text[name.start as usize..name.end as usize];
                let is_member = matches!(symbol, Some(Symbol::Constant { .. }));
                // `-$a` のような、名前より長い式の型は、名前の型ではない。
                let evaluated = if is_member || at_name.expression == Some(name) {
                    at_name.r#type.generalize()
                } else {
                    Type::Missing
                };
                let Some(line) = describe(&snapshot.index, written, symbol.as_ref(), &evaluated)
                else {
                    return Some(empty);
                };
                let (kind, value) = if client.markdown {
                    (MarkupKind::Markdown, format!("```php\n{line}\n```"))
                } else {
                    (MarkupKind::PlainText, line)
                };
                Some(json!(Hover {
                    contents: HoverContents::Markup(MarkupContent { kind, value }),
                    range: Some(origin),
                }))
            }
        }
    }
}

/// `offset` にある名前。名前の直後も含める。コメント・空白・文字列の中では `None`。
fn name_at(program: &Program, offset: u32) -> Option<TextRange> {
    let mut before = None;
    find_name(Node::Program(program), offset, &mut before).or(before)
}

/// `offset` を含む名前。すぐ前で終わる名前は `before` に入れる。
fn find_name(node: Node, offset: u32, before: &mut Option<TextRange>) -> Option<TextRange> {
    let mut found = None;
    node.visit_children(|child| {
        let range = TextRange::of(&child);
        if found.is_some() || offset < range.start || range.end < offset {
            return;
        }
        if !matches!(
            child,
            Node::Identifier(_) | Node::LocalIdentifier(_) | Node::DirectVariable(_)
        ) {
            found = find_name(child, offset, before);
        } else if offset < range.end {
            found = Some(range);
        } else if range.start < range.end {
            *before = Some(range);
        }
    });
    found
}

/// 1 つの名前について分かったこと。
struct AtName {
    name: TextRange,
    symbol: Option<Symbol>,
    /// この名前で終わる、いちばん短い式（`$a` や `A::B`）。
    expression: Option<TextRange>,
    r#type: Type,
}

impl Observer for AtName {
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        let ends_here = range.end == self.name.end && range.start <= self.name.start;
        if ends_here
            && self
                .expression
                .is_none_or(|known| range.start >= known.start)
        {
            self.expression = Some(range);
            self.r#type = r#type.clone();
        }
    }

    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        // `App\Models\Post` の指すものは、最後の `Post` の範囲で知らせてくる。
        if range.end == self.name.end && range.start >= self.name.start {
            self.symbol = symbol.cloned();
        }
    }
}

/// ファイルの宣言の、名前の範囲と記号。
pub(super) fn declarations(summary: &FileSummary) -> Vec<(TextRange, Symbol)> {
    let mut found = Vec::new();
    for function in &summary.functions {
        found.push((function.range, Symbol::Function(function.name.clone())));
    }
    for constant in &summary.constants {
        let symbol = Symbol::GlobalConstant(constant.name.clone());
        found.push((constant.range, symbol));
    }
    for class in &summary.classes {
        let owner = || class.name.clone();
        found.push((class.range, Symbol::Class(owner())));
        found.extend(class.methods.iter().map(|method| {
            let name = method.name.clone();
            let class = owner();
            (method.range, Symbol::Method { class, name })
        }));
        found.extend(class.properties.iter().map(|property| {
            let name = property.name.clone();
            let class = owner();
            (property.range, Symbol::Property { class, name })
        }));
        found.extend(class.constants.iter().map(|constant| {
            let name = constant.name.clone();
            let class = owner();
            (constant.range, Symbol::Constant { class, name })
        }));
    }
    found
}

/// 同じものを指すか。PHP は、クラスと関数とメソッドと名前空間の大文字と小文字を区別しない。
pub(super) fn same(left: &Symbol, right: &Symbol) -> bool {
    match (left, right) {
        (Symbol::Class(a), Symbol::Class(b)) | (Symbol::Function(a), Symbol::Function(b)) => {
            a.eq_ignore_ascii_case(b)
        }
        (Symbol::Method { class: a, name: m }, Symbol::Method { class: b, name: n }) => {
            a.eq_ignore_ascii_case(b) && m.eq_ignore_ascii_case(n)
        }
        (Symbol::Property { class: a, name: m }, Symbol::Property { class: b, name: n })
        | (Symbol::Constant { class: a, name: m }, Symbol::Constant { class: b, name: n }) => {
            a.eq_ignore_ascii_case(b) && m == n
        }
        (Symbol::GlobalConstant(a), Symbol::GlobalConstant(b)) => {
            let split = |name| str::rsplit_once(name, '\\').unwrap_or(("", name));
            let ((a, m), (b, n)) = (split(a), split(b));
            a.eq_ignore_ascii_case(b) && m == n
        }
        _ => false,
    }
}

/// `symbol` を宣言しているかもしれないファイル。PHP の標準の宣言には、示せる場所がない。
pub(super) fn declaring_files<'a>(index: &'a Index, symbol: &Symbol) -> Vec<&'a Path> {
    let mut files: Vec<&Path> = match symbol {
        Symbol::Function(name) => index.functions(name).filter_map(|(path, _)| path).collect(),
        Symbol::Class(class)
        | Symbol::Method { class, .. }
        | Symbol::Property { class, .. }
        | Symbol::Constant { class, .. } => {
            index.classes(class).filter_map(|(path, _)| path).collect()
        }
        Symbol::GlobalConstant(name) => {
            index.constants(name).filter_map(|(path, _)| path).collect()
        }
        Symbol::Variable(_) => Vec::new(),
    };
    // 1 つのファイルに複数あれば、続けて並んでいる。
    files.dedup();
    files
}

/// `path` の中の `symbol` の宣言。
///
/// 索引を作った後にディスクの内容が変わっていても正しい位置を答えるよう、いまの内容から探す。
fn declared_in(
    snapshot: &Snapshot,
    path: &Path,
    symbol: &Symbol,
    encoding: Encoding,
) -> Vec<Location> {
    let (Some(source), Some(uri)) = (snapshot.source(path), snapshot.uri(path)) else {
        return Vec::new();
    };
    let arena = LocalArena::new();
    declarations(&summarize(parse(&arena, &source)))
        .into_iter()
        .filter(|(_, declared)| same(declared, symbol))
        .map(|(range, _)| Location {
            uri: uri.clone(),
            range: encoding.range(&source, range),
        })
        .collect()
}

/// ホバーに出す 1 行。伝えることがなければ `None`。
///
/// `evaluated` は、その名前を式として評価した型。
pub(super) fn describe(
    index: &Index,
    written: &str,
    symbol: Option<&Symbol>,
    evaluated: &Type,
) -> Option<String> {
    let typed = |name: String, r#type: &Type| {
        if r#type.is_defined() {
            format!("{name}: {type}")
        } else {
            name
        }
    };
    Some(match symbol {
        None | Some(Symbol::Variable(_)) => {
            // 変数でないものは、記号が分からなければ答えない。
            if !written.starts_with('$') || !evaluated.is_defined() {
                return None;
            }
            typed(written.to_owned(), evaluated)
        }
        Some(Symbol::Class(name)) => {
            let kind = match index.class(name)?.kind {
                ClassKind::Class => "class",
                ClassKind::Interface => "interface",
                ClassKind::Trait => "trait",
                ClassKind::Enum => "enum",
            };
            format!("{kind} {name}")
        }
        Some(Symbol::Function(name)) => {
            let function = index.function(name)?;
            let types = function.parameters.iter().map(|p| p.r#type.clone());
            let parameters = parameters(function, types).join(", ");
            typed(format!("function {name}({parameters})"), &function.returned)
        }
        Some(Symbol::GlobalConstant(name)) => typed(name.to_string(), evaluated),
        Some(symbol @ Symbol::Method { class, name }) => {
            let found = index.method(class, name)?;
            let parameters = method_parameters(index, &found).join(", ");
            typed(
                format!("{symbol}({parameters})"),
                &member_type(&found, &found.member.returned),
            )
        }
        Some(symbol @ Symbol::Property { class, name }) => {
            let found = index.property(class, name)?;
            typed(
                symbol.to_string(),
                &member_type(&found, &found.member.r#type),
            )
        }
        Some(symbol @ Symbol::Constant { class, name }) => {
            let found = index.constant(class, name)?;
            let declared = member_type(&found, &found.member.r#type).generalize();
            let r#type = if declared.is_defined() {
                &declared
            } else {
                evaluated
            };
            typed(symbol.to_string(), r#type)
        }
    })
}

/// メソッドの引数。
pub(super) fn method_parameters(index: &Index, found: &Found<Function>) -> Vec<String> {
    let types = if found.owner.kind == ClassKind::Trait {
        let parameters = found.member.parameters.iter();
        parameters.map(|p| p.r#type.clone()).collect()
    } else {
        index.parameter_types(found.owner, found.member)
    };
    parameters(found.member, types)
}

/// 引数それぞれの、宣言の形。既定値は索引にないので書かない。
pub(super) fn parameters(
    function: &Function,
    types: impl IntoIterator<Item = Type>,
) -> Vec<String> {
    let parameters = function.parameters.iter().zip(types);
    let parameters = parameters.map(|(parameter, r#type)| {
        let mut written = String::new();
        if r#type.is_defined() {
            written = format!("{type} ");
        }
        if parameter.by_reference {
            written.push('&');
        }
        if parameter.variadic {
            written.push_str("...");
        }
        written + "$" + &parameter.name
    });
    parameters.collect()
}

/// メンバーの型。`self` は、使うクラスで変わるトレイトでは、`declared` に書かれたまま残す。
fn member_type<T>(found: &Found<T>, declared: &Type) -> Type {
    if found.owner.kind == ClassKind::Trait {
        declared.clone()
    } else {
        found.r#type.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"<?php
// $comment
# foo
/** @var Foo $doc */
$a = 'text $a' . "in $b {$c->d}";
namespace\foo(/* bar */ $e);
$f = <<<TXT
here $g doc
TXT;
?> html $h
"#;

    /// `marker` の先頭から `after` バイト後ろにある名前。
    fn name(marker: &str, after: usize) -> Option<&'static str> {
        let arena = LocalArena::new();
        let offset = SOURCE.find(marker).unwrap() + after;
        let range = name_at(
            parse(&arena, SOURCE.as_bytes()),
            u32::try_from(offset).unwrap(),
        )?;
        Some(&SOURCE[range.start as usize..range.end as usize])
    }

    #[test]
    fn names_include_their_ends() {
        assert_eq!(name("$a =", 0), Some("$a"));
        assert_eq!(name("$a =", 2), Some("$a"));
        assert_eq!(name("$a =", 3), None);
        assert_eq!(name("namespace\\foo", 11), Some("namespace\\foo"));
        // 前の名前の終わりより、後の名前の始まりを選ぶ。
        assert_eq!(name("$c->d", 4), Some("d"));
        assert_eq!(name("$c->d", 5), Some("d"));
    }

    #[test]
    fn comments_strings_and_html_have_no_names() {
        for marker in ["comment", "foo\n", "Foo", "doc */", "text", "a' .", "in $b"] {
            assert_eq!(name(marker, 1), None, "{marker}");
        }
        for marker in ["bar", "here", "html", "h\n"] {
            assert_eq!(name(marker, 0), None, "{marker}");
        }
    }

    #[test]
    fn variables_in_strings_are_names() {
        assert_eq!(name("$b {", 1), Some("$b"));
        assert_eq!(name("$c->", 0), Some("$c"));
        assert_eq!(name("$g", 0), Some("$g"));
    }

    #[test]
    fn a_cancelled_query_is_not_answered() {
        let query = Query {
            kind: Kind::Hover,
            path: "/none.php".into(),
            position: Position::default(),
        };
        let client = Client::new(&ClientCapabilities::default());
        let answer =
            |cancelled| query.answer(&Snapshot::default(), client, &AtomicBool::new(cancelled));
        assert_eq!(answer(true), None);
        assert_eq!(answer(false), Some(Value::Null));
    }
}
