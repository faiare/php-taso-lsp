// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Bridge/TolerantParser/WorseReflection/WorseClassMemberCompletor.php @ 8244fb37

//! メンバーの候補。

use std::collections::HashSet;
use std::sync::Arc;

use super::{Item, ItemKind, starts_with};
use crate::index::{Index, Listed, MemberKind, Visibility};
use crate::infer::Symbol;
use crate::types::Type;

/// メンバーの書き方。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// `->`。
    Object,
    /// `::`。
    Class,
    /// `parent::`。静的でないメソッドも呼べる。
    Parent,
    /// トレイトの `use A { A::`。メソッドを、使えるかによらず書ける。
    Trait,
    /// `::$`。
    StaticProperty,
}

/// `owner` のメンバーのうち、クラス `from` の中（外なら `None`）から使えるもの。
pub fn members(
    index: &Index,
    owner: &Type,
    access: Access,
    from: Option<&str>,
    prefix: &str,
) -> Vec<Item> {
    let mut classes = Vec::new();
    collect(owner, &mut classes);
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for class in classes {
        for member in index.members(&class) {
            let item = item(&member, access);
            if !is_offered(&member, access)
                || !starts_with(&item.label, prefix)
                || !(access == Access::Trait || is_visible(index, &member, from))
                || !seen.insert((item.kind, item.label.clone()))
            {
                continue;
            }
            // 自分のクラスの宣言を先に、`__` で始まるものを後にする。
            let is_own = member.user.eq_ignore_ascii_case(&class);
            let key = (member.name.starts_with("__"), !is_own);
            found.push((key, item));
        }
        if access == Access::Class && starts_with("class", prefix) {
            let item = Item::new("class", ItemKind::Keyword);
            if seen.insert((item.kind, item.label.clone())) {
                found.push(((true, true), item));
            }
        }
    }
    found.sort_by_key(|(key, _)| *key);
    found.into_iter().map(|(_, item)| item).collect()
}

/// 値のクラスすべて。合併型は、どれかが分からなくても、分かるものを含める。
fn collect(owner: &Type, classes: &mut Vec<Arc<str>>) {
    match owner {
        Type::Nullable(inner) => collect(inner, classes),
        Type::Union(types) | Type::Intersection(types) => {
            types.iter().for_each(|r#type| collect(r#type, classes));
        }
        other => classes.extend(other.class_name().cloned()),
    }
}

fn is_offered(member: &Listed, access: Access) -> bool {
    let is_constructor = member.name.eq_ignore_ascii_case("__construct");
    match (member.kind, access) {
        (MemberKind::Method, Access::Object) => !is_constructor,
        (MemberKind::Method, Access::Class) => member.is_static && !is_constructor,
        (MemberKind::Method, Access::Parent | Access::Trait) => true,
        (MemberKind::Property, Access::Object) => !member.is_static,
        (MemberKind::Property, Access::Trait) => false,
        (MemberKind::Property, _) => member.is_static,
        (MemberKind::Constant | MemberKind::Case, Access::Class | Access::Parent) => true,
        _ => false,
    }
}

fn is_visible(index: &Index, member: &Listed, from: Option<&str>) -> bool {
    match (member.visibility, from) {
        (Visibility::Public, _) => true,
        (_, None) => false,
        (Visibility::Private, Some(from)) => member.user.eq_ignore_ascii_case(from),
        (Visibility::Protected, Some(from)) => {
            index.is_subclass(from, member.user) || index.is_subclass(member.user, from)
        }
    }
}

fn item(member: &Listed, access: Access) -> Item {
    let (class, name) = (member.user.clone(), member.name.clone());
    let (kind, symbol) = match member.kind {
        MemberKind::Method => (ItemKind::Method, Symbol::Method { class, name }),
        MemberKind::Property => (ItemKind::Property, Symbol::Property { class, name }),
        MemberKind::Constant => (ItemKind::Constant, Symbol::Constant { class, name }),
        MemberKind::Case => (ItemKind::EnumCase, Symbol::Constant { class, name }),
    };
    let sigil = match member.kind {
        MemberKind::Property if access != Access::Object => "$",
        _ => "",
    };
    Item {
        symbol: Some(symbol),
        ..Item::new(&format!("{sigil}{}", member.name), kind)
    }
}
