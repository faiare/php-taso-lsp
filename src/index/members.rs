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
        self.member(class, |class| {
            class
                .methods
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(name))
        })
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
            .find_map(|ancestor| {
                let user = if ancestor.kind == ClassKind::Trait {
                    user
                } else {
                    &ancestor.name
                };
                self.search(ancestor, user, find, seen)
            })
    }
}
