// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Core/Inference/GenericMapResolver.php @ 8244fb37

//! クラスの型引数。`@extends` などをたどって、使う側の型から、宣言した側の型引数を決める。

use std::sync::Arc;

use super::members::Inherited;
use super::{Class, Function, Index, Template};
use crate::types::Type;

/// クラスの型引数と、それに入れた型。
#[derive(Debug, Default)]
pub struct Arguments<'a> {
    templates: &'a [Template],
    /// 分からないものは [`Type::Missing`]。後ろは足りないことがある。
    types: Vec<Type>,
}

impl Arguments<'_> {
    /// 型引数 `name` の型。クラスの型引数でなければ `None`。
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Type> {
        let at = self.templates.iter().position(|t| *t.name == *name)?;
        Some(match self.types.get(at) {
            Some(r#type) if r#type.is_defined() => r#type.clone(),
            _ => self.templates[at].limit(&|_| None),
        })
    }

    /// `type` の中の、クラスの型引数を置き換える。`kept` はメソッドの型引数で、同じ名前なら先に見る。
    fn replace(&self, r#type: &Type, kept: &[Template]) -> Type {
        let is_kept = |name: &str| kept.iter().any(|template| *template.name == *name);
        r#type.replaced(&|open| match open {
            Type::Template(name) if !is_kept(name) => {
                let found = self.get(name).unwrap_or_default();
                // 入れた型の型引数が、メソッドの同じ名前のものと紛れる。
                let is_captured = matches!(&found, Type::Template(name) if is_kept(name));
                Some(if is_captured { Type::Missing } else { found })
            }
            _ => None,
        })
    }
}

impl Template {
    /// 決まらない型引数の代わりに答える、上限の型。
    ///
    /// 上限がクラスなら、値は必ずそのクラスのものなので答える。`object`・`mixed`・`array-key` などは、
    /// ほとんど何も言っていないので、分からないとする。`with` は、上限に書かれた型引数の型。
    #[must_use]
    pub fn limit(&self, with: &dyn Fn(&str) -> Option<Type>) -> Type {
        let bound = self.bound.replaced(&|open| match open {
            Type::Template(name) => Some(with(name).unwrap_or_default()),
            _ => Some(Type::Missing),
        });
        if is_class(&bound) {
            bound
        } else {
            Type::Missing
        }
    }
}

fn is_class(r#type: &Type) -> bool {
    match r#type {
        Type::Class { .. } => true,
        Type::Union(types) => types.iter().all(is_class),
        Type::Intersection(types) => types.iter().any(is_class),
        _ => false,
    }
}

/// 別名が指す別名をたどる深さ。
const MAX_ALIASES: usize = 8;

/// `foreach` で回せる、PHP の標準のクラス。型引数は、キーと値の順。
#[must_use]
pub fn is_traversable(class: &str) -> bool {
    ["Traversable", "Iterator", "IteratorAggregate", "Generator"]
        .iter()
        .any(|name| name.eq_ignore_ascii_case(class))
}

impl Class {
    fn templates(&self) -> &[Template] {
        self.documented.as_ref().map_or(&[], |docs| &docs.templates)
    }
}

impl Function {
    fn templates(&self) -> &[Template] {
        self.documented.as_ref().map_or(&[], |docs| &docs.templates)
    }
}

impl Index {
    #[must_use]
    pub fn class_templates(&self, class: &str) -> &[Template] {
        self.class(class).map_or(&[], Class::templates)
    }

    /// `class` の docblock で宣言した別名の型。
    #[must_use]
    pub fn alias(&self, class: &str, name: &str) -> Type {
        self.follow_alias(class, name, 0)
    }

    fn follow_alias(&self, class: &str, name: &str, depth: usize) -> Type {
        let docs = self
            .class(class)
            .and_then(|class| class.documented.as_ref());
        let mut aliases = docs.into_iter().flat_map(|docs| &docs.aliases);
        let found = aliases.find(|(alias, _)| **alias == *name);
        found.map_or(Type::Missing, |(_, r#type)| {
            r#type.replaced(&|open| match open {
                Type::Alias { class, name } if depth < MAX_ALIASES => {
                    Some(self.follow_alias(class, name, depth + 1))
                }
                _ => Some(Type::Missing),
            })
        })
    }

    /// 関数かメソッドの型引数。メソッドになければ、docblock を継承する元のもの。
    #[must_use]
    pub fn function_templates<'a>(
        &'a self,
        class: Option<&'a Class>,
        function: &'a Function,
    ) -> &'a [Template] {
        let own = function.templates();
        let Some(class) = class.filter(|_| own.is_empty()) else {
            return own;
        };
        let mut inherited = self.lineage(class).skip(1).filter_map(|(owner, _)| {
            let mut methods = owner.methods.iter();
            methods.find(|m| m.name.eq_ignore_ascii_case(&function.name))
        });
        inherited
            .find_map(|method| Some(method.templates()).filter(|t| !t.is_empty()))
            .unwrap_or_default()
    }

    /// 型引数に `arguments` を入れた `class` を、`ancestor` として見たときの、`ancestor` の型引数。
    #[must_use]
    pub fn arguments_of<'a>(
        &'a self,
        class: &str,
        arguments: &[Type],
        ancestor: &'a Class,
    ) -> Arguments<'a> {
        if ancestor.templates().is_empty() {
            return Arguments::default();
        }
        let wanted = |name: &str| ancestor.name.eq_ignore_ascii_case(name);
        let found = self.find_arguments(class, arguments, &wanted);
        self.own_arguments(ancestor, &found.unwrap_or_default())
    }

    /// `method` に書かれた型を、`class` の型引数で表す。`owner` は、`method` を宣言した `class` の親。
    pub(super) fn inherited_type(
        &self,
        class: &Class,
        owner: &Class,
        method: &Function,
        r#type: Type,
    ) -> Inherited {
        let by_template = r#type.is_open();
        if !r#type.has_placeholders() {
            return Inherited {
                r#type,
                by_template,
            };
        }
        let arguments = self.arguments_of(&class.name, &identity(class), owner);
        Inherited {
            r#type: arguments.replace(&r#type, method.templates()),
            by_template,
        }
    }

    /// `owner` で宣言したコンストラクターの引数の型を、子の `class` の型引数で表す。
    #[must_use]
    pub fn constructor_types(
        &self,
        class: &Class,
        owner: &Class,
        constructor: &Function,
    ) -> Vec<Type> {
        let types = self.parameter_types(owner, constructor).into_iter();
        if std::ptr::eq(class, owner) {
            return types.collect();
        }
        types
            .map(|t| self.inherited_type(class, owner, constructor, t).r#type)
            .collect()
    }

    /// 型引数に `arguments` を入れた `class` から継承をたどり、`wanted` の名前のクラスに書かれた型引数を探す。
    ///
    /// 名前だけを見るので、索引にないクラスのものも分かる。
    #[must_use]
    pub fn find_arguments(
        &self,
        class: &str,
        arguments: &[Type],
        wanted: &dyn Fn(&str) -> bool,
    ) -> Option<Vec<Type>> {
        self.search_arguments(class, arguments, wanted, &mut Vec::new())
    }

    fn search_arguments<'a>(
        &'a self,
        name: &str,
        arguments: &[Type],
        wanted: &dyn Fn(&str) -> bool,
        // 調べたクラスと、そのときに型引数があったか。
        seen: &mut Vec<(&'a str, bool)>,
    ) -> Option<Vec<Type>> {
        if wanted(name) && !arguments.is_empty() {
            return Some(arguments.to_vec());
        }
        let class = self.class(name)?;
        let visit = (&*class.name, !arguments.is_empty());
        if seen.contains(&visit) {
            return None;
        }
        seen.push(visit);
        let own = self.own_arguments(class, arguments);
        let documented = class.documented.as_deref();
        let ancestors = documented.map_or(&[][..], |docs| &docs.ancestors);
        let mixins = documented.map_or(&[][..], |docs| &docs.mixins);
        let mut search = |written: &Type| {
            let Type::Class { name, arguments } = own.replace(written, &[]) else {
                return None;
            };
            self.search_arguments(&name, &arguments, wanted, seen)
        };
        if let Some(found) = ancestors.iter().find_map(&mut search) {
            return Some(found);
        }
        let is_written = |name: &str| {
            let mut names = ancestors.iter().filter_map(Type::class_name);
            names.any(|written| written.eq_ignore_ascii_case(name))
        };
        let declared = class.traits.iter().chain(&class.parents);
        let mut declared = declared.chain(&class.interfaces);
        declared
            .find_map(|name| (!is_written(name)).then(|| search(&Type::class(name)))?)
            .or_else(|| mixins.iter().find_map(&mut search))
    }

    /// `class` そのものに書かれた型引数。
    fn own_arguments<'a>(&self, class: &'a Class, arguments: &[Type]) -> Arguments<'a> {
        let templates = class.templates();
        let types = match arguments {
            // `Collection<Post>` のように 1 つだけ書けば、キーではなく値の型。
            [value] if templates.len() == 2 && self.is_iterated(class) => {
                vec![Type::Missing, value.clone()]
            }
            _ => arguments.to_vec(),
        };
        Arguments { templates, types }
    }

    fn is_iterated(&self, class: &Class) -> bool {
        is_traversable(&class.name)
            || self.lineage(class).any(|(ancestor, _)| {
                let mut names = ancestor.parents.iter().chain(&ancestor.interfaces);
                names.any(|name| is_traversable(name))
            })
    }
}

/// 型引数を、それ自身に置き換える。
fn identity(class: &Class) -> Vec<Type> {
    let names = class.templates().iter().map(|template| &template.name);
    names.map(|name| Type::Template(Arc::clone(name))).collect()
}
