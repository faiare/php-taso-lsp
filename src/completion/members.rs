// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Bridge/TolerantParser/WorseReflection/WorseClassMemberCompletor.php @ 8244fb37

//! メンバーの候補。

use std::collections::HashSet;
use std::sync::Arc;

use super::{Item, ItemKind, closeness, starts_with, written};
use crate::framework::Framework;
use crate::index::{Index, Listed, MemberKind, Visibility};
use crate::infer::{Role, Symbol};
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
    let mut objects = Vec::new();
    collect(owner, &mut objects);
    let framework = Framework::of(index);
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (class, object) in objects {
        // `@method` より詳しいので、先に入れる。
        for (item, is_own) in ruled(&framework, (class, object), access, from, prefix) {
            if seen.insert((item.kind, item.label.clone())) {
                let rank = if is_own { Rank::Own } else { Rank::Ruled };
                found.push((rank, item));
            }
        }
        for member in index.members(class) {
            let item = item(&member, access);
            if !is_offered(&member, access)
                || !starts_with(&item.label, prefix)
                || !(access == Access::Trait || is_visible(index, &member, from))
                || !seen.insert((item.kind, item.label.clone()))
            {
                continue;
            }
            // 自分のクラスの宣言を先に、`__` で始まるものを後にする。
            let rank = if member.name.starts_with("__") {
                Rank::Magic
            } else if member.user.eq_ignore_ascii_case(class) {
                Rank::Own
            } else {
                Rank::Inherited
            };
            found.push((rank, item));
        }
        if access == Access::Class && starts_with("class", prefix) {
            let item = Item::new("class", ItemKind::Keyword);
            if seen.insert((item.kind, item.label.clone())) {
                found.push((Rank::Magic, item));
            }
        }
    }
    // 打ち始めたら、親のメンバーでも、残りの短いものを先にする。同じなら、近い宣言から順のまま。
    let is_typed = !prefix.trim_start_matches('$').is_empty();
    found.sort_by_key(|(rank, item)| {
        let length = if is_typed { item.label.len() } else { 0 };
        (closeness(&item.label, prefix), length, *rank)
    });
    found.into_iter().map(|(_, item)| item).collect()
}

/// クラス `class` のメンバーの名前のうち、文字列に `role` として書けるもの。
pub fn named(index: &Index, role: Role, class: &str, prefix: &str) -> Vec<Item> {
    let mut seen = HashSet::new();
    let names = Framework::of(index).offered(role, class).into_iter();
    let names = names.filter(|(name, _)| starts_with(name, prefix) && seen.insert(name.clone()));
    let items = names.map(|(name, r#type)| Item {
        detail: written(&r#type),
        ..Item::new(&name, ItemKind::Property)
    });
    let mut items: Vec<_> = items.collect();
    let length = |item: &Item| {
        if prefix.is_empty() {
            0
        } else {
            item.label.len()
        }
    };
    items.sort_by_key(|item| (closeness(&item.label, prefix), length(item)));
    items
}

/// メンバーの種類の順。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Own,
    Inherited,
    /// フレームワークが、ほかのクラスに渡すもの。
    Ruled,
    /// `__` で始まるメソッドと、`::class`。
    Magic,
}

/// フレームワークの規則でだけ分かるメンバーと、それが自分のクラスのものか。
fn ruled(
    framework: &Framework,
    (class, object): (&Arc<str>, &Type),
    access: Access,
    from: Option<&str>,
    prefix: &str,
) -> Vec<(Item, bool)> {
    if !matches!(access, Access::Object | Access::Class) {
        return Vec::new();
    }
    let wanted = |name: &str| starts_with(name, prefix);
    let through_instance = access == Access::Object;
    let methods = framework.methods((class, object), through_instance, from, &wanted);
    let methods = methods.into_iter().map(|(name, method)| {
        let found = method.found;
        let symbol = Symbol::Method {
            class: found.owner.name.clone(),
            name: found.member.name.clone(),
        };
        let item = Item {
            symbol: Some(symbol),
            supplied: method.supplied,
            ..Item::new(&name, ItemKind::Method)
        };
        (item, found.user.eq_ignore_ascii_case(class))
    });
    let mut items: Vec<_> = methods.collect();
    if through_instance {
        let properties = framework
            .properties((class, object), from, &wanted)
            .into_iter();
        items.extend(properties.map(|(name, property)| {
            // 指すのは関係やアクセサーのメソッドなので、代わりに型を添える。
            let item = Item {
                detail: written(&property.r#type),
                ..Item::new(&name, ItemKind::Property)
            };
            (item, true)
        }));
    }
    items
}

/// 値のクラスと、その型すべて。合併型は、どれかが分からなくても、分かるものを含める。
fn collect<'a>(owner: &'a Type, objects: &mut Vec<(&'a Arc<str>, &'a Type)>) {
    match owner {
        Type::Nullable(inner) => collect(inner, objects),
        Type::Union(types) | Type::Intersection(types) => {
            types.iter().for_each(|r#type| collect(r#type, objects));
        }
        other => objects.extend(other.class_name().map(|class| (class, other))),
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
    if member.kind == MemberKind::Property {
        return index.is_property_visible(member.user, member.name, from);
    }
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
