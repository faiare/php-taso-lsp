//! `jetbrains/phpstorm-stubs` を、最新の PHP の宣言の要約に変換する。
//!
//! 版による違いをソースの上で解いてから、プロジェクトのファイルと同じ `summarize` に渡す。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::Path;

use mago_allocator::LocalArena;
use mago_span::HasSpan;
use mago_syntax::cst::{
    ArrayElement, Attribute, AttributeList, ClassLikeMember, Expression, FunctionLikeParameter,
    FunctionLikeParameterList, FunctionLikeReturnTypeHint, Literal, NamespaceBody, PartialArgument,
    Program, Property, Statement, TriviaKind,
};
use miniz_oxide::deflate::compress_to_vec;
use php_taso_lsp::index::{Constant, FileSummary, Function, Index, summarize};
use php_taso_lsp::infer::{Observer, analyze};
use php_taso_lsp::names::NameScope;
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::php_files;
use php_taso_lsp::stubs::name_hash;
use php_taso_lsp::types::Type;

/// 圧縮の段階。最も小さくなるもの。
const BEST: u8 = 10;

/// 最新の PHP の版。
const LATEST: Version = (8, 6);

/// PHP 本体のソースに入っている拡張。元のデータのディレクトリの名前。
///
/// PECL の拡張は入れない。大域のクラス（`Event` など）が、Laravel の別名と衝突する。
const EXTENSIONS: [&str; 67] = [
    "Core",
    "FFI",
    "PDO",
    "Phar",
    "Reflection",
    "SPL",
    "SimpleXML",
    "Zend OPcache",
    "apache",
    "bcmath",
    "bz2",
    "calendar",
    "com_dotnet",
    "ctype",
    "curl",
    "date",
    "dba",
    "dom",
    "enchant",
    "exif",
    "fileinfo",
    "filter",
    "fpm",
    "ftp",
    "gd",
    "gettext",
    "gmp",
    "hash",
    "iconv",
    "intl",
    "io",
    "json",
    "ldap",
    "libsodium",
    "libxml",
    "litespeed",
    "mbstring",
    "mysqli",
    "odbc",
    "openssl",
    "pcntl",
    "pcre",
    "pgsql",
    "phpdbg",
    "posix",
    "random",
    "readline",
    "session",
    "shmop",
    "snmp",
    "soap",
    "sockets",
    "sodium",
    "sqlite3",
    "standard",
    "sysvmsg",
    "sysvsem",
    "sysvshm",
    "tidy",
    "tokenizer",
    "uri",
    "xml",
    "xmlreader",
    "xmlwriter",
    "xsl",
    "zip",
    "zlib",
];

/// PHP の予約語と同じ名前に、元のデータが付けている印。
const RESERVED: &[u8] = b"PS_UNRESERVE_PREFIX_";

/// 書き換えに使い終えると、読む人には要らない属性の名前空間。
const INTERNAL: &str = "JetBrains\\PhpStorm\\Internal\\";

/// PHP にはない、元のデータの説明用のクラスの名前空間。
const HELPERS: &str = "___PHPSTORM_HELPERS\\";

type Version = (u32, u32);

/// 保存する形にしたもの。
pub struct Converted {
    /// 要約（`src/stubs/php.postcard`）。
    pub summary: Vec<u8>,
    /// 読むためのソース（`src/stubs/sources.postcard`）。
    pub sources: Vec<u8>,
    /// 入れていない宣言の名前の表（`src/stubs/elsewhere.hashes`）。
    pub elsewhere: Vec<u8>,
}

/// 元のデータ（`root`）を変換して、保存する形にする。
pub fn convert(root: &Path) -> Converted {
    let mut merged = FileSummary::default();
    let mut sources = Vec::new();
    for extension in EXTENSIONS {
        for path in php_files(&root.join(extension)).unwrap() {
            let source = fs::read(&path).unwrap();
            let arena = LocalArena::new();
            let program = parse(&arena, &source);
            assert!(!program.has_errors(), "{path:?}: {:?}", program.errors);
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            let latest = noted(name, latest(program));
            sources.push((name.to_owned(), compress_to_vec(&latest, BEST)));
            let program = parse(&arena, &latest);
            assert!(!program.has_errors(), "{path:?}: {:?}", program.errors);
            let summary = summarize(program);
            merged.classes.extend(summary.classes);
            merged.functions.extend(summary.functions);
            merged.constants.extend(summary.constants);
        }
    }
    // 同じ名前のものは、先のものだけを残す。
    let mut seen = HashSet::new();
    merged.classes.retain(|class| {
        !class.name.starts_with(HELPERS) && seen.insert(class.name.to_ascii_lowercase())
    });
    seen.clear();
    merged
        .functions
        .retain(|function| seen.insert(function.name.to_ascii_lowercase()));
    seen.clear();
    merged
        .constants
        .retain(|constant| seen.insert(constant.name.to_string()));
    evaluate_constants(&mut merged);
    distrust(&mut merged);
    let summary = postcard::to_allocvec(&merged).unwrap();
    Converted {
        elsewhere: elsewhere(root, &summary),
        summary,
        sources: postcard::to_allocvec(&sources).unwrap(),
    }
}

/// 元のデータを書き換えたことを、先頭に記したソース（Apache-2.0 の 4 条 b）。
fn noted(name: &str, source: Vec<u8>) -> Vec<u8> {
    let (major, minor) = LATEST;
    let rest = source.strip_prefix(b"<?php").unwrap();
    let note = format!(
        "<?php\n// {name} of jetbrains/phpstorm-stubs (Apache-2.0), modified by php-taso-lsp for PHP {major}.{minor}."
    );
    [note.as_bytes(), rest].concat()
}

/// 要約 `php` にない宣言の名前の表（`stubs::is_known_elsewhere`）。
///
/// 入れていない拡張と、最新の版で消えたもの。拡張の名前空間は、`Swoole\\` のように、それだけでも入れる。
fn elsewhere(root: &Path, php: &[u8]) -> Vec<u8> {
    let index = Index::with_php(postcard::from_bytes(php).unwrap());
    let mut names = BTreeSet::new();
    for path in php_files(root).unwrap() {
        let source = fs::read(&path).unwrap();
        let arena = LocalArena::new();
        let summary = summarize(parse(&arena, &source));
        let extension = path.strip_prefix(root).unwrap().iter().next().unwrap();
        let is_included = EXTENSIONS.iter().any(|included| *included == extension);
        let mut add = |name: &str| {
            names.insert(name_hash(name));
            if let Some(end) = name.find('\\').filter(|_| !is_included) {
                names.insert(name_hash(&name[..=end]));
            }
        };
        for class in &summary.classes {
            if index.class(&class.name).is_none() {
                add(&class.name);
                continue;
            }
            let methods = class.methods.iter().map(|method| &method.name);
            let methods = methods.filter(|name| index.method(&class.name, name).is_none());
            let properties = class.properties.iter().map(|property| &property.name);
            let properties = properties.filter(|name| index.property(&class.name, name).is_none());
            let constants = class.constants.iter().map(|constant| &constant.name);
            let constants = constants.filter(|name| index.constant(&class.name, name).is_none());
            for name in methods.chain(properties).chain(constants) {
                add(&format!("{}::{name}", class.name));
            }
        }
        let functions = summary.functions.iter().map(|function| &function.name);
        functions
            .filter(|name| index.function(name).is_none())
            .for_each(|name| add(name));
        let constants = summary.constants.iter().map(|constant| &constant.name);
        constants
            .filter(|name| index.constants(name).next().is_none())
            .for_each(|name| add(name));
    }
    names.into_iter().flat_map(u32::to_le_bytes).collect()
}

/// 実際の PHP の型と確かめられなかったものを、守られる型とせず、省ける引数を省けるとする。
fn distrust(summary: &mut FileSummary) {
    let listed = include_str!("unverified.txt").lines();
    let listed: HashMap<&str, Vec<&str>> = listed
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some((fields.next()?, fields.collect()))
        })
        .collect();
    let visit = |name: String, function: &mut Function| {
        let Some(places) = listed.get(&*name.to_ascii_lowercase()) else {
            return;
        };
        let is_listed = |place: &str| places.contains(&"*") || places.contains(&place);
        function.enforced &= !is_listed("returned");
        for (at, parameter) in function.parameters.iter_mut().enumerate() {
            parameter.enforced &= !is_listed(&at.to_string());
            if places.contains(&&*format!("{at}=")) {
                parameter.default = Some(Box::new(Type::Missing));
            }
        }
    };
    for function in &mut summary.functions {
        visit(function.name.to_string(), function);
    }
    for class in &mut summary.classes {
        for method in &mut class.methods {
            visit(format!("{}::{}", class.name, method.name), method);
        }
    }
}

/// 定数の値の式を、その型に置き換える。
///
/// 書かれた値は、元のデータを作った環境のもの（`PHP_VERSION` など）なので使わない。
fn evaluate_constants(summary: &mut FileSummary) {
    let copy = postcard::to_allocvec(summary).unwrap();
    let index = Index::with_php(postcard::from_bytes(&copy).unwrap());
    let evaluate = |constant: &mut Constant, expression: String| {
        // `case` には値がない。
        if constant.value.take().is_some() {
            let source = format!("<?php {expression};");
            let mut last = Last(Type::Missing);
            let arena = LocalArena::new();
            analyze(parse(&arena, source.as_bytes()), &index, &mut last);
            constant.r#type = last.0.generalize();
        }
    };
    for constant in &mut summary.constants {
        let expression = format!("\\{}", constant.name);
        evaluate(constant, expression);
        if *constant.name == *"PHP_INT_MIN" {
            // 書かれた値は、符号の前の数が整数に収まらないので、式としては小数になる。
            constant.r#type = Type::Int;
        }
    }
    for class in &mut summary.classes {
        for constant in &mut class.constants {
            let expression = format!("\\{}::{}", class.name, constant.name);
            evaluate(constant, expression);
        }
    }
}

/// 最後に評価した式の型。
struct Last(Type);

impl Observer for Last {
    fn expression(&mut self, _: TextRange, r#type: &Type) {
        self.0 = r#type.clone();
    }
}

/// 最新の版にない宣言を消し、型を最新の版のものに書き換えたソース。
fn latest(program: &Program) -> Vec<u8> {
    let mut rewriter = Rewriter {
        program,
        edits: Vec::new(),
    };
    rewriter.statements(program.statements.as_slice(), &mut NameScope::default());
    let mut source = program.source_text.to_vec();
    rewriter.edits.sort_by_key(|(range, _)| range.start);
    for (range, text) in rewriter.edits.into_iter().rev() {
        source.splice(range, text.into_bytes());
    }
    source
}

struct Rewriter<'a> {
    program: &'a Program<'a>,
    /// 置き換える範囲と、新しい文字列。重ならない。
    edits: Vec<(Range<usize>, String)>,
}

impl Rewriter<'_> {
    fn statements(&mut self, statements: &[Statement], names: &mut NameScope) {
        for statement in statements {
            self.statement(statement, names);
        }
    }

    fn statement(&mut self, statement: &Statement, names: &mut NameScope) {
        let (attributes, members) = match statement {
            Statement::Namespace(namespace) => {
                let body = match &namespace.body {
                    NamespaceBody::Implicit(body) => &body.statements,
                    NamespaceBody::BraceDelimited(block) => &block.statements,
                };
                return self.statements(body.as_slice(), &mut NameScope::of(namespace));
            }
            Statement::Use(r#use) => return names.import(r#use),
            Statement::Function(function) => {
                // `isset` などは関数ではなく構文。
                if function.name.value.starts_with(RESERVED) {
                    return self.remove(range(statement));
                }
                let attributes = function.attribute_lists.as_slice();
                if !self.removed(statement, attributes, names) {
                    let (parameters, hint) = (&function.parameter_list, &function.return_type_hint);
                    self.returned(attributes, parameters, hint.as_ref(), names);
                    self.parameters(parameters, names);
                    self.resolved(attributes, names);
                }
                return;
            }
            Statement::Class(class) => (&class.attribute_lists, &class.members),
            Statement::Interface(class) => (&class.attribute_lists, &class.members),
            Statement::Trait(class) => (&class.attribute_lists, &class.members),
            Statement::Enum(class) => (&class.attribute_lists, &class.members),
            Statement::Constant(_) | Statement::Expression(_) => {
                self.removed(statement, &[], names);
                return;
            }
            _ => return,
        };
        if !self.removed(statement, attributes.as_slice(), names) {
            self.resolved(attributes.as_slice(), names);
            for member in members {
                self.member(member, names);
            }
        }
    }

    fn member(&mut self, member: &ClassLikeMember, names: &NameScope) {
        let attributes = match member {
            ClassLikeMember::TraitUse(_) => return,
            ClassLikeMember::Constant(constant) => &constant.attribute_lists,
            ClassLikeMember::EnumCase(case) => &case.attribute_lists,
            ClassLikeMember::Property(Property::Plain(property)) => &property.attribute_lists,
            ClassLikeMember::Property(Property::Hooked(property)) => &property.attribute_lists,
            ClassLikeMember::Method(method) => &method.attribute_lists,
        };
        let attributes = attributes.as_slice();
        if self.removed(member, attributes, names) {
            return;
        }
        self.resolved(attributes, names);
        match member {
            ClassLikeMember::Method(method) => {
                if method.name.value.starts_with(RESERVED) {
                    let start = range(&method.name).start;
                    let mark = start..start + RESERVED.len();
                    self.edits.push((mark, String::new()));
                }
                let (parameters, hint) = (&method.parameter_list, &method.return_type_hint);
                self.returned(attributes, parameters, hint.as_ref(), names);
                self.parameters(parameters, names);
            }
            ClassLikeMember::Property(property) => {
                let Some(r#type) = latest_type(attributes, names) else {
                    return;
                };
                if let Some(hint) = property.hint() {
                    self.edits.push((range(hint), r#type));
                } else {
                    let start = range(property.variables()[0]).start;
                    self.edits.push((start..start, format!("{type} ")));
                }
            }
            _ => {}
        }
    }

    /// 版の違いを表すだけの属性を消す。
    fn resolved(&mut self, attributes: &[AttributeList], names: &NameScope) {
        for list in attributes {
            let mut names = list.attributes.iter().map(|a| names.class(&a.name));
            if names.all(|name| name.starts_with(INTERNAL)) {
                let mut range = range(list);
                let rest = &self.program.source_text[range.end..];
                range.end += rest.len() - rest.trim_ascii_start().len();
                self.edits.push((range, String::new()));
            }
        }
    }

    /// 最新の版にない宣言なら消す。
    fn removed(
        &mut self,
        node: &impl HasSpan,
        attributes: &[AttributeList],
        names: &NameScope,
    ) -> bool {
        let range = range(node);
        let removed = self.docblock(range.start).is_some_and(|docblock| {
            let text = String::from_utf8_lossy(&self.program.source_text[docblock]);
            text.split_once("@removed").is_some_and(|(_, rest)| {
                let since = rest.split_whitespace().next().unwrap();
                version(since) <= LATEST
            })
        });
        if !removed && available(attributes, names) {
            return false;
        }
        self.remove(range);
        true
    }

    /// docblock も消す。残すと、次の宣言のものになる。
    fn remove(&mut self, mut range: Range<usize>) {
        if let Some(docblock) = self.docblock(range.start) {
            range.start = docblock.start;
        }
        self.edits.push((range, String::new()));
    }

    /// `start` から始まる宣言の docblock。
    fn docblock(&self, start: usize) -> Option<Range<usize>> {
        let trivia = self.program.trivia.as_slice();
        let next = trivia.partition_point(|trivia| range(trivia).start < start);
        let mut end = start;
        for trivia in trivia[..next].iter().rev() {
            let range = range(trivia);
            if range.end != end {
                return None;
            }
            if trivia.kind == TriviaKind::DocBlockComment {
                return Some(range);
            }
            end = range.start;
        }
        None
    }

    /// 最新の版にない引数を消し、残りの型を最新の版のものにする。
    fn parameters(&mut self, list: &FunctionLikeParameterList, names: &NameScope) {
        let mut parameters = list.parameters.iter().peekable();
        // 残した引数の終わり。
        let mut end = None;
        while let Some(parameter) = parameters.next() {
            let attributes = parameter.attribute_lists.as_slice();
            if available(attributes, names) {
                end = Some(range(parameter).end);
                self.parameter(parameter, names);
                continue;
            }
            // 続けて消すものは、1 つの範囲にまとめる。
            let start = range(parameter).start;
            let is_removed =
                |next: &&FunctionLikeParameter| !available(next.attribute_lists.as_slice(), names);
            let mut last = parameter;
            while let Some(next) = parameters.next_if(is_removed) {
                last = next;
            }
            let removed = match parameters.peek() {
                Some(next) => start..range(*next).start,
                // 前の引数の後の `,` も消す。
                None => end.unwrap_or(start)..range(last).end,
            };
            self.edits.push((removed, String::new()));
        }
    }

    fn parameter(&mut self, parameter: &FunctionLikeParameter, names: &NameScope) {
        let attributes = parameter.attribute_lists.as_slice();
        self.resolved(attributes, names);
        let Some(r#type) = latest_type(attributes, names) else {
            return;
        };
        if let Some(hint) = &parameter.hint {
            self.edits.push((range(hint), r#type));
        } else {
            let marks = [parameter.ampersand, parameter.ellipsis];
            let marks = marks.iter().flatten().map(|mark| range(mark).start);
            let start = marks.fold(range(&parameter.variable).start, usize::min);
            self.edits.push((start..start, format!("{type} ")));
        }
    }

    fn returned(
        &mut self,
        attributes: &[AttributeList],
        parameters: &FunctionLikeParameterList,
        hint: Option<&FunctionLikeReturnTypeHint>,
        names: &NameScope,
    ) {
        let Some(r#type) = latest_type(attributes, names) else {
            return;
        };
        if let Some(hint) = hint {
            self.edits.push((range(&hint.hint), r#type));
        } else {
            let end = range(parameters).end;
            self.edits.push((end..end, format!(": {type}")));
        }
    }
}

fn range(node: &impl HasSpan) -> Range<usize> {
    let range = TextRange::of(node);
    range.start as usize..range.end as usize
}

/// 属性（`JetBrains\PhpStorm\Internal\<name>`）の引数。
fn arguments<'a>(
    attributes: &'a [AttributeList<'a>],
    name: &str,
    names: &NameScope,
) -> Option<impl Iterator<Item = &'a PartialArgument<'a>>> {
    let name = format!("JetBrains\\PhpStorm\\Internal\\{name}");
    let mut attributes = attributes.iter().flat_map(|list| list.attributes.iter());
    let attribute: &Attribute = attributes.find(|a| names.class(&a.name) == name)?;
    Some(attribute.argument_list.as_ref()?.arguments.iter())
}

/// 最新の版にあるか。
fn available(attributes: &[AttributeList], names: &NameScope) -> bool {
    let Some(arguments) = arguments(attributes, "PhpStormStubsElementAvailable", names) else {
        return true;
    };
    arguments.enumerate().all(|(position, argument)| {
        let (name, value) = match argument {
            PartialArgument::Positional(argument) => {
                let name: &[u8] = if position == 0 { b"from" } else { b"to" };
                (name, argument.value)
            }
            PartialArgument::Named(argument) => (argument.name.value, argument.value),
            other => panic!("知らない引数: {other:?}"),
        };
        let version = version(&string(value));
        match name {
            b"from" => version <= LATEST,
            b"to" => version >= LATEST,
            other => panic!("知らない引数: {}", String::from_utf8_lossy(other)),
        }
    })
}

/// `LanguageLevelTypeAware` の、最も新しい版の型。`T[]` は PHP の宣言に書けないので `array` にする。
fn latest_type(attributes: &[AttributeList], names: &NameScope) -> Option<String> {
    let argument = arguments(attributes, "LanguageLevelTypeAware", names)?.next()?;
    let PartialArgument::Positional(argument) = argument else {
        panic!("知らない引数: {argument:?}");
    };
    let Expression::Array(types) = argument.value else {
        panic!("版と型の配列でない: {argument:?}");
    };
    let types = types.elements.iter().map(|element| match element {
        ArrayElement::KeyValue(item) => (version(&string(item.key)), string(item.value)),
        other => panic!("版と型の組でない: {other:?}"),
    });
    types
        .filter(|(version, _)| *version <= LATEST)
        .max_by_key(|(version, _)| *version)
        .map(|(_, r#type)| {
            let members = r#type
                .split('|')
                .map(|t| if t.ends_with("[]") { "array" } else { t });
            members.collect::<Vec<_>>().join("|")
        })
}

fn string(expression: &Expression) -> String {
    match expression {
        Expression::Literal(Literal::String(string)) => {
            String::from_utf8(string.value.unwrap().to_vec()).unwrap()
        }
        other => panic!("文字列でない: {other:?}"),
    }
}

fn version(text: &str) -> Version {
    let mut parts = text.split('.').map(|part| part.parse().unwrap());
    (parts.next().unwrap(), parts.next().unwrap_or(0))
}
