//! 名前空間と `use` による名前の解決。

use foldhash::HashMap;

use serde::{Deserialize, Serialize};

use mago_syntax::cst::{
    DirectVariable, Identifier, LiteralString, Namespace, NamespaceBody, Statement, Use, UseItem,
    UseItems, UseType,
};

use crate::parse::TextRange;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NameScope {
    namespace: String,
    classes: HashMap<String, String>,
    functions: HashMap<String, String>,
    constants: HashMap<String, String>,
}

impl NameScope {
    #[must_use]
    pub fn new(namespace: String) -> Self {
        Self {
            namespace,
            ..Self::default()
        }
    }

    /// 名前空間の中の、`use` の前の状態。
    #[must_use]
    pub fn of(namespace: &Namespace) -> Self {
        Self::new(namespace.name.as_ref().map(written).unwrap_or_default())
    }

    pub fn import(&mut self, r#use: &Use) {
        for Import { kind, alias, name } in imports(r#use) {
            match kind {
                ImportKind::Class => self.classes.insert(alias.to_lowercase(), name),
                ImportKind::Function => self.functions.insert(alias.to_lowercase(), name),
                // 定数の名前は、大文字と小文字を区別する。
                ImportKind::Constant => self.constants.insert(alias, name),
            };
        }
    }

    /// クラスの完全な名前（先頭の `\` は付けない）。
    #[must_use]
    pub fn class(&self, name: &Identifier) -> String {
        let written = written(name);
        if matches!(name, Identifier::FullyQualified(_)) {
            return written;
        }
        self.imported(&written)
    }

    /// docblock に書かれたクラスの完全な名前。
    #[must_use]
    pub fn documented_class(&self, written: &str) -> String {
        match written.strip_prefix('\\') {
            Some(name) => name.to_owned(),
            None => self.imported(written),
        }
    }

    /// docblock に書かれた関数の完全な名前の候補。先のものから探す。
    #[must_use]
    pub fn documented_function(&self, written: &str) -> Vec<String> {
        if written.contains('\\') {
            return vec![self.documented_class(written)];
        }
        match self.functions.get(&written.to_lowercase()) {
            Some(import) => vec![import.clone()],
            None => vec![self.qualify(written), written.to_owned()],
        }
    }

    /// 先頭に `\` のない名前を解決する。
    fn imported(&self, written: &str) -> String {
        if let Some(rest) = strip_relative(written) {
            return self.qualify(rest);
        }
        let (first, rest) = match written.split_once('\\') {
            Some((first, rest)) => (first, Some(rest)),
            None => (written, None),
        };
        match (self.classes.get(&first.to_lowercase()), rest) {
            (Some(import), Some(rest)) => format!("{import}\\{rest}"),
            (Some(import), None) => import.clone(),
            (None, _) => self.qualify(written),
        }
    }

    /// 関数の完全な名前の候補。先のものから探す。
    #[must_use]
    pub fn function(&self, name: &Identifier) -> Vec<String> {
        self.candidates(name, |name| self.functions.get(&name.to_lowercase()))
    }

    /// 定数の完全な名前の候補。先のものから探す。
    #[must_use]
    pub fn constant(&self, name: &Identifier) -> Vec<String> {
        self.candidates(name, |name| self.constants.get(name))
    }

    fn candidates<'a>(
        &self,
        name: &Identifier,
        import: impl Fn(&str) -> Option<&'a String>,
    ) -> Vec<String> {
        let written = written(name);
        match name {
            Identifier::FullyQualified(_) => vec![written],
            Identifier::Qualified(_) => vec![self.class(name)],
            Identifier::Local(_) => match import(&written) {
                Some(import) => vec![import.clone()],
                None => vec![self.qualify(&written), written],
            },
        }
    }

    /// この名前空間で宣言した名前の、完全な名前。
    #[must_use]
    pub fn qualify(&self, name: &str) -> String {
        if self.namespace.is_empty() {
            name.to_owned()
        } else {
            format!("{}\\{name}", self.namespace)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImportKind {
    Class,
    Function,
    Constant,
}

/// `use` で取り込んだ名前 1 つ。
#[derive(Clone, Debug)]
pub struct Import {
    pub kind: ImportKind,
    /// このファイルでの名前。
    pub alias: String,
    /// 完全な名前。
    pub name: String,
}

/// `use` 文で取り込む名前すべて。
#[must_use]
pub fn imports(r#use: &Use) -> Vec<Import> {
    match &r#use.items {
        UseItems::Sequence(list) => {
            let items = list.items.iter();
            items.map(|item| import(None, None, item)).collect()
        }
        UseItems::TypedSequence(list) => {
            let items = list.items.iter();
            items
                .map(|item| import(Some(&list.r#type), None, item))
                .collect()
        }
        UseItems::TypedList(list) => {
            let items = list.items.iter();
            items
                .map(|item| import(Some(&list.r#type), Some(&list.namespace), item))
                .collect()
        }
        UseItems::MixedList(list) => {
            let items = list.items.iter();
            items
                .map(|item| import(item.r#type.as_ref(), Some(&list.namespace), &item.item))
                .collect()
        }
    }
}

fn import(kind: Option<&UseType>, prefix: Option<&Identifier>, item: &UseItem) -> Import {
    let mut name = written(&item.name);
    if let Some(prefix) = prefix {
        name = format!("{}\\{name}", written(prefix));
    }
    let alias = match &item.alias {
        Some(alias) => text(alias.identifier.value),
        None => name.rsplit('\\').next().unwrap_or(&name).to_owned(),
    };
    let kind = match kind {
        None => ImportKind::Class,
        Some(UseType::Function(_)) => ImportKind::Function,
        Some(UseType::Const(_)) => ImportKind::Constant,
    };
    Import { kind, alias, name }
}

fn strip_relative(name: &str) -> Option<&str> {
    const PREFIX: &str = "namespace\\";
    name.get(..PREFIX.len())
        .filter(|start| start.eq_ignore_ascii_case(PREFIX))
        .and_then(|_| name.get(PREFIX.len()..))
}

pub(crate) fn namespace_body<'a>(namespace: &'a Namespace<'a>) -> &'a [Statement<'a>] {
    match &namespace.body {
        NamespaceBody::Implicit(body) => body.statements.as_slice(),
        NamespaceBody::BraceDelimited(block) => block.statements.as_slice(),
    }
}

/// 変数の名前（`$` は付けない）。
pub(crate) fn variable_name(variable: &DirectVariable) -> String {
    text(variable.name.strip_prefix(b"$").unwrap_or(variable.name))
}

/// 文字列の中身と、その始まる位置。`\` などで綴りが値と違うものは除く。
pub(crate) fn string_content(string: &LiteralString) -> Option<(String, usize)> {
    let raw = string.raw.get(1..string.raw.len().checked_sub(1)?)?;
    let start = TextRange::of(string).start as usize + 1;
    (string.value? == raw).then(|| (text(raw), start))
}

pub(crate) fn text(bytes: &[u8]) -> String {
    // ほとんどは正しい UTF-8 なので、まとめて確かめる方が速い。
    match str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// 書かれたとおりの名前（先頭の `\` は除く）。
#[must_use]
pub fn written(name: &Identifier) -> String {
    let value = match name {
        Identifier::Local(name) => name.value,
        Identifier::Qualified(name) => name.value,
        Identifier::FullyQualified(name) => name.value,
    };
    text(value.strip_prefix(b"\\").unwrap_or(value))
}
