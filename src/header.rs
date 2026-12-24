// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/CodeTransform/Adapter/TolerantParser/Refactor/TolerantImportName.php @ 8244fb37

//! ファイルの先頭の `use` と、それを足す編集。

use mago_span::HasSpan;
use mago_syntax::cst::{Namespace, NamespaceBody, Program, Statement};

use crate::names::{Import, ImportKind, NameScope, imports, namespace_body, text};
use crate::parse::TextRange;

/// ソースの一部の置き換え。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: TextRange,
    pub text: String,
}

impl Edit {
    pub(crate) fn insert(at: usize, text: String) -> Self {
        Self {
            range: TextRange::at(at, 0),
            text,
        }
    }
}

/// ある位置で通じる名前。
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub names: NameScope,
    /// なければ空。
    pub namespace: String,
    pub imports: Vec<Import>,
    /// 同じ名前空間で、このファイルが宣言するクラスの短い名前。
    declared: Vec<String>,
    /// `use` 文の範囲と、最初に取り込む名前の [`sort_key`]。
    uses: Vec<(TextRange, (bool, String))>,
    /// `use` 文がないときに、すぐ後ろに書く位置。
    anchor: Option<usize>,
}

impl Header {
    /// `offset` を含む名前空間のもの。
    pub fn at(program: &Program, offset: usize) -> Self {
        let mut header = Self::default();
        let mut statements = program.statements.as_slice();
        let namespaces = statements.iter().filter_map(|statement| match statement {
            Statement::Namespace(namespace) => Some(namespace),
            _ => None,
        });
        // 書きかけの位置が範囲から漏れることがあるので、前で始まる最後のものとする。
        let namespace = namespaces
            .take_while(|namespace| TextRange::of(*namespace).start as usize <= offset)
            .last();
        if let Some(namespace) = namespace {
            header.names = NameScope::of(namespace);
            header.namespace = header.names.qualify("");
            header.namespace.pop();
            header.anchor = Some(body_start(namespace));
            statements = namespace_body(namespace);
        }
        header.read(statements, namespace.is_some());
        header
    }

    fn read(&mut self, statements: &[Statement], in_namespace: bool) {
        for statement in statements {
            let end = TextRange::of(statement).end as usize;
            let name = match statement {
                Statement::OpeningTag(_) if self.anchor.is_none() => {
                    self.anchor = Some(end);
                    continue;
                }
                Statement::Declare(_) if !in_namespace && self.uses.is_empty() => {
                    self.anchor = Some(end);
                    continue;
                }
                Statement::Use(r#use) => {
                    self.names.import(r#use);
                    let imports = imports(r#use);
                    // Blade の `@use(…)` の隣には、`use` 文を足せない。
                    let is_directive = r#use.r#use.value.starts_with(b"@");
                    if let Some(first) = imports.first().filter(|_| !is_directive) {
                        let key = sort_key(first.kind, &first.name);
                        self.uses.push((TextRange::of(r#use), key));
                    }
                    self.imports.extend(imports);
                    continue;
                }
                Statement::Class(class) => &class.name,
                Statement::Interface(class) => &class.name,
                Statement::Trait(class) => &class.name,
                Statement::Enum(class) => &class.name,
                _ => continue,
            };
            self.declared.push(text(name.value));
        }
    }

    /// `name` を取り込んだときの、このファイルでの名前。
    pub fn alias(&self, kind: ImportKind, name: &str) -> Option<&str> {
        let mut imports = self.imports.iter();
        imports
            .find(|import| import.kind == kind && same(kind, &import.name, name))
            .map(|import| import.alias.as_str())
    }

    /// 完全な名前 `name` をここで書くときの名前と、要るなら `use` 文を足す編集。
    ///
    /// 短い名前が別のものを指していれば、別の名前を付けて取り込む。
    pub fn refer(&self, source: &str, kind: ImportKind, name: &str) -> (String, Option<Edit>) {
        if let Some(alias) = self.alias(kind, name) {
            return (alias.to_owned(), None);
        }
        let (namespace, short) = name.rsplit_once('\\').unwrap_or(("", name));
        let is_imported = |alias: &str| {
            let mut imports = self.imports.iter();
            imports.any(|import| import.kind == kind && same(kind, &import.alias, alias))
        };
        let is_here = namespace.eq_ignore_ascii_case(&self.namespace);
        if is_here && !is_imported(short) {
            return (short.to_owned(), None);
        }
        let is_taken = |alias: &str| {
            let is_declared = || self.declared.iter().any(|d| d.eq_ignore_ascii_case(alias));
            is_imported(alias) || (kind == ImportKind::Class && is_declared())
        };
        let mut alias = short.to_owned();
        if is_taken(short) {
            let vendor = name.split('\\').next().unwrap_or_default();
            alias = format!("{vendor}{short}");
            if namespace.is_empty() || is_taken(&alias) {
                alias = format!("Aliased{short}");
            }
        }
        let edit = (!is_taken(&alias)).then(|| self.import(source, kind, name, &alias));
        match edit.flatten() {
            Some(edit) => (alias, Some(edit)),
            // 書く場所か、使える名前がない。
            None => (format!("\\{name}"), None),
        }
    }

    /// `name` を `alias` として取り込んだものとする。`use` 文は [`Self::import_all`] で書く。
    pub(crate) fn assume(&mut self, kind: ImportKind, name: &str, alias: &str) {
        self.imports.push(Import {
            kind,
            alias: alias.to_owned(),
            name: name.to_owned(),
        });
    }

    /// `added`（種類・完全な名前・ここでの名前）の `use` 文をすべて足す編集。同じ位置のものは、書く順。
    pub(crate) fn import_all(
        &self,
        source: &str,
        mut added: Vec<(ImportKind, String, String)>,
    ) -> Vec<Edit> {
        added.sort_by_cached_key(|(kind, name, _)| sort_key(*kind, name));
        let added = added.iter();
        if self.has_uses() {
            return added
                .filter_map(|(kind, name, alias)| self.import(source, *kind, name, alias))
                .collect();
        }
        let lines: Vec<String> = added
            .map(|(kind, name, alias)| import_statement(*kind, name, alias))
            .collect();
        if lines.is_empty() {
            return Vec::new();
        }
        let lines = lines.join(newline(source));
        self.open(source, &lines).into_iter().collect()
    }

    /// 範囲が `gone` にある `use` 文を、ないものとする。
    pub fn forget_uses(&mut self, gone: &[TextRange]) {
        self.uses.retain(|(range, _)| !gone.contains(range));
    }

    pub fn has_uses(&self) -> bool {
        !self.uses.is_empty()
    }

    /// `use` 文を足す編集。
    pub fn import(&self, source: &str, kind: ImportKind, name: &str, alias: &str) -> Option<Edit> {
        let newline = newline(source);
        let written = import_statement(kind, name, alias);
        let key = sort_key(kind, name);
        let next = self.uses.iter().find(|(_, other)| *other > key);
        if let Some((next, _)) = next {
            let at = next.start as usize;
            let indent = indent(source, at);
            return Some(Edit::insert(at, format!("{written}{newline}{indent}")));
        }
        if let Some((last, _)) = self.uses.last() {
            let indent = indent(source, last.start as usize);
            let at = last.end as usize;
            return Some(Edit::insert(at, format!("{newline}{indent}{written}")));
        }
        self.open(source, &written)
    }

    /// `use` 文がないときに、ファイルか名前空間の始まりに `written` を書く編集。
    pub fn open(&self, source: &str, written: &str) -> Option<Edit> {
        let newline = newline(source);
        let at = self.anchor?;
        // 後ろとの間に、空行を 1 つ置く。
        let rest = source.get(at..)?;
        let blank = &rest[..rest.len() - rest.trim_start().len()];
        let missing = 2_usize.saturating_sub(blank.matches('\n').count());
        let after = newline.repeat(if rest.trim().is_empty() { 0 } else { missing });
        let text = format!("{newline}{newline}{written}{after}");
        Some(Edit::insert(at, text))
    }
}

pub(crate) fn import_statement(kind: ImportKind, name: &str, alias: &str) -> String {
    let keyword = match kind {
        ImportKind::Class => "",
        ImportKind::Function => "function ",
        ImportKind::Constant => "const ",
    };
    let short = name.rsplit('\\').next().unwrap_or(name);
    if alias == short {
        format!("use {keyword}{name};")
    } else {
        format!("use {keyword}{name} as {alias};")
    }
}

pub(crate) fn newline(source: &str) -> &'static str {
    if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// 並べる順。クラスを、関数と定数の前に置く。
fn sort_key(kind: ImportKind, name: &str) -> (bool, String) {
    (kind != ImportKind::Class, name.to_owned())
}

/// 同じ名前か。定数だけは、大文字と小文字を区別する。
fn same(kind: ImportKind, left: &str, right: &str) -> bool {
    if kind == ImportKind::Constant {
        left == right
    } else {
        left.eq_ignore_ascii_case(right)
    }
}

/// 名前空間の宣言の `;` か `{` の終わり。
fn body_start(namespace: &Namespace) -> usize {
    let end = match &namespace.body {
        NamespaceBody::Implicit(body) => body.terminator.span().end,
        NamespaceBody::BraceDelimited(block) => block.left_brace.end,
    };
    end.offset as usize
}

/// `at` のある行の、`at` までの空白。
pub(crate) fn indent(source: &str, at: usize) -> &str {
    let line = source[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let before = &source[line..at];
    &before[..before.len() - before.trim_start().len()]
}

/// 並べた名前 `items` から `stays` でないものを、区切りの `,` と一緒に除く範囲。残るものがなければ `None`。
pub(crate) fn without(items: &[TextRange], stays: &[bool]) -> Option<Vec<TextRange>> {
    let last = stays.iter().rposition(|stays| *stays)?;
    let mut gone: Vec<TextRange> = (0..last)
        .filter(|number| !stays[*number])
        .map(|number| TextRange {
            start: items[number].start,
            end: items[number + 1].start,
        })
        .collect();
    if let Some(end) = items.last().filter(|_| last + 1 < items.len()) {
        gone.push(TextRange {
            start: items[last].end,
            end: end.end,
        });
    }
    Some(gone)
}

/// 文を除くための範囲。文だけの行は行ごと除き、前後の空行が続くなら 1 つにする。
pub(crate) fn whole_lines(source: &str, statements: &[TextRange]) -> Vec<TextRange> {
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
