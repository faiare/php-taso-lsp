//! `php artisan schema:dump` の書き出した、データベースの構造。
//!
//! `mysqldump`・`pg_dump`・`sqlite3` の出力から、表の列と、済んでいるマイグレーションの名前だけを読む。

use std::path::Path;
use std::sync::Arc;

use foldhash::HashMap;

use super::schema::{ColumnKind, Columns};

#[derive(Debug, Default, PartialEq)]
pub struct Snapshot {
    pub tables: Vec<(Arc<str>, Arc<Columns>)>,
    /// 構造に含まれているので、もう適用しないもの。
    pub migrated: Vec<Arc<str>>,
}

/// `database/schema/mysql-schema.sql` など。
pub fn is_snapshot(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| name.ends_with("-schema.sql") || name.ends_with("-schema.dump"))
        && path
            .parent()
            .is_some_and(|parent| parent.ends_with("database/schema"))
}

/// `source` の構造。`pg_dump` のバイナリの形式などでは、何もないものになる。
pub fn read(source: &[u8]) -> Snapshot {
    let mut migrated = Vec::new();
    let mut tables = Vec::new();
    let mut tokens = Tokens {
        source: if source.starts_with(b"PGDMP") {
            b""
        } else {
            source
        },
        at: 0,
        has_escapes: is_mysql(source),
    };
    let mut statement = Vec::new();
    while let Some(token) = tokens.next() {
        if token != Token::Symbol(b';') {
            statement.push(token);
            continue;
        }
        if is_word(statement.first(), "copy") {
            for line in tokens.copied() {
                migrated.extend(line.split(|byte| *byte == b'\t').map(name));
            }
        } else if is_word(statement.first(), "insert") {
            // Laravel が足すのは、マイグレーションの表の中身だけ。
            migrated.extend(statement.iter().filter_map(|token| match token {
                Token::String(value) => Some(name(value)),
                _ => None,
            }));
        } else {
            tables.extend(table(&statement));
        }
        statement.clear();
    }
    Snapshot {
        tables: named(tables),
        migrated,
    }
}

/// `mysqldump` の出力か。始めに `/*!40103 SET … */` が並ぶ。ほかでは、文字列の中の `\` に意味はない。
fn is_mysql(source: &[u8]) -> bool {
    let tables = memchr::memmem::find(source, b"CREATE TABLE").unwrap_or(source.len());
    memchr::memmem::find(&source[..tables], b"/*!").is_some()
}

/// `public` でないスキーマの表は、スキーマを付けた名前で引く。ほかのスキーマに同じ名前の表がなければ、
/// 表の名前だけでも引ける。
fn named(tables: Vec<Table>) -> Vec<(Arc<str>, Arc<Columns>)> {
    let mut counts: HashMap<Arc<str>, usize> = HashMap::default();
    for table in &tables {
        *counts.entry(table.name.clone()).or_default() += 1;
    }
    let mut found = Vec::new();
    for table in tables {
        let columns = Arc::new(table.columns);
        if let Some(schema) = &table.schema {
            let qualified = format!("{schema}.{}", table.name);
            found.push((qualified.into(), columns.clone()));
        }
        if table.schema.is_none() || counts[&table.name] == 1 {
            found.push((table.name, columns));
        }
    }
    found
}

struct Table {
    /// `public` なら `None`。
    schema: Option<Arc<str>>,
    name: Arc<str>,
    columns: Columns,
}

fn name(bytes: &[u8]) -> Arc<str> {
    String::from_utf8_lossy(bytes).into()
}

/// `CREATE TABLE` の表。
fn table(statement: &[Token]) -> Option<Table> {
    let at = statement
        .iter()
        .position(|token| *token == Token::Symbol(b'('))?;
    let (head, body) = statement.split_at(at);
    let mut words = head.iter();
    if !is_word(words.next(), "create") {
        return None;
    }
    // `TEMPORARY` の表は、残らない。
    let kind = words.find(|word| !is_word(Some(word), "unlogged"));
    if !is_word(kind, "table") {
        return None;
    }
    let (Token::Word(table) | Token::Name(table)) = head.last()? else {
        return None;
    };
    let schema = match head {
        [
            ..,
            Token::Word(schema) | Token::Name(schema),
            Token::Symbol(b'.'),
            _,
        ] => Some(name(schema)).filter(|schema| **schema != *"public"),
        _ => None,
    };
    let mut columns = Columns::new();
    let mut depth = 0;
    let mut starts = false;
    for (at, token) in body.iter().enumerate() {
        match token {
            Token::Symbol(b'(') => {
                depth += 1;
                starts = depth == 1;
                continue;
            }
            Token::Symbol(b')') => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Token::Symbol(b',') if depth == 1 => {
                starts = true;
                continue;
            }
            _ if starts => columns.extend(column(&body[at..])),
            _ => {}
        }
        starts = false;
    }
    columns.shrink_to_fit();
    Some(Table {
        schema,
        name: name(table),
        columns,
    })
}

/// 列の宣言の始まり。制約なら `None`。
fn column(tokens: &[Token]) -> Option<(Arc<str>, ColumnKind)> {
    let (first, rest) = tokens.split_first()?;
    let column = match first {
        Token::Name(column) => column,
        // `pg_dump` は、予約語でない名前を引用符で囲まない（`key character varying(255)`）。
        Token::Word(word) => {
            let is_constraint = ["constraint", "check", "primary", "unique", "foreign"]
                .iter()
                .any(|known| is_word(Some(first), known));
            // `` KEY `name` (...) ``・`FULLTEXT KEY`・`EXCLUDE USING`
            let is_index = !matches!(rest.first(), Some(Token::Word(_)))
                || ["key", "index", "using"]
                    .iter()
                    .any(|known| is_word(rest.first(), known));
            if is_constraint || is_index {
                return None;
            }
            word
        }
        _ => return None,
    };
    let mut depth = 0;
    let declaration = rest.iter().take_while(|token| {
        match token {
            Token::Symbol(b'(') => depth += 1,
            Token::Symbol(b')') => depth -= 1,
            _ => {}
        }
        depth >= 0 && !(depth == 0 && **token == Token::Symbol(b','))
    });
    // PostgreSQL の配列 `integer[]` は、`{1,2}` という文字列になる。
    let is_array = { declaration }.any(|token| *token == Token::Symbol(b'['));
    let kind = match rest.first() {
        Some(Token::Word(word)) if !is_array => kind(&word.to_ascii_lowercase()),
        _ => ColumnKind::Unknown,
    };
    Some((name(column), kind))
}

fn kind(r#type: &[u8]) -> ColumnKind {
    match r#type {
        b"bigint" | b"int" | b"integer" | b"mediumint" | b"smallint" | b"tinyint" => {
            ColumnKind::Integer
        }
        b"boolean" => ColumnKind::Boolean,
        b"varchar" | b"character" | b"char" | b"text" | b"tinytext" | b"mediumtext"
        | b"longtext" | b"enum" | b"json" | b"jsonb" | b"uuid" | b"inet" | b"macaddr" | b"date"
        | b"datetime" | b"timestamp" | b"time" => ColumnKind::String,
        b"float" | b"double" | b"real" => ColumnKind::Float,
        _ => ColumnKind::Unknown,
    }
}

fn is_word(token: Option<&Token>, expected: &str) -> bool {
    matches!(token, Some(Token::Word(word)) if word.eq_ignore_ascii_case(expected.as_bytes()))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Word(&'a [u8]),
    /// `` ` `` か `"` で囲んだ名前。
    Name(&'a [u8]),
    String(&'a [u8]),
    Symbol(u8),
}

struct Tokens<'a> {
    source: &'a [u8],
    at: usize,
    has_escapes: bool,
}

impl<'a> Tokens<'a> {
    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let rest = &self.source[self.at..];
            let first = *rest.first()?;
            if first.is_ascii_whitespace() {
                self.at += 1;
            } else if rest.starts_with(b"--") {
                self.at += end_of(rest, b"\n");
            } else if rest.starts_with(b"/*") {
                self.at += end_of(rest, b"*/");
            } else {
                return Some(self.token(rest, first));
            }
        }
    }

    fn token(&mut self, rest: &'a [u8], first: u8) -> Token<'a> {
        match first {
            b'\'' | b'"' | b'`' => {
                let content = self.quoted(rest, first);
                match first {
                    b'\'' => Token::String(content),
                    _ => Token::Name(content),
                }
            }
            // `$$ ... $$` は、関数の中身。
            b'$' if rest.starts_with(b"$$") => {
                self.at += 2 + end_of(&rest[2..], b"$$");
                Token::Symbol(b'$')
            }
            _ if is_part(first) => {
                let length = rest.iter().take_while(|byte| is_part(**byte)).count();
                self.at += length;
                Token::Word(&rest[..length])
            }
            _ => {
                self.at += 1;
                Token::Symbol(first)
            }
        }
    }

    /// 中身を返し、閉じる引用符の後まで進む。重ねた引用符は、そのまま残す。
    fn quoted(&mut self, rest: &'a [u8], quote: u8) -> &'a [u8] {
        let mut end = 1;
        while let Some(byte) = rest.get(end) {
            if *byte == b'\\' && self.has_escapes && quote == b'\'' {
                end += 1;
            } else if *byte == quote {
                if rest.get(end + 1) != Some(&quote) {
                    break;
                }
                end += 1;
            }
            end += 1;
        }
        let end = end.min(rest.len());
        self.at = (self.at + end + 1).min(self.source.len());
        &rest[1..end]
    }

    /// `COPY ... FROM stdin;` の後の、`\.` までの行。
    fn copied(&mut self) -> Vec<&'a [u8]> {
        let rest = &self.source[self.at..];
        let length = end_of(rest, b"\n\\.");
        self.at += length;
        let lines = rest[..length].split(|byte| *byte == b'\n');
        lines.filter(|line| line.contains(&b'\t')).collect()
    }
}

fn is_part(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

/// `mark` の終わり。なければ、全体の終わり。
fn end_of(source: &[u8], mark: &[u8]) -> usize {
    memchr::memmem::find(source, mark).map_or(source.len(), |at| at + mark.len())
}
