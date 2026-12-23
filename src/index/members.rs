// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/ClassHierarchyResolver.php @ 8244fb37

//! 継承をたどるメンバーの検索。

use super::narrow::{can_be_narrowed, is_vague, narrow};
use super::{Class, ClassDocs, ClassKind, Constant, Function, Index, Property};
use crate::parse::TextRange;
use crate::types::Type;

/// 見つかったメンバー。
#[derive(Debug)]
pub struct Found<'a, T> {
    /// 宣言しているクラス（トレイトのメンバーではトレイト）。
    pub owner: &'a Class,
    pub member: &'a T,
    /// `@method` か `@property` にしかなければ `false`。どこで実際に宣言しているかは分からない。
    pub is_declared: bool,
    /// メンバーの型か、戻り値の型。`self` は解決してあり、`static` は残っている。
    pub r#type: Type,
}

impl<'a, T> Found<'a, T> {
    /// `user` は `self` の指すクラス。トレイトのメンバーでは、トレイトを使うクラス。
    fn new(owner: &'a Class, user: &str, member: &'a T, declared: &Type) -> Self {
        Self {
            owner,
            member,
            is_declared: true,
            r#type: declared.bind(&Type::class(user), &Type::Static),
        }
    }
}

/// 型を持ち、`@method` か `@property` でも宣言できるメンバー。
trait Member: Sized {
    fn declared(class: &Class) -> &[Self];
    fn documented(docs: &ClassDocs) -> &[Self];
    fn is_named(&self, name: &str) -> bool;
    fn declared_type(&self) -> &Type;
}

impl Member for Function {
    fn declared(class: &Class) -> &[Self] {
        &class.methods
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
    fn declared(class: &Class) -> &[Self] {
        &class.properties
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
            && let Some(inherited) = self.inherited_return(found.owner, name)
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
        self.ancestors(self.class(class)?)
            .find_map(|(owner, user)| {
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

    /// 親かインターフェースの同じメソッドの `@param` による、引数の型。
    ///
    /// `declared` は、`class` での型宣言の型。
    #[must_use]
    pub fn inherited_parameter(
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
        let inherited = self.ancestors(class).skip(1).find_map(|(owner, user)| {
            let method = owner.methods.iter().find(|m| m.is_named(method))?;
            let mut parameters = method.documented.as_ref()?.parameters.iter();
            let (_, r#type) = parameters.find(|(name, _)| **name == *parameter)?;
            Some(r#type.bind(&Type::class(user), &Type::Static))
        })?;
        self.narrow_inherited(declared, &inherited)
    }

    /// 自身・トレイト・親・インターフェースの順に探し、なければ `@mixin` のクラスから探す。
    ///
    /// `@method` などの後ろに実際の宣言があれば、型だけを `@method` のものにする。
    fn member<'a, T: Member>(
        &'a self,
        class: &'a Class,
        name: &str,
        // 互いに `@mixin` するクラスで止まらないように、調べたクラスを覚える。
        searched: &mut Vec<&'a str>,
    ) -> Option<Found<'a, T>> {
        searched.push(&class.name);
        let mut documented: Option<Found<T>> = None;
        for (owner, user) in self.ancestors(class) {
            if let Some(member) = T::declared(owner).iter().find(|m| m.is_named(name)) {
                let mut found = Found::new(owner, user, member, member.declared_type());
                if let Some(documented) = documented
                    && documented.member.declared_type().is_defined()
                {
                    found.r#type = documented.r#type;
                }
                return Some(found);
            }
            if documented.is_none()
                && let Some(docs) = &owner.documented
                && let Some(member) = T::documented(docs).iter().find(|m| m.is_named(name))
            {
                let declared = match member.declared_type() {
                    Type::Template(_) => &Type::Missing,
                    declared => declared,
                };
                documented = Some(Found {
                    is_declared: false,
                    ..Found::new(owner, user, member, declared)
                });
            }
        }
        documented.or_else(|| {
            let ancestors = self.ancestors(class);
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
        })
    }

    /// `class` の親とインターフェースのうち、最も近い docblock の戻り値の型。
    fn inherited_return(&self, class: &Class, name: &str) -> Option<Type> {
        self.ancestors(class).skip(1).find_map(|(owner, user)| {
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

    fn is_subclass(&self, class: &str, parent: &str) -> bool {
        self.class(class).is_some_and(|class| {
            let mut ancestors = self.ancestors(class);
            ancestors.any(|(ancestor, _)| ancestor.name.eq_ignore_ascii_case(parent))
        })
    }

    /// 自身・トレイト・親・インターフェースの順の、クラスと、その中の `self` の指すクラス。
    fn ancestors<'a>(&'a self, class: &'a Class) -> impl Iterator<Item = (&'a Class, &'a str)> {
        let mut pending: Vec<(&Class, &str)> = vec![(class, &class.name)];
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
                pending.extend(parents.filter_map(|name| self.class(name)).map(|ancestor| {
                    match ancestor.kind {
                        ClassKind::Trait => (ancestor, user),
                        _ => (ancestor, &*ancestor.name),
                    }
                }));
                return Some((class, user));
            }
        })
    }
}
