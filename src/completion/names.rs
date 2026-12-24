// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Core/Completor/NameSearcherCompletor.php @ 8244fb37

//! クラス・関数・定数の名前の候補。

use std::cmp::Ordering;
use std::collections::HashSet;

use super::place::{ClassUse, What, place};
use super::{Item, ItemKind, closeness, starts_with};
use crate::header::Header;
use crate::index::{Class, ClassKind, Index};
use crate::infer::Symbol;
use crate::names::ImportKind;
use crate::parse::{Syntax, TextRange};

/// 名前の候補の最大の数。超えたら、打つたびに尋ね直してもらう。
const LIMIT: usize = 100;

/// 探す名前。
#[derive(Clone, Copy)]
pub enum Wanted {
    /// クラスだけ。
    Class(ClassUse),
    Function,
    Constant,
    /// 式の始まりに書けるものすべて。
    Value,
}

impl Wanted {
    pub fn import(kind: ImportKind) -> Self {
        match kind {
            ImportKind::Class => Self::Class(ClassUse::Any),
            ImportKind::Function => Self::Function,
            ImportKind::Constant => Self::Constant,
        }
    }
}

/// 名前の、並べる順。小さいものほど先に出す。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Nearness {
    Keyword,
    /// `use` で取り込んだものと、このファイルで宣言したもの。
    Imported,
    SameNamespace,
    /// 名前空間の先頭が同じ。
    SameRoot,
    Other,
}

#[derive(Clone, Copy)]
enum Found<'a> {
    Keyword,
    Class(&'a Class),
    Function,
    Constant,
}

struct Candidate<'a> {
    /// 打つ名前。取り込んでいれば、このファイルでの名前。
    label: &'a str,
    /// 完全な名前。
    name: &'a str,
    found: Found<'a>,
    nearness: Nearness,
}

impl Candidate<'_> {
    fn order(&self, prefix: &str) -> impl Ord {
        let closeness = closeness(self.label, prefix);
        (closeness, self.nearness, self.label.len())
    }

    fn compare(&self, other: &Self, prefix: &str) -> Ordering {
        let order = self.order(prefix).cmp(&other.order(prefix));
        let order = order.then_with(|| self.label.cmp(other.label));
        order.then_with(|| self.name.cmp(other.name))
    }
}

/// 候補と、上限で切ったか。
pub type Names = (Vec<Item>, bool);

/// 名前空間を書いていない `prefix` で始まる名前と、`keywords`。
///
/// `absolute` は、`use` の後のように、いつも完全な名前を書く場所か。
pub fn names(
    index: &Index,
    source: &str,
    header: &Header,
    wanted: Wanted,
    prefix: &str,
    keywords: &[&'static str],
    absolute: bool,
) -> Names {
    let mut found: Vec<Candidate> = Vec::new();
    let mut add = |label, name, found_, nearness| {
        if starts_with(label, prefix) {
            found.push(Candidate {
                label,
                name,
                found: found_,
                nearness,
            });
        }
    };
    for keyword in keywords {
        add(keyword, keyword, Found::Keyword, Nearness::Keyword);
    }
    each(index, wanted, &mut |name, kind, found| {
        let short = name.rsplit('\\').next().unwrap_or(name);
        if !absolute && let Some(alias) = header.alias(kind, name) {
            add(alias, name, found, Nearness::Imported);
        } else if starts_with(short, prefix) {
            add(short, name, found, nearness(header, name));
        }
    });
    found.sort_unstable_by(|a, b| a.compare(b, prefix));

    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for candidate in found {
        let kind = match candidate.found {
            Found::Keyword => {
                items.push(Item::new(candidate.label, ItemKind::Keyword));
                continue;
            }
            Found::Class(class) if !fits(index, class, wanted) => continue,
            Found::Class(_) => ImportKind::Class,
            Found::Function => ImportKind::Function,
            Found::Constant => ImportKind::Constant,
        };
        if !seen.insert((kind, candidate.name.to_ascii_lowercase())) {
            continue;
        }
        if seen.len() > LIMIT {
            return (items, true);
        }
        let (text, import) = if absolute {
            (candidate.name.to_owned(), None)
        } else {
            refer(index, source, header, kind, candidate.name)
        };
        let is_qualified = candidate.name.contains('\\');
        items.push(Item {
            detail: is_qualified.then(|| candidate.name.to_owned()),
            text,
            import,
            ..named(candidate.label, candidate.name, candidate.found)
        });
    }
    (items, false)
}

/// 完全な名前 `name` の、`header` のある所からの近さ。
fn nearness(header: &Header, name: &str) -> Nearness {
    let namespace = name
        .rsplit_once('\\')
        .map_or("", |(namespace, _)| namespace);
    let root = |name: &str| name.split('\\').next().map(str::to_ascii_lowercase);
    if namespace.eq_ignore_ascii_case(&header.namespace) {
        Nearness::SameNamespace
    } else if !namespace.is_empty() && root(namespace) == root(&header.namespace) {
        Nearness::SameRoot
    } else {
        Nearness::Other
    }
}

/// 短い名前が、`source` の `range` に書かれた名前と同じで、そこに書けるものの完全な名前。近いものから並べる。
pub(crate) fn importable<'a>(
    index: &'a Index,
    source: &str,
    header: &Header,
    kind: ImportKind,
    range: TextRange,
) -> Vec<&'a str> {
    let written = &source[range.start as usize..range.end as usize];
    let wanted = match kind {
        ImportKind::Class => {
            let place = place(Syntax::Php, source.as_bytes(), range.start as usize);
            Wanted::Class(match place.what {
                What::Class(r#use, _) => r#use,
                _ => ClassUse::Any,
            })
        }
        ImportKind::Function => Wanted::Function,
        ImportKind::Constant => Wanted::Constant,
    };
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    each(index, wanted, &mut |name, _, candidate| {
        let short = name.rsplit('\\').next().unwrap_or(name);
        let is_same = match kind {
            ImportKind::Constant => short == written,
            ImportKind::Class | ImportKind::Function => short.eq_ignore_ascii_case(written),
        };
        let is_usable = match candidate {
            Found::Class(class) => is_same && fits(index, class, wanted),
            _ => is_same,
        };
        if is_usable && seen.insert(name.to_ascii_lowercase()) {
            found.push((short != written, nearness(header, name), name));
        }
    });
    found.sort_unstable();
    found.into_iter().map(|(_, _, name)| name).collect()
}

/// 名前空間 `namespace`（空なら最も外側）のすぐ中の、`prefix` で始まる名前と名前空間。
pub fn children(index: &Index, wanted: Wanted, namespace: &str, prefix: &str) -> Names {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    each(index, wanted, &mut |name, _, kind| {
        let rest = if namespace.is_empty() {
            name
        } else {
            let inner = name
                .split_at_checked(namespace.len())
                .filter(|(outer, _)| outer.eq_ignore_ascii_case(namespace))
                .and_then(|(_, rest)| rest.strip_prefix('\\'));
            let Some(rest) = inner else { return };
            rest
        };
        if !starts_with(rest, prefix) {
            return;
        }
        let item = match rest.split_once('\\') {
            Some((inner, _)) => Item::new(inner, ItemKind::Namespace),
            None if matches!(kind, Found::Class(class) if !fits(index, class, wanted)) => return,
            None => Item {
                detail: Some(name.to_owned()),
                ..named(rest, name, kind)
            },
        };
        if seen.insert((item.kind, item.label.to_ascii_lowercase())) {
            found.push(item);
        }
    });
    found.sort_by_cached_key(|item| {
        let is_exact = item.label.starts_with(prefix);
        (!is_exact, item.label.len(), item.label.clone())
    });
    let is_incomplete = found.len() > LIMIT;
    found.truncate(LIMIT);
    (found, is_incomplete)
}

fn each<'a>(
    index: &'a Index,
    wanted: Wanted,
    found: &mut dyn FnMut(&'a str, ImportKind, Found<'a>),
) {
    if matches!(wanted, Wanted::Class(_) | Wanted::Value) {
        for class in index.all_classes() {
            found(&class.name, ImportKind::Class, Found::Class(class));
        }
    }
    if matches!(wanted, Wanted::Function | Wanted::Value) {
        for function in index.all_functions() {
            found(&function.name, ImportKind::Function, Found::Function);
        }
    }
    if matches!(wanted, Wanted::Constant | Wanted::Value) {
        for constant in index.all_constants() {
            found(&constant.name, ImportKind::Constant, Found::Constant);
        }
    }
}

fn named(label: &str, name: &str, found: Found) -> Item {
    let (kind, symbol) = match found {
        Found::Keyword => return Item::new(label, ItemKind::Keyword),
        Found::Class(class) => {
            let kind = match class.kind {
                ClassKind::Class => ItemKind::Class,
                ClassKind::Interface => ItemKind::Interface,
                ClassKind::Trait => ItemKind::Trait,
                ClassKind::Enum => ItemKind::Enum,
            };
            (kind, Symbol::Class(name.into()))
        }
        Found::Function => (ItemKind::Function, Symbol::Function(name.into())),
        Found::Constant => (ItemKind::Constant, Symbol::GlobalConstant(name.into())),
    };
    Item {
        symbol: Some(symbol),
        ..Item::new(label, kind)
    }
}

/// `name` をここで書くときの名前と、要るなら `use` 文を足す編集。
pub(crate) fn refer(
    index: &Index,
    source: &str,
    header: &Header,
    kind: ImportKind,
    name: &str,
) -> (String, Option<super::Edit>) {
    let is_global = kind != ImportKind::Class && !name.contains('\\');
    if !is_global {
        return header.refer(source, kind, name);
    }
    // 大域の関数と定数は、取り込まなくても使える。同じ名前が別のものを指すときだけ、`\` を付ける。
    let here = header.names.qualify(name);
    let is_hidden = !header.namespace.is_empty()
        && match kind {
            ImportKind::Function => index.function(&here).is_some(),
            _ => index.constants(&here).next().is_some(),
        };
    let mut imports = header.imports.iter();
    let is_imported = imports.any(|i| i.kind == kind && i.alias == name && i.name != name);
    let sigil = if is_hidden || is_imported { "\\" } else { "" };
    (format!("{sigil}{name}"), None)
}

/// `class` を、その使い方で書けるか。
fn fits(index: &Index, class: &Class, wanted: Wanted) -> bool {
    let Wanted::Class(r#use) = wanted else {
        return true;
    };
    match r#use {
        ClassUse::New => class.kind == ClassKind::Class && !class.r#abstract,
        ClassUse::Extends => class.kind == ClassKind::Class && !class.r#final,
        ClassUse::Implements => class.kind == ClassKind::Interface,
        ClassUse::Trait => class.kind == ClassKind::Trait,
        ClassUse::Catch => index.is_subclass(&class.name, "Throwable"),
        ClassUse::Attribute(target) => class.attribute.is_some_and(|on| on & target != 0),
        ClassUse::Instanceof | ClassUse::Type => class.kind != ClassKind::Trait,
        ClassUse::Any => true,
    }
}
