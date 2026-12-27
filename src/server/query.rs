//! 位置を尋ねる要求への答え。定義とホバーはここで、参照を探すものは [`super::search`] で作る。

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lsp_server::ResponseError;
use lsp_types::{
    DiagnosticTag, FormattingOptions, Hover, HoverContents, Location, LocationLink, MarkupContent,
    MarkupKind, Position, Range, Uri,
};
use mago_allocator::LocalArena;
use serde_json::{Value, json};
use taso_lsp_base::position::Encoding;
use taso_lsp_base::text::Text;

use super::actions::{self, Asked};
use super::pointed::{Pointed, Spot, declarations, documented_members};
use super::search::Search;
use super::tokens::{self, Legend};
use super::{
    completion, diagnostics, documentation, formatting, hints, moved, php_files, symbols, uri,
};
use crate::folders::Folders;
use crate::index::{ClassKind, Found, Function, Index, summarize};
use crate::infer::Symbol;
use crate::keys::{App, Written};
use crate::locale::Locale;
use crate::parse::{Syntax, TextRange};
use crate::references::Project;
use crate::types::Type;

/// 開いているファイル。
#[derive(Clone)]
pub struct Document {
    /// 相手の書いたままの URI。
    pub uri: Uri,
    pub version: i32,
    pub text: Arc<Text>,
}

/// ある時点の状態。変わらないので、別のスレッドに渡せる。
#[derive(Clone, Default)]
pub struct Snapshot {
    pub folders: Folders,
    pub index: Arc<Index>,
    /// 名前は [`uri::opened`] で決める。
    pub documents: Arc<HashMap<PathBuf, Document>>,
}

impl Snapshot {
    /// 開いていればその内容、なければディスクの内容。
    pub fn source(&self, path: &Path) -> Option<Cow<'_, [u8]>> {
        match self.documents.get(path) {
            Some(document) => Some(Cow::Borrowed(document.text.as_str().as_bytes())),
            None => fs::read(path).ok().map(Cow::Owned),
        }
    }

    /// 開いていれば、その版。
    pub fn version(&self, path: &Path) -> Option<i32> {
        Some(self.documents.get(path)?.version)
    }

    /// 開いていて、片側だけの文字（絵文字の片側など）が残っているか。
    pub fn has_halves(&self, path: &Path) -> bool {
        let open = self.documents.get(path);
        open.is_some_and(|open| open.text.has_halves())
    }

    /// `written` に、開いている文書のどれかに残る片側だけの文字の、代わりのものがあるかもしれないか。
    ///
    /// もとの値と違うので、相手の文書に書いてはならず、同じ名前かどうかも分からない。
    pub fn has_lost(&self, written: &str) -> bool {
        is_replaced(written) && self.documents.values().any(|open| open.text.has_halves())
    }

    /// 参照を探す対象。
    pub fn project<'a>(
        &'a self,
        read: &'a (dyn Fn(&Path) -> Option<Vec<u8>> + Sync),
        cancelled: &'a AtomicBool,
    ) -> Project<'a> {
        Project {
            index: &self.index,
            // 作業フォルダーがなければ、索引には開いたファイルしかない。どれも変えてよい。
            folders: &self.folders,
            read,
            cancelled,
        }
    }

    /// `uri` の指す文書の、索引などでの名前。
    pub fn path(&self, uri: &Uri) -> Option<PathBuf> {
        uri::name(uri, |name| self.documents.contains_key(name))
    }

    pub fn uri(&self, path: &Path) -> Option<Uri> {
        match self.documents.get(path) {
            Some(document) => Some(document.uri.clone()),
            None => uri::from_path(path),
        }
    }
}

/// 片側だけの文字の代わりと同じ文字を含むか。もとからある `U+FFFD` かもしれない。
pub(super) fn is_replaced(text: &str) -> bool {
    text.contains(char::REPLACEMENT_CHARACTER)
}

/// 相手の受け取れる形。
#[derive(Clone, Copy)]
pub struct Client {
    /// 利用者に見せる文の言語。
    pub locale: Locale,
    pub encoding: Encoding,
    links: bool,
    pub implementation_links: bool,
    markdown: bool,
    /// 候補の説明を Markdown で受け取る。
    pub markdown_documentation: bool,
    /// 候補の `detail` を `completionItem/resolve` で受け取ると、はっきり宣言している。
    pub resolves_detail: bool,
    /// `completionItem/resolve` で足してよいもの。何も宣言していない相手には、どちらも足せる。
    pub accepts_late_detail: bool,
    pub accepts_late_documentation: bool,
    /// `Reference` より後に加わった候補の種類を知っている。
    pub knows_every_kind: bool,
    /// 診断の、要らないコードの印を受け取る。
    pub unnecessary_tag: bool,
    /// `prepareRename` を使う。
    pub prepares_rename: bool,
    /// `Command` でないコードアクションを受け取る。
    pub code_actions: bool,
    /// コードアクションの `isPreferred` を受け取る。
    pub prefers_actions: bool,
    /// 編集を `documentChanges` で受け取る。
    pub document_changes: bool,
    /// 編集と一緒に、ファイルの名前を変えられる。
    pub renames_files: bool,
    /// 色分けに使える種類と修飾。
    pub legend: Option<Legend>,
    /// ファイルの宣言を、入れ子で受け取る。
    pub nests_symbols: bool,
    /// ファイルの宣言と検索の答えで、`Array` より後に加わった種類を知っている。
    pub knows_enum_members: bool,
    pub finds_enum_members: bool,
}

impl Client {
    /// `params` は、`initialize` のパラメーターの、届いたままの形。
    pub fn new(params: &Value) -> Self {
        let capabilities = &params["capabilities"];
        let document = &capabilities["textDocument"];
        let completion = &document["completion"];
        let item = &completion["completionItem"];
        let resolved = item["resolveSupport"]["properties"].as_array();
        let resolves = |name| resolved.map(|names| names.contains(&json!(name)));
        // 3.18 は `diagnostic` の下にも書く。3.17 は `publishDiagnostics` の下だけ。
        let unnecessary_tag = ["diagnostic", "publishDiagnostics"].iter().any(|feature| {
            let tags = &document[feature]["tagSupport"]["valueSet"];
            includes(tags, &json!(DiagnosticTag::UNNECESSARY))
        });
        let edit = &capabilities["workspace"]["workspaceEdit"];
        let document_changes = edit["documentChanges"] == true;
        let symbols = &document["documentSymbol"];
        Self {
            locale: locale(params),
            encoding: Encoding::choose(&capabilities["general"]["positionEncodings"]),
            links: document["definition"]["linkSupport"] == true,
            implementation_links: document["implementation"]["linkSupport"] == true,
            markdown: prefers_markdown(&document["hover"]["contentFormat"]),
            markdown_documentation: prefers_markdown(&item["documentationFormat"]),
            resolves_detail: resolves("detail") == Some(true),
            accepts_late_detail: resolves("detail") != Some(false),
            accepts_late_documentation: resolves("documentation") != Some(false),
            knows_every_kind: completion["completionItemKind"]["valueSet"].is_array(),
            unnecessary_tag,
            prepares_rename: document["rename"]["prepareSupport"] == true,
            code_actions: document["codeAction"]["codeActionLiteralSupport"].is_object(),
            prefers_actions: document["codeAction"]["isPreferredSupport"] == true,
            document_changes,
            // 名前の変更は `documentChanges` にしか書けない。
            renames_files: document_changes
                && includes(&edit["resourceOperations"], &json!("rename")),
            legend: Legend::new(&document["semanticTokens"]),
            nests_symbols: symbols["hierarchicalDocumentSymbolSupport"] == true,
            knows_enum_members: symbols["symbolKind"]["valueSet"].is_array(),
            finds_enum_members: capabilities["workspace"]["symbol"]["symbolKind"]["valueSet"]
                .is_array(),
        }
    }
}

/// `initialize` のパラメーターの `locale`。なければ英語。
pub fn locale(params: &Value) -> Locale {
    params["locale"]
        .as_str()
        .map(Locale::of)
        .unwrap_or_default()
}

/// 配列 `list` に `value` があるか。
pub fn includes(list: &Value, value: &Value) -> bool {
    list.as_array().is_some_and(|list| list.contains(value))
}

/// 形式は、相手の望む順に並んでいる。
fn prefers_markdown(formats: &Value) -> bool {
    formats[0] == "markdown"
}

#[derive(Clone)]
pub enum Kind {
    Definition,
    Implementation,
    Hover,
    Highlight,
    References {
        include_declaration: bool,
    },
    PrepareRename,
    /// 新しい名前。
    Rename(String),
    /// `typed` は、打って補完を始めた文字。
    Completion {
        typed: Option<char>,
    },
    Signature,
    /// ファイル全体の誤り。位置は使わない。
    Diagnostics,
    /// 範囲（`None` なら全体）の色分け。位置は使わない。
    Tokens(Option<Range>),
    /// 範囲の、コードの間に見せるもの。位置は使わない。
    Hints(Range),
    /// 候補に説明を足す。位置は使わない。
    Resolve(Value),
    /// 移すファイルの、前と後のパス。位置は使わない。
    WillRename(Vec<(PathBuf, PathBuf)>),
    /// 範囲への直し方の提案。
    Actions(Asked),
    /// ファイルの宣言。位置は使わない。
    Outline,
    /// 名前に合う、プロジェクト全体の宣言。ファイルと位置は使わない。
    Symbols(String),
    /// 整形する範囲（なければ全体）と、書き方。位置は使わない。
    Format(Option<Range>, FormattingOptions),
}

impl Kind {
    /// ほかのファイルも調べるので、時間がかかることがあるか。
    pub fn is_slow(&self) -> bool {
        matches!(
            self,
            Self::Implementation
                | Self::References { .. }
                | Self::Rename(_)
                | Self::WillRename(_)
                | Self::Symbols(_)
        )
    }
}

/// 要求への答え。
pub struct Answer {
    pub value: Value,
    /// 答えと一緒に、利用者に見せる文。
    pub notice: Option<String>,
}

impl From<Value> for Answer {
    fn from(value: Value) -> Self {
        Self {
            value,
            notice: None,
        }
    }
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
    ) -> Option<Result<Answer, ResponseError>> {
        let proceed = || (!cancelled.load(Ordering::Relaxed)).then_some(());
        proceed()?;
        if let Kind::Resolve(item) = &self.kind {
            let item = item.clone();
            let value = completion::resolve(snapshot, item, client);
            return Some(Ok(value.into()));
        }
        if matches!(self.kind, Kind::Diagnostics) {
            let report = diagnostics::report(snapshot, &self.path, client);
            return Some(Ok(report.into()));
        }
        let read = |path: &Path| snapshot.source(path).map(Cow::into_owned);
        if let Kind::WillRename(moves) = &self.kind {
            return moved::will_rename(snapshot, client, &read, cancelled, moves);
        }
        if matches!(self.kind, Kind::Outline) {
            return Some(Ok(symbols::document(snapshot, &self.path, client).into()));
        }
        if let Kind::Format(range, options) = &self.kind {
            let edits = formatting::edits(snapshot, &self.path, *range, options, client);
            return Some(Ok(edits.into()));
        }
        if let Kind::Symbols(query) = &self.kind {
            let found = symbols::search(snapshot, client, &read, cancelled, query)?;
            return Some(Ok(found.into()));
        }
        let source = snapshot.source(&self.path);
        let text = source
            .as_deref()
            .and_then(|source| str::from_utf8(source).ok())
            .unwrap_or_default();
        let offset = client.encoding.offset(text, self.position);
        // 書きかけの位置は、名前を指さない。
        let index = &snapshot.index;
        let syntax = Syntax::of(&self.path);
        if let Kind::Completion { typed } = self.kind {
            let items = completion::items(snapshot, &self.path, text, offset, typed, client);
            return Some(Ok(items.into()));
        }
        if let Kind::Actions(asked) = &self.kind {
            let actions = actions::answer(snapshot, &self.path, text, client, asked);
            return Some(Ok(actions.into()));
        }
        if matches!(self.kind, Kind::Signature) {
            let help = completion::signature_help(index, syntax, text, offset);
            return Some(Ok(help.unwrap_or_default().into()));
        }
        let arena = LocalArena::new();
        let program = syntax.parse(&arena, text.as_bytes());
        let within = |range: &Range| {
            let start = client.encoding.offset(text, range.start);
            let end = client.encoding.offset(text, range.end);
            TextRange::at(start, end.saturating_sub(start))
        };
        let whole = match &self.kind {
            Kind::Tokens(range) => {
                proceed()?;
                let range = range.as_ref().map(within);
                Some(tokens::answer(program, index, client, range))
            }
            Kind::Hints(range) => {
                proceed()?;
                Some(hints::answer(program, index, client, within(range)))
            }
            _ => None,
        };
        if let Some(answer) = whole {
            return Some(Ok(answer.into()));
        }
        let offset = u32::try_from(offset).unwrap_or(u32::MAX);
        let Spot { pointed, key } = Spot::at(program, index, offset);
        proceed()?;
        let search = |pointed| Search {
            snapshot,
            client,
            read: &read,
            cancelled,
            path: &self.path,
            text,
            program,
            offset,
            pointed,
        };
        let value = match &self.kind {
            Kind::Definition => {
                self.definition(snapshot, client, text, Spot { pointed, key }, &proceed)?
            }
            Kind::Implementation => search(pointed).implementations()?,
            Kind::Hover => hover(snapshot, client, text, pointed),
            Kind::Highlight => return into_answer(search(pointed).highlights()),
            Kind::References {
                include_declaration,
            } => return into_answer(search(pointed).references(*include_declaration)),
            Kind::PrepareRename => return into_answer(search(pointed).prepare_rename()),
            Kind::Rename(new_name) => return search(pointed).rename(new_name),
            Kind::Completion { .. }
            | Kind::Signature
            | Kind::Diagnostics
            | Kind::Tokens(_)
            | Kind::Hints(_)
            | Kind::Resolve(_)
            | Kind::WillRename(_)
            | Kind::Actions(_)
            | Kind::Outline
            | Kind::Symbols(_)
            | Kind::Format(..) => Value::Null,
        };
        Some(Ok(value.into()))
    }

    fn definition(
        &self,
        snapshot: &Snapshot,
        client: Client,
        text: &str,
        Spot { pointed, key }: Spot,
        proceed: &dyn Fn() -> Option<()>,
    ) -> Option<Value> {
        let is_unknown = |pointed: &Pointed| {
            pointed.symbol.is_none()
                && pointed.documented.is_none()
                && pointed.r#type == Type::Missing
        };
        if pointed.as_ref().is_none_or(is_unknown)
            && let Some(answer) =
                key.and_then(|key| self.key_definition(snapshot, client, text, &key))
        {
            return Some(answer);
        }
        let Some(pointed) = pointed else {
            return Some(json!([]));
        };
        let written = &text[pointed.name.start as usize..pointed.name.end as usize];
        let symbol = if written == "$this" {
            pointed.r#type.class_name().cloned().map(Symbol::Class)
        } else {
            // 列には宣言がないので、アクセサーも `@property` もなければ、モデルを答える。
            let model = pointed.column.map(|(model, _)| Symbol::Class(model));
            pointed.symbol.or(pointed.documented).or(model)
        };
        let mut found: Vec<Location> = Vec::new();
        if let Some(Symbol::Variable(range)) = symbol {
            found.extend(snapshot.uri(&self.path).map(|uri| Location {
                uri,
                range: client.encoding.range(text.as_bytes(), range.bytes()),
            }));
        } else if let Some(symbol) = &symbol {
            let files = declaring_files(&snapshot.index, symbol);
            for path in &files {
                proceed()?;
                found.extend(declared_in(snapshot, path, symbol, client.encoding));
            }
            // プロジェクトにも宣言（polyfill など）があれば、そちらだけを答える。
            if files.is_empty()
                && let Some(path) = php_files::declaring(symbol)
            {
                found.extend(declared_in(snapshot, &path, symbol, client.encoding));
            }
        }
        Some(linked(client, client.links, text, pointed.name, found))
    }

    /// 文字列に書かれた、設定やビューの名前の定義。
    fn key_definition(
        &self,
        snapshot: &Snapshot,
        client: Client,
        text: &str,
        written: &Written,
    ) -> Option<Value> {
        let read = |path: &Path| snapshot.source(path).map(Cow::into_owned);
        let app = App::of(&self.path, &snapshot.index, &read)?;
        let found = app.find(written.kind, &written.name).into_iter();
        let found = found.filter_map(|key| {
            Some(Location {
                uri: snapshot.uri(&key.path)?,
                range: client
                    .encoding
                    .range(&snapshot.source(&key.path)?, key.range.bytes()),
            })
        });
        let found = found.collect();
        Some(linked(client, client.links, text, written.range, found))
    }
}

/// 名前 `name` の行き先 `found`。`links` は、相手がその要求で `LocationLink` を受け取るか。
pub(super) fn linked(
    client: Client,
    links: bool,
    text: &str,
    name: TextRange,
    found: Vec<Location>,
) -> Value {
    if !links {
        return json!(found);
    }
    let origin = client.encoding.range(text.as_bytes(), name.bytes());
    let links = found.into_iter().map(|location| LocationLink {
        origin_selection_range: Some(origin),
        target_uri: location.uri,
        target_range: location.range,
        target_selection_range: location.range,
    });
    json!(links.collect::<Vec<_>>())
}

fn into_answer(
    value: Option<Result<Value, ResponseError>>,
) -> Option<Result<Answer, ResponseError>> {
    Some(value?.map(Answer::from))
}

/// ホバーの内容。伝えることがなければ `null`。
fn hover(snapshot: &Snapshot, client: Client, text: &str, pointed: Option<Pointed>) -> Value {
    let Some(pointed) = pointed else {
        return Value::Null;
    };
    let name = pointed.name;
    let written = &text[name.start as usize..name.end as usize];
    let symbol = pointed.symbol.as_ref().or(pointed.documented.as_ref());
    let is_member = matches!(symbol, Some(Symbol::Constant { .. }));
    // `-$a` のような、名前より長い式の型は、名前の型ではない。
    let evaluated = if is_member || pointed.expression == Some(name) {
        pointed.r#type.generalize()
    } else {
        Type::Missing
    };
    let described = match (symbol, &pointed.column) {
        // 列には宣言がない。同じ名前の見えないプロパティを、索引から見つけてはいけない。
        (None, Some((model, r#type))) => {
            let (class, name) = (model.clone(), written.into());
            let column = Symbol::Property { class, name };
            Some(typed(column.to_string(), &r#type.generalize()))
        }
        _ => describe(&snapshot.index, written, symbol, &evaluated),
    };
    let Some(mut line) = described else {
        return Value::Null;
    };
    let description = if pointed.symbol.is_some() {
        symbol.and_then(|symbol| documentation::description(snapshot, symbol))
    } else {
        let tag = symbol.and_then(|symbol| documentation::tag(snapshot, symbol));
        tag.and_then(|tag| {
            if let Some(parameters) = tag.parameters {
                line = line.replacen("()", &parameters, 1);
            }
            tag.description
        })
    };
    let (kind, mut value) = if client.markdown {
        (MarkupKind::Markdown, format!("```php\n{line}\n```"))
    } else {
        (MarkupKind::PlainText, line)
    };
    if let Some(description) = description {
        value.push_str("\n\n");
        value.push_str(&description);
    }
    json!(Hover {
        contents: HoverContents::Markup(MarkupContent { kind, value }),
        range: Some(client.encoding.range(text.as_bytes(), name.bytes())),
    })
}

/// 同じものを指すか。PHP は、クラスと関数とメソッドと名前空間の大文字と小文字を区別しない。
pub fn same(left: &Symbol, right: &Symbol) -> bool {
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

/// `symbol` を宣言しているかもしれないファイル。PHP の標準の宣言は含まない（[`php_files`]）。
pub fn declaring_files<'a>(index: &'a Index, symbol: &Symbol) -> Vec<&'a Path> {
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

/// `path` の中の `symbol` の宣言。実際の宣言のないものは、`@method` か `@property` で書いた所。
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
    let ranges = declared_ranges(&source, Syntax::of(path), symbol).into_iter();
    let locations = ranges.map(|range| Location {
        uri: uri.clone(),
        range: encoding.range(&source, range.bytes()),
    });
    locations.collect()
}

pub(super) fn declared_ranges(source: &[u8], syntax: Syntax, symbol: &Symbol) -> Vec<TextRange> {
    let arena = LocalArena::new();
    let summary = summarize(syntax.parse(&arena, source));
    let declared = declarations(&summary).into_iter();
    declared
        .chain(documented_members(&summary))
        .filter(|(_, declared)| same(declared, symbol))
        .map(|(range, _)| range)
        .collect()
}

/// ホバーに出す 1 行。伝えることがなければ `None`。
///
/// `evaluated` は、その名前を式として評価した型。
pub fn describe(
    index: &Index,
    written: &str,
    symbol: Option<&Symbol>,
    evaluated: &Type,
) -> Option<String> {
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
            let types = index.accepted(None, function).into_iter();
            let parameters = parameters(function, types.map(|t| t.r#type)).join(", ");
            typed(
                format!("function {name}({parameters})"),
                &index.returned(function),
            )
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

/// 名前と、分かればその型。
fn typed(name: String, r#type: &Type) -> String {
    if r#type.is_defined() {
        format!("{name}: {type}")
    } else {
        name
    }
}

/// メソッドの引数。
pub fn method_parameters(index: &Index, found: &Found<Function>) -> Vec<String> {
    let types = if found.owner.kind == ClassKind::Trait {
        let parameters = found.member.parameters.iter();
        parameters.map(|p| p.r#type.clone()).collect()
    } else {
        index.parameter_types(found.owner, found.member)
    };
    parameters(found.member, types)
}

/// 引数それぞれの、宣言の形。既定値は書かない。
pub fn parameters(function: &Function, types: impl IntoIterator<Item = Type>) -> Vec<String> {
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

    #[test]
    fn a_cancelled_query_is_not_answered() {
        let query = Query {
            kind: Kind::Hover,
            path: "/none.php".into(),
            position: Position::default(),
        };
        let client = Client::new(&Value::Null);
        let answer =
            |cancelled| query.answer(&Snapshot::default(), client, &AtomicBool::new(cancelled));
        assert!(answer(true).is_none());
        let answered = answer(false).unwrap().unwrap();
        assert_eq!(answered.value, Value::Null);
    }
}
