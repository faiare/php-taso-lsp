// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/ClassHierarchyResolver.php @ 8244fb37

//! 継承をたどるメンバーの検索。

use std::collections::HashSet;
use std::sync::Arc;

use super::narrow::{can_be_narrowed, is_vague, narrow};
use super::{Class, ClassDocs, ClassKind, Constant, Function, Index, Property};
use crate::parse::TextRange;
use crate::types::Type;

/// 見つかったメンバー。
#[derive(Debug)]
pub struct Found<'a, T> {
    /// 宣言しているクラス（トレイトのメンバーではトレイト）。
    pub owner: &'a Class,
    /// メンバーの中の `self` が指すクラス。トレイトのメンバーでは、トレイトを使うクラス。
    pub user: &'a Arc<str>,
    pub member: &'a T,
    /// `@method` か `@property` にしかなければ `false`。どこで実際に宣言しているかは分からない。
    pub is_declared: bool,
    /// メンバーの型か、戻り値の型。`self` は解決してあり、`static` は残っている。
    pub r#type: Type,
}

impl<'a, T> Found<'a, T> {
    fn new(owner: &'a Class, user: &'a Arc<str>, member: &'a T, declared: &Type) -> Self {
        Self {
            owner,
            user,
            member,
            is_declared: true,
            r#type: declared.bind(&Type::class(user), &Type::Static),
        }
    }
}

/// 型を持ち、`@method` か `@property` でも宣言できるメンバー。
trait Member: Sized {
    /// 実際の宣言を探す。
    fn find<'a>(index: &'a Index, class: &'a Class, name: &str) -> Option<Found<'a, Self>>;
    fn documented(docs: &ClassDocs) -> &[Self];
    fn is_named(&self, name: &str) -> bool;
    fn declared_type(&self) -> &Type;
}

impl Member for Function {
    fn find<'a>(index: &'a Index, class: &'a Class, name: &str) -> Option<Found<'a, Self>> {
        index.method_from(class, &class.name, name, &mut HashSet::new())
    }

    fn documented(docs: &ClassDocs) -> &[Self] {
        &docs.methods
    }

    fn is_named(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }

    fn declared_type(&self) -> &Type {
        &self.returned
    }
}

impl Member for Property {
    fn find<'a>(index: &'a Index, class: &'a Class, name: &str) -> Option<Found<'a, Self>> {
        index.lineage(class).find_map(|(owner, user)| {
            let property = owner.properties.iter().find(|p| p.is_named(name))?;
            Some(Found::new(owner, user, property, &property.r#type))
        })
    }

    fn documented(docs: &ClassDocs) -> &[Self] {
        &docs.properties
    }

    fn is_named(&self, name: &str) -> bool {
        *self.name == *name
    }

    fn declared_type(&self) -> &Type {
        &self.r#type
    }
}

impl Index {
    #[must_use]
    pub fn method(&self, class: &str, name: &str) -> Option<Found<'_, Function>> {
        let mut found = self.member::<Function>(self.class(class)?, name, &mut Vec::new())?;
        let docs = found.member.documented.as_ref();
        if let Some(declared) = docs.and_then(|docs| docs.declared.as_ref()) {
            // docblock が、宣言したクラスの親を書いていれば、宣言の方が詳しい。
            let fits = |documented: &str, declared: &str| !self.is_subclass(declared, documented);
            let owner = Type::class(&found.owner.name);
            let declared = declared.bind(&owner, &Type::Static);
            found.r#type = narrow(&declared, &found.r#type, &fits).unwrap_or(declared);
        } else if !docs.is_some_and(|docs| docs.returns)
            && can_be_narrowed(&found.r#type)
            && let Some(inherited) = self.inherited_return(found.owner, &found.member.name)
            && let Some(narrowed) = self.narrow_inherited(&found.r#type, &inherited)
        {
            found.r#type = narrowed;
        }
        Some(found)
    }

    #[must_use]
    pub fn property(&self, class: &str, name: &str) -> Option<Found<'_, Property>> {
        self.member(self.class(class)?, name, &mut Vec::new())
    }

    #[must_use]
    pub fn constant(&self, class: &str, name: &str) -> Option<Found<'_, Constant>> {
        self.lineage(self.class(class)?).find_map(|(owner, user)| {
            let constant = owner.constants.iter().find(|c| *c.name == *name)?;
            Some(Found::new(owner, user, constant, &constant.r#type))
        })
    }

    /// `class` で `range` の場所に宣言したメソッド。
    ///
    /// 同じ名前のクラスがほかのファイルにあっても、取り違えない。
    #[must_use]
    pub fn method_at(&self, class: &str, range: TextRange) -> Option<(&Class, &Function)> {
        self.classes(class).find_map(|(_, class)| {
            let method = class.methods.iter().find(|m| m.range == range)?;
            Some((class, method))
        })
    }

    /// `class` で宣言した `method` の引数の型。`self` は `class` のもの。
    ///
    /// `@param` がなければ、親かインターフェースの同じメソッドのものを使う。
    #[must_use]
    pub fn parameter_types(&self, class: &Class, method: &Function) -> Vec<Type> {
        let parameters = method.parameters.iter();
        parameters
            .map(|parameter| {
                let of_class = Type::class(&class.name);
                let declared = parameter.r#type.bind(&of_class, &Type::Static);
                if parameter.documented {
                    return declared;
                }
                self.inherited_parameter(class, &method.name, &parameter.name, &declared)
                    .unwrap_or(declared)
            })
            .collect()
    }

    fn inherited_parameter(
        &self,
        class: &Class,
        method: &str,
        parameter: &str,
        declared: &Type,
    ) -> Option<Type> {
        // コンストラクターは、親と同じ引数を取るとは限らない。
        if method.eq_ignore_ascii_case("__construct") || !can_be_narrowed(declared) {
            return None;
        }
        let inherited = self.lineage(class).skip(1).find_map(|(owner, user)| {
            let method = owner.methods.iter().find(|m| m.is_named(method))?;
            let mut parameters = method.parameters.iter();
            let parameter = parameters.find(|p| p.documented && *p.name == *parameter)?;
            Some(parameter.r#type.bind(&Type::class(user), &Type::Static))
        })?;
        self.narrow_inherited(declared, &inherited)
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
            return Some(Found::new(class, user, member, &member.returned));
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

    /// 実際の宣言を探し、なければ `@method` か `@property`、それもなければ `@mixin` のクラスから探す。
    ///
    /// 実際の宣言より近くに `@method` などがあれば、型だけを `@method` のものにする。
    fn member<'a, T: Member>(
        &'a self,
        class: &'a Class,
        name: &str,
        // 互いに `@mixin` するクラスで止まらないように、調べたクラスを覚える。
        searched: &mut Vec<&'a str>,
    ) -> Option<Found<'a, T>> {
        searched.push(&class.name);
        let declared = T::find(self, class, name);
        let documented = self
            .lineage(class)
            .take_while(|(owner, _)| {
                let declared = declared.as_ref();
                declared.is_none_or(|found| !std::ptr::eq(found.owner, *owner))
            })
            .find_map(|(owner, user)| {
                let docs = T::documented(owner.documented.as_ref()?);
                let member = docs.iter().find(|m| m.is_named(name))?;
                let r#type = match member.declared_type() {
                    Type::Template(_) => &Type::Missing,
                    r#type => r#type,
                };
                Some(Found {
                    is_declared: false,
                    ..Found::new(owner, user, member, r#type)
                })
            });
        match (declared, documented) {
            (Some(mut found), Some(documented))
                if documented.member.declared_type().is_defined() =>
            {
                found.r#type = documented.r#type;
                Some(found)
            }
            (Some(found), _) | (None, Some(found)) => Some(found),
            (None, None) => {
                let ancestors = self.lineage(class);
                let docs = ancestors.filter_map(|(owner, _)| owner.documented.as_ref());
                let mixins = docs.flat_map(|docs| &docs.mixins);
                mixins
                    .filter_map(|mixin| self.class(mixin.class_name()?))
                    .find_map(|mixin| {
                        if searched.contains(&&*mixin.name) {
                            return None;
                        }
                        self.member(mixin, name, searched)
                    })
            }
        }
    }

    /// `class` の親とインターフェースのうち、最も近い docblock の戻り値の型。
    fn inherited_return(&self, class: &Class, name: &str) -> Option<Type> {
        self.lineage(class).skip(1).find_map(|(owner, user)| {
            let docs = owner.documented.iter().flat_map(|docs| &docs.methods);
            let documented = docs.filter(|method| method.returned.is_defined());
            let methods = owner.methods.iter().filter(|method| {
                let documented = method.documented.as_ref();
                documented.is_some_and(|docs| docs.returns)
            });
            let method = documented.chain(methods).find(|m| m.is_named(name))?;
            Some(method.returned.bind(&Type::class(user), &Type::Static))
        })
    }

    /// 継承した docblock は、いまの宣言より詳しいと分かるときだけ使う。
    fn narrow_inherited(&self, declared: &Type, inherited: &Type) -> Option<Type> {
        // 型引数による型。広すぎる宣言（`object` など）を、代わりに答えない。
        if matches!(inherited, Type::Missing | Type::Template(_)) {
            return is_vague(declared).then_some(Type::Missing);
        }
        narrow(declared, inherited, &|inherited, declared| {
            self.is_subclass(inherited, declared)
        })
    }

    /// `class` が `parent` か、その子孫か。
    #[must_use]
    pub fn is_subclass(&self, class: &str, parent: &str) -> bool {
        self.class(class).is_some_and(|class| {
            let mut ancestors = self.lineage(class);
            ancestors.any(|(ancestor, _)| ancestor.name.eq_ignore_ascii_case(parent))
        })
    }

    /// 自身・トレイト・親・インターフェースの順の、クラスと、その中の `self` の指すクラス。
    pub(super) fn lineage<'a>(
        &'a self,
        class: &'a Class,
    ) -> impl Iterator<Item = (&'a Class, &'a Arc<str>)> {
        let mut pending: Vec<(&Class, &Arc<str>)> = vec![(class, &class.name)];
        // 自分自身を継承する書きかけのコードで止まらないように、見たクラスを覚える。
        let mut seen: Vec<&str> = Vec::new();
        std::iter::from_fn(move || {
            loop {
                let (class, user) = pending.pop()?;
                if seen.contains(&&*class.name) {
                    continue;
                }
                seen.push(&class.name);
                let parents = class
                    .interfaces
                    .iter()
                    .rev()
                    .chain(class.parents.iter().rev())
                    .chain(class.traits.iter().rev());
                pending.extend(
                    parents
                        .filter_map(|name| self.class(name))
                        .map(|ancestor| (ancestor, user_of(ancestor, user))),
                );
                return Some((class, user));
            }
        })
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
