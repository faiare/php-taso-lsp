// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/ClassHierarchyResolver.php @ 8244fb37

//! 継承をたどるメンバーの検索。

use std::sync::Arc;

use foldhash::HashSet;

use super::narrow::{can_be_narrowed, covers, is_vague, narrow, settle};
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
    /// メンバーの型か、戻り値の型。`self` は解決してあり、`static` と、`owner` の型引数など、使う場所で
    /// 決まるもの（[`Type::has_placeholders`]）は残っている。
    pub r#type: Type,
    /// 型宣言の型。`type` が使う場所で決まる（[`Type::is_open`]）ときだけ。[`Index::settle`] で使う。
    pub declared: Option<Type>,
}

/// 引数の型。
pub struct Accepted {
    /// [`Found::type`] と同じ。
    pub r#type: Type,
    /// [`Found::declared`] と同じ。
    pub declared: Option<Type>,
}

/// 親かインターフェースの docblock の型を、いまのクラスの型引数で表したもの。
pub(super) struct Inherited {
    pub r#type: Type,
    /// 型引数で決まる型か。入れる型は、いまのクラスのために書かれているので、継承を確かめられなくても使う。
    pub by_template: bool,
}

impl<'a, T> Found<'a, T> {
    fn new(owner: &'a Class, user: &'a Arc<str>, member: &'a T, declared: &Type) -> Self {
        Self {
            owner,
            user,
            member,
            is_declared: true,
            r#type: declared.bind(&Type::class(user), &Type::Static),
            declared: None,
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
        index.method_from(class, &class.name, name, &mut HashSet::default())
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
            let declared = property.declared.as_deref();
            Some(Found {
                declared: declared.map(|t| t.bind(&Type::class(user), &Type::Static)),
                ..Found::new(owner, user, property, &property.r#type)
            })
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
            let owner = Type::class(&found.owner.name);
            let declared = declared.bind(&owner, &Type::Static);
            if found.r#type.is_open() {
                found.declared = Some(declared);
            } else {
                found.r#type = self.settle(found.r#type, Some(&declared));
            }
        } else if !docs.is_some_and(|docs| docs.returns)
            && can_be_narrowed(&found.r#type)
            && let Some(inherited) = self.inherited_return(found.owner, &found.member.name)
        {
            if inherited.r#type.is_open() {
                found.declared = Some(std::mem::replace(&mut found.r#type, inherited.r#type));
            } else if let Some(narrowed) = self.narrow_inherited(&found.r#type, &inherited) {
                found.r#type = narrowed;
            }
        }
        Some(found)
    }

    /// 使う場所で決まった後の `documented` と、型宣言の型（[`Found::declared`]）から選ぶ。
    #[must_use]
    pub fn settle(&self, documented: Type, declared: Option<&Type>) -> Type {
        let Some(declared) = declared else {
            return documented;
        };
        settle(declared, &documented, &|documented, declared| {
            self.is_subclass(documented, declared)
                // docblock が、宣言したクラスの親を書いていれば、宣言の方が詳しい。
                || !self.is_subclass(declared, documented)
                    // 関係のないクラスと分かれば、docblock は古いか誤り。
                    && !self.knows_ancestors(documented)
        })
    }

    /// `class` のすべての祖先が索引にあるか。
    fn knows_ancestors(&self, class: &str) -> bool {
        self.class(class).is_some_and(|class| {
            self.lineage(class).all(|(class, _)| {
                let above = class.parents.iter().chain(&class.interfaces);
                above.into_iter().all(|name| self.class(name).is_some())
            })
        })
    }

    /// クラスの外の関数の戻り値の型。使う場所で決まるものは残っている。
    #[must_use]
    pub fn returned(&self, function: &Function) -> Type {
        let docs = function.documented.as_ref();
        let declared = docs.and_then(|docs| docs.declared.as_ref());
        self.settle_closed(function.returned.clone(), declared)
    }

    /// 使う場所で決まらない `documented` だけを、いま [`Self::settle`] で選ぶ。
    fn settle_closed(&self, documented: Type, declared: Option<&Type>) -> Type {
        if documented.is_open() {
            documented
        } else {
            self.settle(documented, declared)
        }
    }

    /// 条件つきの型の枝 `documented` が、型宣言のすべての場合を書いているか。
    ///
    /// 書いているなら、決まった枝のほかの型は、書き落としではなく、返らない。
    #[must_use]
    pub fn covers(&self, documented: &Type, declared: &Type) -> bool {
        covers(declared, documented, &|documented, declared| {
            self.is_subclass(documented, declared)
        })
    }

    /// 宣言された型を、値の来る所から分かる `known` で詳しくする。
    #[must_use]
    pub fn refine(&self, declared: Type, known: &Type) -> Type {
        let fits = |known: &str, declared: &str| self.is_subclass(known, declared);
        narrow(&declared, known, &fits).unwrap_or(declared)
    }

    #[must_use]
    pub fn property(&self, class: &str, name: &str) -> Option<Found<'_, Property>> {
        let mut found = self.member::<Property>(self.class(class)?, name, &mut Vec::new())?;
        if !found.r#type.is_open()
            && let Some(declared) = found.declared.take()
        {
            found.r#type = self.settle(found.r#type, Some(&declared));
        }
        Some(found)
    }

    /// `class` のプロパティ `name` のうち、`@property` で書いたもの。同じ名前の宣言があっても、それは見ない。
    #[must_use]
    pub fn documented_property(&self, class: &str, name: &str) -> Option<Found<'_, Property>> {
        self.documented(self.lineage(self.class(class)?), name)
    }

    /// `class` で宣言したプロパティ `name` を、クラス `from` の中（外なら `None`）から使えるか。宣言がなければ真。
    ///
    /// `protected` のものを宣言し直しても、元の宣言から見えるクラスでは使える（PHP 8.4 から）。
    #[must_use]
    pub fn is_property_visible(&self, class: &str, name: &str, from: Option<&str>) -> bool {
        let lineage = self.class(class).into_iter();
        let lineage = lineage.flat_map(|class| self.lineage(class));
        let mut declared = lineage.filter_map(|(owner, user)| {
            let property = owner.properties.iter().find(|p| p.is_named(name))?;
            Some((user, property))
        });
        let Some((user, nearest)) = declared.next() else {
            return true;
        };
        if !nearest.private && !nearest.protected {
            return true;
        }
        let Some(from) = from else {
            return false;
        };
        if nearest.private {
            return user.eq_ignore_ascii_case(from);
        }
        let above = declared.filter(|(_, property)| !property.private);
        let mut users = std::iter::once(user).chain(above.map(|(user, _)| user));
        users.any(|user| self.is_subclass(from, user) || self.is_subclass(user, from))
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
        let accepted = self.accepted(Some(class), method).into_iter();
        accepted.map(|accepted| accepted.r#type).collect()
    }

    /// [`Self::parameter_types`] と、型宣言の型。クラスの外の関数では、`class` は `None`。
    #[must_use]
    pub fn accepted(&self, class: Option<&Class>, method: &Function) -> Vec<Accepted> {
        let parameters = method.parameters.iter();
        parameters
            .map(|parameter| {
                let bound = |t: &Type| match class {
                    Some(class) => t.bind(&Type::class(&class.name), &Type::Static),
                    None => t.clone(),
                };
                let r#type = bound(&parameter.r#type);
                let declared = parameter.declared.as_deref().map(bound);
                let Some(class) = class.filter(|_| !parameter.documented) else {
                    return Accepted {
                        r#type: self.settle_closed(r#type, declared.as_ref()),
                        declared,
                    };
                };
                match self.inherited_parameter(class, &method.name, &parameter.name, &r#type) {
                    Some(inherited) if inherited.is_open() => Accepted {
                        r#type: inherited,
                        declared: Some(r#type),
                    },
                    inherited => Accepted {
                        r#type: inherited.unwrap_or(r#type),
                        declared,
                    },
                }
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
            let r#type = parameter.r#type.bind(&Type::class(user), &Type::Static);
            Some(self.inherited_type(class, owner, method, r#type))
        })?;
        if inherited.r#type.is_open() {
            return Some(inherited.r#type);
        }
        self.narrow_inherited(declared, &inherited)
    }

    /// `class` のメソッド `name` として動く、中身のある宣言と、それを書いたクラス。
    #[must_use]
    pub fn implementation<'a>(
        &'a self,
        class: &'a Class,
        name: &str,
    ) -> Option<(&'a Class, &'a Function)> {
        let found = self.method_from(class, &class.name, name, &mut HashSet::default())?;
        if !found.member.r#abstract {
            return Some((found.owner, found.member));
        }
        // トレイトの抽象メソッドは、継承した中身を隠さない。
        if found.owner.kind != ClassKind::Trait {
            return None;
        }
        self.lineage(class).skip(1).find_map(|(owner, _)| {
            let mut methods = owner.methods.iter();
            let method = methods.find(|m| m.is_named(name) && !m.r#abstract && !m.private)?;
            Some((owner, method))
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
        let nearer = self.lineage(class).take_while(|(owner, _)| {
            let declared = declared.as_ref();
            declared.is_none_or(|found| !std::ptr::eq(found.owner, *owner))
        });
        let documented = self.documented::<T>(nearer, name);
        match (declared, documented) {
            (Some(mut found), Some(documented))
                if documented.member.declared_type().is_defined() =>
            {
                // 型引数は、書いたクラスのもの。
                found.r#type = documented.r#type.replaced(&|_| Some(Type::Missing));
                found.declared = None;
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

    /// `lineage` のクラスのうち、最も近い `@method` か `@property`。
    fn documented<'a, T: Member>(
        &'a self,
        mut lineage: impl Iterator<Item = (&'a Class, &'a Arc<str>)>,
        name: &str,
    ) -> Option<Found<'a, T>> {
        lineage.find_map(|(owner, user)| {
            let docs = T::documented(owner.documented.as_ref()?);
            let member = docs.iter().find(|m| m.is_named(name))?;
            Some(Found {
                is_declared: false,
                ..Found::new(owner, user, member, member.declared_type())
            })
        })
    }

    /// `class` の親とインターフェースのうち、最も近い docblock の戻り値の型。
    fn inherited_return(&self, class: &Class, name: &str) -> Option<Inherited> {
        self.lineage(class).skip(1).find_map(|(owner, user)| {
            let docs = owner.documented.iter().flat_map(|docs| &docs.methods);
            let documented = docs.filter(|method| method.returned.is_defined());
            let methods = owner.methods.iter().filter(|method| {
                let documented = method.documented.as_ref();
                documented.is_some_and(|docs| docs.returns)
            });
            let method = documented.chain(methods).find(|m| m.is_named(name))?;
            let returned = method.returned.bind(&Type::class(user), &Type::Static);
            Some(self.inherited_type(class, owner, method, returned))
        })
    }

    /// 継承した docblock は、いまの宣言より詳しいと分かるときだけ使う。
    fn narrow_inherited(&self, declared: &Type, inherited: &Inherited) -> Option<Type> {
        let Inherited {
            r#type,
            by_template,
        } = inherited;
        if *by_template && r#type.is_defined() {
            return Some(self.settle(r#type.clone(), Some(declared)));
        }
        // 型引数が決まらない。広すぎる宣言（`object` など）を、代わりに答えない。
        if *r#type == Type::Missing {
            return is_vague(declared).then_some(Type::Missing);
        }
        narrow(declared, r#type, &|inherited, declared| {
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
    pub(crate) fn lineage<'a>(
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
