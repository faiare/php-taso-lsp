//! 1 つのファイルの中の名前を、移した後の名前に合わせる。
//!
//! 名前空間と `use` が変わった後で、書かれた名前それぞれが前と同じものを指すかを確かめ、指さなくなるものだけを
//! 直す。短い名前が別のものと重なれば、前の名前を別名として残すか、完全な名前で書く。

use std::collections::HashMap;

use mago_span::HasSpan;
use mago_syntax::cst::{
    Expression, Identifier, Namespace, NamespaceBody, Node, Program, Statement, Use, UseItem,
    UseItems,
};

use crate::framework::Framework;
use crate::header::{Edit, Header, import_statement, newline};
use crate::index::{Index, constant_key, summarize};
use crate::names::{ImportKind, imports};
use crate::parse::TextRange;
use crate::references::{Named, constant_name, documented, short};

/// 前の完全な名前から、新しい完全な名前。
#[derive(Debug, Default)]
pub(super) struct Renames(HashMap<(ImportKind, String), String>);

impl Renames {
    pub fn insert(&mut self, kind: ImportKind, old: &str, new: String) {
        self.0.insert((kind, key(kind, old)), new);
    }

    /// 変わらなければ `None`。
    fn get(&self, kind: ImportKind, old: &str) -> Option<&str> {
        self.0.get(&(kind, key(kind, old))).map(String::as_str)
    }

    /// 移した後に、`name` の宣言があることになるか。
    fn creates(&self, kind: ImportKind, name: &str) -> bool {
        let same = |(at, _): &(ImportKind, String), new: &str| {
            *at == kind && key(kind, new) == key(kind, name)
        };
        self.0.iter().any(|(old, new)| same(old, new))
    }
}

/// 大文字と小文字の違いを除いた、完全な名前。
pub(super) fn key(kind: ImportKind, name: &str) -> String {
    match kind {
        ImportKind::Class | ImportKind::Function => name.to_ascii_lowercase(),
        ImportKind::Constant => constant_key(name),
    }
}

/// 名前空間。なければ空。
pub(super) fn namespace_of(name: &str) -> &str {
    name.rsplit_once('\\')
        .map_or("", |(namespace, _)| namespace)
}

pub(super) fn join(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        name.to_owned()
    } else {
        format!("{namespace}\\{name}")
    }
}

/// ファイルの宣言 1 つ。
#[derive(Debug)]
pub(super) struct Declaration {
    pub kind: ImportKind,
    /// 完全な名前。
    pub name: String,
    /// 短い名前の範囲。
    pub range: TextRange,
}

/// クラス・関数・`const` の定数の宣言。`define` は、名前空間によらないので含まない。
pub(super) fn declarations(program: &Program) -> Vec<Declaration> {
    let summary = summarize(program);
    let classes = summary.classes.iter();
    let classes = classes.map(|class| (ImportKind::Class, &class.name, class.range));
    let functions = summary.functions.iter();
    let functions = functions.map(|f| (ImportKind::Function, &f.name, f.range));
    let constants = summary.constants.iter();
    let constants = constants.filter(|constant| constant_name(constant) == constant.range);
    let constants = constants.map(|c| (ImportKind::Constant, &c.name, c.range));
    classes
        .chain(functions)
        .chain(constants)
        .map(|(kind, name, range)| Declaration {
            kind,
            name: name.to_string(),
            range: range.last(short(name).len()),
        })
        .collect()
}

/// 名前空間それぞれの始まり。先頭は、名前空間の外。
pub(super) fn block_starts(program: &Program) -> Vec<u32> {
    let namespaces = program.statements.iter().filter_map(|s| match s {
        Statement::Namespace(namespace) => Some(TextRange::of(namespace).start),
        _ => None,
    });
    std::iter::once(0).chain(namespaces).collect()
}

/// `position` を含む名前空間の番号。
pub(super) fn block_at(starts: &[u32], position: u32) -> usize {
    starts.partition_point(|start| *start <= position) - 1
}

/// 移すファイルの、名前空間の変更。
#[derive(Debug)]
pub(super) struct Relocation {
    /// 変える名前空間の番号（[`block_starts`]）。
    pub block: usize,
    pub namespace: String,
}

#[derive(Debug, Default)]
pub(super) struct Rewritten {
    /// 位置の順。同じ位置のものは、書く順。
    pub edits: Vec<Edit>,
    /// 移すと別のものを指すかもしれないが、前に指していたものが見つからない名前。
    pub unknown: Vec<TextRange>,
    /// 調べた名前の、最後の部分。位置の順。
    pub seen: Vec<TextRange>,
}

/// `relocation` は、移すファイルでだけ渡す。
pub(super) fn rewrite(
    index: &Index,
    renames: &Renames,
    program: &Program,
    source: &str,
    relocation: Option<&Relocation>,
) -> Rewritten {
    let mut collector = Collector {
        blocks: vec![Block::new(Header::at(program, 0), None)],
        current: 0,
    };
    Node::Program(program).visit_children(|child| collector.visit(child, program));
    let starts = block_starts(program);
    let mut blocks = collector.blocks;
    for name in documented(program, |_| true) {
        if name.is_certain
            && let Named::Class(_) = name.named
        {
            blocks[block_at(&starts, name.written.start)]
                .names
                .push(Name {
                    kind: ImportKind::Class,
                    range: name.written,
                    documented: true,
                });
        }
    }
    let mut declared: Vec<Vec<Declaration>> = blocks.iter().map(|_| Vec::new()).collect();
    for declaration in declarations(program) {
        declared[block_at(&starts, declaration.range.start)].push(declaration);
    }
    let framework = Framework::of(index);
    let mut result = Rewritten::default();
    for (number, (mut block, declared)) in blocks.into_iter().zip(declared).enumerate() {
        block.names.sort_by_key(|name| name.range);
        block.names.dedup_by_key(|name| name.range);
        let before = block.header.namespace.clone();
        let namespace = relocation
            .filter(|relocation| relocation.block == number)
            .map_or_else(|| before.clone(), |relocation| relocation.namespace.clone());
        let mut rewriter = Rewriter {
            index,
            framework: &framework,
            renames,
            source,
            moves: relocation.is_some(),
            before,
            namespace,
            block: &block,
            imports: Vec::new(),
            claims: HashMap::new(),
            added: Vec::new(),
            result: &mut result,
        };
        rewriter.run(&declared);
    }
    result.edits.sort_by_key(|edit| edit.range);
    result.seen.sort_unstable();
    result
}

/// 名前空間 1 つの中に書かれたもの。
struct Block {
    header: Header,
    namespace: Option<Declared>,
    uses: Vec<UseStatement>,
    names: Vec<Name>,
}

/// 名前空間の宣言。
struct Declared {
    /// `namespace` の語。
    keyword: TextRange,
    name: Option<TextRange>,
    /// 波括弧で囲むなら `None`、でなければ `;` までの範囲。
    statement: Option<TextRange>,
}

struct UseStatement {
    range: TextRange,
    /// グループの、共通の前置き。
    prefix: Option<TextRange>,
    items: Vec<Item>,
}

struct Item {
    kind: ImportKind,
    range: TextRange,
    name: TextRange,
    /// `as` があるか。
    aliased: bool,
    /// このファイルでの名前。
    alias: String,
    /// 完全な名前。
    full: String,
}

/// クラス・関数・定数を使った場所。
struct Name {
    kind: ImportKind,
    /// 名前空間を含む、書かれた全体。
    range: TextRange,
    documented: bool,
}

impl Block {
    fn new(header: Header, namespace: Option<Declared>) -> Self {
        Self {
            header,
            namespace,
            uses: Vec::new(),
            names: Vec::new(),
        }
    }
}

struct Collector {
    blocks: Vec<Block>,
    current: usize,
}

impl Collector {
    fn visit(&mut self, node: Node, program: &Program) {
        match node {
            Node::Namespace(namespace) => {
                let start = TextRange::of(namespace).start as usize;
                let header = Header::at(program, start);
                self.blocks
                    .push(Block::new(header, Some(Declared::of(namespace))));
                let outer = std::mem::replace(&mut self.current, self.blocks.len() - 1);
                Node::NamespaceBody(&namespace.body)
                    .visit_children(|child| self.visit(child, program));
                self.current = outer;
                return;
            }
            Node::Use(r#use) => {
                self.blocks[self.current].uses.push(UseStatement::of(r#use));
                return;
            }
            Node::Identifier(name) => return self.name(ImportKind::Class, name),
            Node::ConstantAccess(constant) => {
                return self.name(ImportKind::Constant, &constant.name);
            }
            Node::FunctionCall(call) => {
                if let Expression::Identifier(name) = call.function {
                    self.name(ImportKind::Function, name);
                    return self.visit(Node::ArgumentList(&call.argument_list), program);
                }
            }
            Node::FunctionPartialApplication(call) => {
                if let Expression::Identifier(name) = call.function {
                    self.name(ImportKind::Function, name);
                    return self.visit(Node::PartialArgumentList(&call.argument_list), program);
                }
            }
            _ => {}
        }
        node.visit_children(|child| self.visit(child, program));
    }

    fn name(&mut self, kind: ImportKind, name: &Identifier) {
        self.blocks[self.current].names.push(Name {
            kind,
            range: TextRange::of(name),
            documented: false,
        });
    }
}

impl Declared {
    fn of(namespace: &Namespace) -> Self {
        let keyword = TextRange::of(&namespace.namespace);
        Self {
            keyword,
            name: namespace.name.as_ref().map(TextRange::of),
            statement: match &namespace.body {
                NamespaceBody::Implicit(body) => Some(TextRange {
                    start: keyword.start,
                    end: body.terminator.span().end.offset,
                }),
                NamespaceBody::BraceDelimited(_) => None,
            },
        }
    }
}

impl UseStatement {
    fn of(r#use: &Use) -> Self {
        let (prefix, items): (_, Vec<&UseItem>) = match &r#use.items {
            UseItems::Sequence(list) => (None, list.items.iter().collect()),
            UseItems::TypedSequence(list) => (None, list.items.iter().collect()),
            UseItems::TypedList(list) => (Some(&list.namespace), list.items.iter().collect()),
            UseItems::MixedList(list) => {
                let items = list.items.iter().map(|item| &item.item);
                (Some(&list.namespace), items.collect())
            }
        };
        let items = items.into_iter().zip(imports(r#use));
        Self {
            range: TextRange::of(r#use),
            prefix: prefix.map(TextRange::of),
            items: items
                .map(|(item, import)| Item {
                    kind: import.kind,
                    range: TextRange::of(item),
                    name: TextRange::of(&item.name),
                    aliased: item.alias.is_some(),
                    alias: import.alias,
                    full: import.name,
                })
                .collect(),
        }
    }
}

/// 取り込んだ名前 1 つの、移した後のこと。
struct Import<'a> {
    item: &'a Item,
    /// 取り込む完全な名前。
    target: String,
    /// このファイルでの名前。
    alias: String,
    fate: Fate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    Kept,
    Changed,
    /// 同じ名前空間のものになったので、書かなくてよい。
    Needless,
    /// ほかの名前と重なるので取り込めず、使う場所に完全な名前を書く。
    Inlined,
}

/// 書かれた名前の、指すものの決まり方。
enum Form {
    /// 先頭に `\` がある。
    Absolute,
    /// `use` で取り込んだ名前か、それで始まる。
    Imported(usize),
    /// 同じ名前空間。
    Here,
    /// 同じ名前空間に宣言がないので、名前空間の外の関数か定数。
    Global,
}

/// 名前 1 つと、指すもの。
struct Usage<'a> {
    name: &'a Name,
    written: &'a str,
    form: Form,
    old: String,
    new: String,
    /// 指すものが見つかっているか。
    known: bool,
}

impl Usage<'_> {
    fn is_changed(&self) -> bool {
        self.old != self.new
    }
}

struct Rewriter<'a> {
    index: &'a Index,
    framework: &'a Framework<'a>,
    renames: &'a Renames,
    source: &'a str,
    /// 移すファイルか。移さないファイルの宣言は、同じ名前でも変えない。
    moves: bool,
    before: String,
    /// 移した後の名前空間。
    namespace: String,
    block: &'a Block,
    imports: Vec<Import<'a>>,
    /// 短い名前と、移した後にそれが指すもの。
    claims: HashMap<(ImportKind, String), String>,
    /// 足す `use`。
    added: Vec<(ImportKind, String, String)>,
    result: &'a mut Rewritten,
}

impl<'a> Rewriter<'a> {
    fn run(&mut self, declared: &[Declaration]) {
        for declaration in declared {
            let Declaration { kind, name, range } = declaration;
            let new = self.renames.get(*kind, name).filter(|_| self.moves);
            let new = new.unwrap_or(name).to_owned();
            self.replace(*range, short(&new));
            self.claim(*kind, short(&new), &new);
        }
        let block = self.block;
        self.imports = block
            .uses
            .iter()
            .flat_map(|statement| &statement.items)
            .map(|item| Import {
                item,
                target: self.renamed(item.kind, &item.full),
                alias: item.alias.clone(),
                fate: Fate::Kept,
            })
            .collect();
        let items = block.uses.iter().flat_map(|statement| &statement.items);
        self.result
            .seen
            .extend(items.map(|item| item.name.last(short(&item.full).len())));
        let mut uses: Vec<Usage> = block.names.iter().filter_map(|n| self.resolve(n)).collect();
        self.follow_namespaces(&uses);
        self.settle(&uses);
        for used in &uses {
            self.result
                .seen
                .push(used.name.range.last(short(used.written).len()));
            if let Some(new) = self.written(used) {
                self.replace(used.name.range, &new);
            }
        }
        uses.retain(|used| matches!(used.form, Form::Imported(_)));
        self.drop_unused(&uses);
        self.write_header();
    }

    fn text(&self, range: TextRange) -> &'a str {
        &self.source[range.start as usize..range.end as usize]
    }

    fn replace(&mut self, range: TextRange, new: &str) {
        if self.text(range) != new {
            self.result.edits.push(Edit {
                range,
                text: new.to_owned(),
            });
        }
    }

    fn renamed(&self, kind: ImportKind, name: &str) -> String {
        self.renames.get(kind, name).unwrap_or(name).to_owned()
    }

    fn exists(&self, kind: ImportKind, name: &str) -> bool {
        match kind {
            ImportKind::Class => self.framework.class(name).is_some(),
            ImportKind::Function => self.index.function(name).is_some(),
            ImportKind::Constant => self.index.constants(name).next().is_some(),
        }
    }

    /// `alias` で `target` を指すことにする。すでに別のものを指していれば `false`。
    fn claim(&mut self, kind: ImportKind, alias: &str, target: &str) -> bool {
        let target = key(kind, target);
        let claimed = self.claims.entry((kind, key(kind, alias)));
        *claimed.or_insert_with(|| target.clone()) == target
    }

    /// 移す前に指しているもの。関数と定数で、宣言が見つからなければ `None`。
    fn resolve(&self, name: &'a Name) -> Option<Usage<'a>> {
        let written = self.text(name.range);
        let kind = name.kind;
        let found = |form, old: String| {
            let new = self.renames.get(kind, &old);
            let known = new.is_some() || self.exists(kind, &old);
            Usage {
                name,
                written,
                form,
                new: new.unwrap_or(&old).to_owned(),
                old,
                known,
            }
        };
        if let Some(absolute) = written.strip_prefix('\\') {
            return Some(found(Form::Absolute, absolute.to_owned()));
        }
        let (first, rest) = match written.split_once('\\') {
            Some((first, rest)) => (first, Some(rest)),
            None => (written, None),
        };
        if let Some(rest) = rest
            && first.eq_ignore_ascii_case("namespace")
        {
            return Some(found(Form::Here, join(&self.before, rest)));
        }
        let through = if rest.is_some() {
            ImportKind::Class
        } else {
            kind
        };
        let import = self.imports.iter().rposition(|import| {
            let item = import.item;
            item.kind == through && key(through, &item.alias) == key(through, first)
        });
        if let Some(import) = import {
            let full = &self.imports[import].item.full;
            let old = rest.map_or_else(|| full.clone(), |rest| join(full, rest));
            return Some(found(Form::Imported(import), old));
        }
        let here = found(Form::Here, join(&self.before, written));
        if kind == ImportKind::Class || rest.is_some() {
            return Some(here);
        }
        let used = if here.known {
            here
        } else {
            found(Form::Here, written.to_owned())
        };
        // 名前空間の外の関数と定数は、名前空間の中でも短い名前で使える。
        let form = if used.old.contains('\\') || used.is_changed() {
            Form::Here
        } else {
            Form::Global
        };
        used.known.then_some(Usage { form, ..used })
    }

    /// `use App\Old;` と `Old\Foo` のように名前空間を取り込んでいて、使うものがすべて同じ名前空間に移るなら、
    /// その名前空間を取り込む。
    fn follow_namespaces(&mut self, uses: &[Usage]) {
        for (number, import) in self.imports.iter_mut().enumerate() {
            let full = &import.item.full;
            if import.target != *full {
                continue;
            }
            let mut heads = uses
                .iter()
                .filter(|used| {
                    matches!(used.form, Form::Imported(n) if n == number)
                        && used.written.contains('\\')
                })
                .map(|used| used.new.strip_suffix(&used.old[full.len()..]));
            if let Some(Some(head)) = heads.next()
                && heads.all(|other| other == Some(head))
            {
                import.target = head.to_owned();
            }
        }
    }

    /// 取り込む名前と、このファイルでの短い名前を決める。
    fn settle(&mut self, uses: &[Usage]) {
        // 変わらない名前を先に決め、変わるものに譲らせる。
        let (steady, renamed): (Vec<usize>, Vec<usize>) =
            (0..self.imports.len()).partition(|number| {
                let import = &self.imports[*number];
                import.item.aliased || self.same_short(import.item.kind, import)
            });
        for number in steady {
            let Import { item, target, .. } = &self.imports[number];
            let (kind, target) = (item.kind, target.clone());
            let alias = if item.aliased {
                item.alias.clone()
            } else {
                short(&target).to_owned()
            };
            self.import_as(number, kind, &target, &[&alias]);
        }
        let stays = self.before.eq_ignore_ascii_case(&self.namespace);
        for used in uses {
            let kind = used.name.kind;
            let is_junk = used.name.documented && !used.known;
            match used.form {
                Form::Here if !is_junk => match used.written.split_once('\\') {
                    None if key(kind, short(&used.new)) == key(kind, used.written) => {
                        self.claim(kind, used.written, &used.new);
                    }
                    Some((first, _)) if stays && !first.eq_ignore_ascii_case("namespace") => {
                        let target = join(&self.before, first);
                        self.claim(ImportKind::Class, first, &target);
                    }
                    _ => {}
                },
                Form::Global => {
                    self.claim(kind, used.written, &used.new);
                }
                _ => {}
            }
        }
        for number in renamed {
            let Import { item, target, .. } = &self.imports[number];
            let (kind, target) = (item.kind, target.clone());
            self.import_as(number, kind, &target, &[short(&target), &item.alias]);
        }
    }

    fn same_short(&self, kind: ImportKind, import: &Import) -> bool {
        key(kind, short(&import.target)) == key(kind, &import.item.alias)
    }

    /// `wanted` のうち、使える最初の名前で取り込む。
    fn import_as(&mut self, number: usize, kind: ImportKind, target: &str, wanted: &[&str]) {
        let alias = wanted
            .iter()
            .find(|alias| self.claim(kind, alias, target))
            .map(ToString::to_string);
        let needless = |namespace: &str, full: &str, alias: &str| {
            namespace.eq_ignore_ascii_case(namespace_of(full))
                && key(kind, alias) == key(kind, short(full))
        };
        let import = &mut self.imports[number];
        let item = import.item;
        let Some(alias) = alias else {
            import.fate = Fate::Inlined;
            return;
        };
        import.fate = if needless(&self.namespace, target, &alias)
            && !needless(&self.before, &item.full, &item.alias)
        {
            Fate::Needless
        } else if target == item.full {
            Fate::Kept
        } else {
            Fate::Changed
        };
        import.alias = alias;
    }

    /// 移した後に書く名前。変えなくてよければ `None`。
    fn written(&mut self, used: &Usage) -> Option<String> {
        let absolute = || format!("\\{}", used.new);
        let kind = used.name.kind;
        match used.form {
            Form::Absolute => used.is_changed().then(absolute),
            Form::Imported(number) => {
                let import = &self.imports[number];
                if import.fate == Fate::Inlined {
                    return Some(absolute());
                }
                let same = key(kind, &import.alias) == key(kind, &import.item.alias);
                if !used.written.contains('\\') {
                    let kept = same && (import.item.aliased || !used.is_changed());
                    return (!kept).then(|| import.alias.clone());
                }
                let Some(rest) = below(&import.target, &used.new) else {
                    return Some(absolute());
                };
                (used.is_changed() || !same).then(|| join(&import.alias, rest))
            }
            Form::Global => {
                let here = join(&self.namespace, used.written);
                let hidden = !self.namespace.eq_ignore_ascii_case(&self.before)
                    && (self.renames.creates(kind, &here)
                        || self.exists(kind, &here) && self.renames.get(kind, &here).is_none());
                hidden.then(absolute)
            }
            Form::Here => {
                let stays = self.before.eq_ignore_ascii_case(&self.namespace);
                if !used.known {
                    // docblock には、クラスでない語も書かれる。
                    if !stays && !used.name.documented {
                        let range = used.name.range.last(short(used.written).len());
                        self.result.unknown.push(range);
                    }
                    return None;
                }
                if !used.written.contains('\\') {
                    let text = self.refer(kind, &used.new, used.written);
                    // 書き方の違い（大文字と小文字）は、名前が変わらなければ残す。
                    let kept = !used.is_changed() && key(kind, &text) == key(kind, used.written);
                    return (!kept).then_some(text);
                }
                if stays && !used.is_changed() {
                    return None;
                }
                let Some(rest) = below(&self.namespace, &used.new) else {
                    return Some(absolute());
                };
                let first = rest.split('\\').next().unwrap_or(rest);
                if used
                    .written
                    .get(..10)
                    .is_some_and(|w| w.eq_ignore_ascii_case("namespace\\"))
                {
                    return Some(format!("namespace\\{rest}"));
                }
                if !rest.contains('\\') {
                    return Some(self.refer(kind, &used.new, rest));
                }
                let target = join(&self.namespace, first);
                let free = self.claim(ImportKind::Class, first, &target);
                Some(if free { rest.to_owned() } else { absolute() })
            }
        }
    }

    /// `full` を短く書く名前。要れば `use` を足す。使える名前がなければ、完全な名前。
    fn refer(&mut self, kind: ImportKind, full: &str, written: &str) -> String {
        let imported = self.imports.iter().find(|import| {
            matches!(import.fate, Fate::Kept | Fate::Changed)
                && import.item.kind == kind
                && key(kind, &import.target) == key(kind, full)
        });
        if let Some(import) = imported {
            return import.alias.clone();
        }
        let mut added = self.added.iter();
        if let Some((_, _, alias)) = added.find(|(k, name, _)| *k == kind && name == full) {
            return alias.clone();
        }
        let is_here = namespace_of(full).eq_ignore_ascii_case(&self.namespace);
        for alias in [short(full), written] {
            if self.claim(kind, alias, full) {
                if !is_here || key(kind, alias) != key(kind, short(full)) {
                    self.added.push((kind, full.to_owned(), alias.to_owned()));
                }
                return alias.to_owned();
            }
        }
        format!("\\{full}")
    }

    /// 取り込んだ名前空間のものがすべて別の所に移って、使わなくなった `use` を除く。
    fn drop_unused(&mut self, uses: &[Usage]) {
        for number in 0..self.imports.len() {
            let import = &self.imports[number];
            if import.fate != Fate::Kept || self.exists(import.item.kind, &import.item.full) {
                continue;
            }
            let mut users = uses
                .iter()
                .filter(|used| matches!(used.form, Form::Imported(n) if n == number))
                .peekable();
            if users.peek().is_some()
                && users.all(|used| used.is_changed() && below(&import.target, &used.new).is_none())
            {
                self.imports[number].fate = Fate::Needless;
            }
        }
    }

    /// 名前空間の宣言と `use` を書き換える。
    fn write_header(&mut self) {
        let block = self.block;
        // なくなる文。
        let mut gone = Vec::new();
        let mut opening = None;
        if self.namespace != self.before {
            match &block.namespace {
                None => opening = Some(format!("namespace {};", self.namespace)),
                Some(Declared {
                    statement: Some(statement),
                    ..
                }) if self.namespace.is_empty() => gone.push(*statement),
                Some(Declared {
                    name: Some(name), ..
                }) if !self.namespace.is_empty() => {
                    let namespace = self.namespace.clone();
                    self.replace(*name, &namespace);
                }
                // `namespace App {` と `namespace {`。
                Some(Declared { keyword, name, .. }) => {
                    let after = TextRange {
                        start: keyword.end,
                        end: name.map_or(keyword.end, |name| name.end),
                    };
                    let text = match &*self.namespace {
                        "" => String::new(),
                        namespace => format!(" {namespace}"),
                    };
                    self.replace(after, &text);
                }
            }
        }
        let mut imports = std::mem::take(&mut self.imports).into_iter();
        for statement in &block.uses {
            let items: Vec<Import> = imports.by_ref().take(statement.items.len()).collect();
            if !self.write_use(statement, &items) {
                gone.push(statement.range);
            }
        }
        self.write_added(opening, gone);
    }

    /// `use` 文 1 つを書き換える。残すものがなければ `false`。
    fn write_use(&mut self, statement: &UseStatement, items: &[Import]) -> bool {
        let stays = |import: &Import| matches!(import.fate, Fate::Kept | Fate::Changed);
        let named = |import: &Import, name: &str| {
            let item = import.item;
            if item.aliased || key(item.kind, &import.alias) == key(item.kind, short(name)) {
                name.to_owned()
            } else {
                format!("{name} as {}", import.alias)
            }
        };
        let Some(prefix) = statement.prefix else {
            for import in items.iter().filter(|import| import.fate == Fate::Changed) {
                let absolute = self.text(import.item.name).starts_with('\\');
                let text = named(import, &import.target);
                let text = if absolute { format!("\\{text}") } else { text };
                self.replace(import.item.name, &text);
            }
            return self.remove_items(items, &stays);
        };
        // 中のものがすべて同じ名前空間に移るなら、前置きだけを変える。
        let mut heads = items.iter().map(|import| {
            let rest = self.text(import.item.name);
            let head = import.target.strip_suffix(rest)?.strip_suffix('\\')?;
            (import.fate == Fate::Changed && named(import, rest) == rest).then_some(head)
        });
        if let Some(Some(head)) = heads.next()
            && heads.all(|other| other == Some(head))
        {
            let absolute = self.text(prefix).starts_with('\\');
            let mark = if absolute { "\\" } else { "" };
            self.replace(prefix, &format!("{mark}{head}"));
            return true;
        }
        let shared = self.text(prefix).trim_start_matches('\\');
        let is_inside = |import: &Import| below(shared, &import.target).is_some();
        for import in items.iter().filter(|import| import.fate == Fate::Changed) {
            if let Some(rest) = below(shared, &import.target) {
                self.replace(import.item.name, &named(import, rest));
            } else {
                let kind = import.item.kind;
                self.added
                    .push((kind, import.target.clone(), import.alias.clone()));
            }
        }
        self.remove_items(items, &|import| {
            stays(import) && (import.fate == Fate::Kept || is_inside(import))
        })
    }

    /// `stays` でないものを、区切りの `,` と一緒に除く。すべてなら、何もせず `false`。
    fn remove_items(&mut self, items: &[Import], stays: &dyn Fn(&Import) -> bool) -> bool {
        let Some(last) = items.iter().rposition(stays) else {
            return false;
        };
        for (number, import) in items.iter().enumerate() {
            if number < last && !stays(import) {
                self.replace(
                    TextRange {
                        start: import.item.range.start,
                        end: items[number + 1].item.range.start,
                    },
                    "",
                );
            }
        }
        if let Some(end) = items.last().filter(|_| last + 1 < items.len()) {
            self.replace(
                TextRange {
                    start: items[last].item.range.end,
                    end: end.item.range.end,
                },
                "",
            );
        }
        true
    }

    /// 足す `use` を書き、`gone` の文を行ごと除く。
    fn write_added(&mut self, opening: Option<String>, mut gone: Vec<TextRange>) {
        let mut header = self.block.header.clone();
        header.forget_uses(&gone);
        let mut added = std::mem::take(&mut self.added);
        added.sort_by(|a, b| {
            (a.0 != ImportKind::Class, &a.1).cmp(&(b.0 != ImportKind::Class, &b.1))
        });
        added.dedup();
        let newline = newline(self.source);
        let mut edits = Vec::new();
        if header.has_uses() {
            edits.extend(opening.and_then(|opening| header.open(self.source, &opening)));
            for (kind, name, alias) in &added {
                edits.extend(header.import(self.source, *kind, name, alias));
            }
        } else {
            let lines = added.iter();
            let lines: Vec<String> = lines
                .map(|(kind, name, alias)| import_statement(*kind, name, alias))
                .collect();
            let lines = lines.join(newline);
            // 前からある文の場所を使えば、まわりの空行がそのまま残る。
            let replaced = !lines.is_empty() && !gone.is_empty();
            let mut parts: Vec<String> = opening.into_iter().collect();
            if replaced {
                edits.push(Edit {
                    range: gone.remove(0),
                    text: lines,
                });
            } else if !lines.is_empty() {
                parts.push(lines);
            }
            if !parts.is_empty() {
                let text = parts.join(&newline.repeat(2));
                edits.extend(header.open(self.source, &text));
            }
        }
        edits.extend(
            whole_lines(self.source, &gone)
                .into_iter()
                .map(|range| Edit {
                    range,
                    text: String::new(),
                }),
        );
        self.result.edits.extend(edits);
    }
}

/// `full` が名前空間 `namespace` の下にあれば、その後ろの部分。
fn below<'n>(namespace: &str, full: &'n str) -> Option<&'n str> {
    if namespace.is_empty() {
        return Some(full);
    }
    let head = full.get(..namespace.len())?;
    let rest = full.get(namespace.len()..)?.strip_prefix('\\')?;
    head.eq_ignore_ascii_case(namespace).then_some(rest)
}

/// 文を除くための範囲。文だけの行は行ごと除き、前後の空行が続くなら 1 つにする。
fn whole_lines(source: &str, statements: &[TextRange]) -> Vec<TextRange> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for statement in statements {
        let (mut start, mut end) = (statement.start as usize, statement.end as usize);
        let line = source[..start].rfind('\n').map_or(0, |at| at + 1);
        let next = source[end..]
            .find('\n')
            .map_or(source.len(), |at| end + at + 1);
        if source[line..start].trim().is_empty() && source[end..next].trim().is_empty() {
            (start, end) = (line, next);
        }
        match ranges.last_mut() {
            Some((_, last)) if *last == start => *last = end,
            _ => ranges.push((start, end)),
        }
    }
    let blank = |line: &str| line.trim().is_empty();
    ranges
        .into_iter()
        .map(|(start, mut end)| {
            let before = source[..start].strip_suffix('\n');
            let above = before.map(|before| before.rsplit('\n').next().unwrap_or(before));
            let next = source[end..].find('\n').map(|at| end + at + 1);
            if above.is_some_and(blank)
                && let Some(next) = next
                && blank(&source[end..next])
            {
                end = next;
            }
            TextRange::at(start, end - start)
        })
        .collect()
}
