//! 継承をたどるメンバーの検索。

use std::collections::HashSet;
use std::sync::Arc;

use super::{Class, ClassKind, Constant, Function, Index, Property};

/// 見つかったメンバー。
#[derive(Debug)]
pub struct Found<'a, T> {
    /// 宣言しているクラス（トレイトのメンバーではトレイト）。
    pub owner: &'a Class,
    /// `self` の指すクラス。トレイトのメンバーでは、トレイトを使うクラス。
    pub user: &'a Arc<str>,
    pub member: &'a T,
}

impl Index {
    #[must_use]
    pub fn method(&self, class: &str, name: &str) -> Option<Found<'_, Function>> {
        let class = self.class(class)?;
        self.method_from(class, &class.name, name, &mut HashSet::new())
    }

    #[must_use]
    pub fn property(&self, class: &str, name: &str) -> Option<Found<'_, Property>> {
        self.member(class, |class| {
            class.properties.iter().find(|p| *p.name == *name)
        })
    }

    #[must_use]
    pub fn constant(&self, class: &str, name: &str) -> Option<Found<'_, Constant>> {
        self.member(class, |class| {
            class.constants.iter().find(|c| *c.name == *name)
        })
    }

    /// ほかのメンバーと同じ順に探し、トレイトの `insteadof` と `as` に従う。
    fn method_from<'a>(
        &'a self,
        class: &'a Class,
        user: &'a Arc<str>,
        name: &str,
        seen: &mut HashSet<(&'a str, String)>,
    ) -> Option<Found<'a, Function>> {
        if !seen.insert((&class.name, name.to_ascii_lowercase())) {
            return None;
        }
        let same = |other: &str| other.eq_ignore_ascii_case(name);
        if let Some(member) = class.methods.iter().find(|m| same(&m.name)) {
            return Some(Found {
                owner: class,
                user,
                member,
            });
        }
        for alias in class.aliases.iter().filter(|alias| same(&alias.alias)) {
            let traits = match &alias.r#trait {
                Some(name) => std::slice::from_ref(name),
                None => &class.traits,
            };
            for used in traits.iter().filter_map(|name| self.class(name)) {
                if let Some(found) = self.method_from(used, user, &alias.method, seen) {
                    return Some(found);
                }
            }
        }
        let excluded = |used: &str| {
            let mut excluded = class.excluded.iter();
            excluded.any(|(r#trait, method)| r#trait.eq_ignore_ascii_case(used) && same(method))
        };
        let traits = class.traits.iter().filter(|used| !excluded(used));
        let ancestors = traits.chain(&class.parents).chain(&class.interfaces);
        ancestors
            .filter_map(|name| self.class(name))
            .find_map(|ancestor| self.method_from(ancestor, user_of(ancestor, user), name, seen))
    }

    /// 自身・トレイト・親・インターフェースの順に探す。
    fn member<'a, T>(
        &'a self,
        class: &str,
        find: impl Fn(&'a Class) -> Option<&'a T>,
    ) -> Option<Found<'a, T>> {
        let class = self.class(class)?;
        self.search(class, &class.name, &find, &mut HashSet::new())
    }

    fn search<'a, T>(
        &'a self,
        class: &'a Class,
        user: &'a Arc<str>,
        find: &impl Fn(&'a Class) -> Option<&'a T>,
        // 自分自身を継承する書きかけのコードで止まらないように、見たクラスを覚える。
        seen: &mut HashSet<&'a str>,
    ) -> Option<Found<'a, T>> {
        if !seen.insert(&class.name) {
            return None;
        }
        if let Some(member) = find(class) {
            return Some(Found {
                owner: class,
                user,
                member,
            });
        }
        let ancestors = class
            .traits
            .iter()
            .chain(&class.parents)
            .chain(&class.interfaces);
        ancestors
            .filter_map(|name| self.class(name))
            .find_map(|ancestor| self.search(ancestor, user_of(ancestor, user), find, seen))
    }
}

/// `ancestor` のメンバーの中の `self` が指すクラス。
fn user_of<'a>(ancestor: &'a Class, user: &'a Arc<str>) -> &'a Arc<str> {
    if ancestor.kind == ClassKind::Trait {
        user
    } else {
        &ancestor.name
    }
}
