//! API リソース。自身にないメンバーは、包んだ値のもの（`DelegatesToResource`）。
//!
//! 包むものは、クラスの docblock・コンストラクターの引数の型・`#[UseResource]`・リソースを作る所に渡す値の型
//! （[`super::super::passed`]）から決める。食い違えば、分からないとする。
//!
//! クラスの名前は根拠にしない。Laravel が名前で選ぶのは、モデルの `toResource()` からリソースを探すとき
//! だけで、`PostResource` が `Post` を包むとは限らない。

use std::sync::Arc;

use super::{BUILDER, Kind, Laravel, MODEL, is_public};
use crate::framework::passed::Passed;
use crate::framework::{Method, Property};
use crate::index::{Found, Function, MemberKind, Visibility};
use crate::infer::Symbol;
use crate::types::Type;

pub(super) const RESOURCE: &str = "Illuminate\\Http\\Resources\\Json\\JsonResource";
pub(super) const COLLECTION: &str = "Illuminate\\Http\\Resources\\Json\\ResourceCollection";

/// クエリかモデルから、モデルを 1 つ取り出すメソッド。
const TAKES_ONE: [&str; 9] = [
    "find",
    "findorfail",
    "first",
    "firstorfail",
    "firstorcreate",
    "firstornew",
    "sole",
    "create",
    "updateorcreate",
];
/// モデルの並びを取り出すメソッド。
const TAKES_MANY: [&str; 5] = ["get", "all", "paginate", "simplepaginate", "cursorpaginate"];

impl<'a> Laravel<'a> {
    /// API リソース `class` の包むクラス。リソースでなければ `None`、決まらなければ `Some(None)`。
    pub(in crate::framework) fn wrapped(&self, class: &str) -> Option<Option<Arc<str>>> {
        if self.kind(class) != Kind::Resource {
            return None;
        }
        if let Some(known) = self.wrapped.borrow().get(class) {
            return Some(known.clone());
        }
        let wrapped = self.find_wrapped(class);
        self.wrapped
            .borrow_mut()
            .insert(class.to_owned(), wrapped.clone());
        Some(wrapped)
    }

    fn find_wrapped(&self, class: &str) -> Option<Arc<str>> {
        let documented = self.documented(class);
        let mut passed = self.passed(class).into_iter();
        // 書いた人が決めたものを優先し、渡す値は、それに反しないかだけを見る。
        let (first, is_documented) = match documented.split_first() {
            Some((first, rest)) => {
                let most_specific = |known: Option<Arc<str>>, other: &Arc<str>| {
                    let known = known?;
                    if self.index.is_subclass(&known, other) {
                        Some(known)
                    } else {
                        self.index.is_subclass(other, &known).then(|| other.clone())
                    }
                };
                (rest.iter().fold(Some(first.clone()), most_specific)?, true)
            }
            None => (passed.next()?, false),
        };
        passed.try_fold(first, |known, other| {
            if self.index.is_subclass(&other, &known) {
                Some(known)
            } else if self.index.is_subclass(&known, &other) {
                Some(if is_documented { known } else { other })
            } else {
                None
            }
        })
    }

    /// `$resource` の型と、`@mixin`。
    fn documented(&self, class: &str) -> Vec<Arc<str>> {
        let mut found = Vec::new();
        let property = self.index.property(class, "resource");
        found.extend(property.map(|property| property.r#type));
        let constructor = self.declared(class, "__construct");
        if let Some(constructor) = constructor.filter(|found| *found.owner.name != *RESOURCE) {
            let mut parameters = constructor.member.parameters.iter();
            let parameter = parameters.find(|parameter| &*parameter.name == "resource");
            found.extend(parameter.map(|parameter| parameter.r#type.clone()));
        }
        let lineage = self.index.class(class).into_iter();
        let lineage = lineage.flat_map(|class| self.index.lineage(class));
        let docs = lineage.filter_map(|(class, _)| class.documented.as_ref());
        found.extend(docs.flat_map(|docs| docs.mixins.iter().cloned()));
        let classes = found.into_iter().filter_map(|r#type| {
            let r#type = r#type.strip_null();
            Some(self.index.class(r#type.class_name()?)?.name.clone())
        });
        classes.collect()
    }

    /// リソースを作る所に渡しているもの。型の分からない所は、数えない。
    fn passed(&self, class: &str) -> Vec<Arc<str>> {
        let short = class.rsplit('\\').next().unwrap_or(class);
        let files = self.index.files_with(short);
        let mut found = Vec::new();
        for file in files.filter_map(|path| self.index.file(path)) {
            if let Some(facts) = &file.framework {
                let passed = facts.passed.iter();
                let passed = passed.filter(|passed| passed.resource.eq_ignore_ascii_case(class));
                found.extend(passed.filter_map(|passed| self.given(passed)));
            }
            let chosen = file.classes.iter().filter(|model| {
                let facts = model.framework.as_ref();
                let resource = facts.and_then(|facts| facts.resource.as_ref());
                resource.is_some_and(|resource| resource.eq_ignore_ascii_case(class))
            });
            found.extend(chosen.map(|model| model.name.clone()));
        }
        found
    }

    /// 渡した値（並びなら、その要素）のクラス。
    fn given(&self, passed: &Passed) -> Option<Arc<str>> {
        let given = &self.index.class(&passed.value.class)?.name;
        let Some((last, before)) = passed.value.methods.split_last() else {
            return (!passed.many).then(|| given.clone());
        };
        if self.kind(given) != Kind::Model {
            return None;
        }
        let mut object = Type::class(given);
        for name in before {
            object = self.stays((given, name), &object)?;
        }
        let takes: &[&str] = if passed.many { &TAKES_MANY } else { &TAKES_ONE };
        let found = self.called(&object, last)?;
        let takes = takes.contains(&&*last.to_lowercase())
            && found.found.owner.name.starts_with("Illuminate\\Database\\");
        let stays = || {
            let object = self.stays((given, last), &object)?;
            let is_model = object.class_name() == Some(given);
            (is_model && !passed.many).then_some(())
        };
        (takes || stays().is_some()).then(|| given.clone())
    }

    fn called(&self, object: &Type, name: &str) -> Option<Method<'a>> {
        let class = object.class_name()?;
        let found = self.index.method(class, name);
        self.method((class, name), object, None, found)
    }

    /// `object` の `name` を呼んだものも、`model` かそのクエリなら、その型。
    fn stays(&self, (model, name): (&Arc<str>, &str), object: &Type) -> Option<Type> {
        let method = self.called(object, name)?;
        let returned = method.returned.unwrap_or(method.found.r#type);
        let returned = returned.bind(object, object);
        let class = returned.class_name()?;
        if class == model {
            return Some(Type::class(model));
        }
        let is_query = self.kind(class) == Kind::Builder || **class == *BUILDER;
        let of = self.model_of(&returned);
        let is_same = of.is_none_or(|of| of == *model || *of == *MODEL);
        (is_query && is_same).then(|| self.query(model))
    }

    /// `$this->resource` の値。
    pub(in crate::framework) fn value(&self, class: &str, name: &str) -> Option<Type> {
        if name != "resource" {
            return None;
        }
        Some(Type::class(&self.wrapped(class)??))
    }

    /// リソースにないメソッドは、包んだものに渡される。
    pub(super) fn on_resource(
        &self,
        (class, name): (&str, &str),
        object: &Type,
        found: Option<Found<'a, Function>>,
    ) -> Option<Method<'a>> {
        // `@mixin` のクラスで見つけたものは、リソース自身のものではない。
        let is_own = |found: &Found<Function>| {
            found.is_declared && self.index.is_subclass(class, &found.owner.name)
        };
        if !found.as_ref().is_some_and(is_own)
            && let Some(wrapped) = self.wrapped(class).flatten()
            && let Some(method) = self.called(&Type::class(&wrapped), name)
            // 外から呼ぶので、見えないものは呼べない。スコープは、クエリが呼ぶ。
            && (is_public(&method.found) || method.supplied > 0)
        {
            return Some(method);
        }
        found.map(|found| Method::declared(found, object))
    }

    /// 包んだクラス `wrapped` のプロパティ。
    pub(super) fn wrapped_property(&self, wrapped: &str, name: &str) -> Option<Property> {
        let object = Type::class(wrapped);
        let found = self.index.property(wrapped, name);
        if let Some(found) = &found
            && found.is_declared
        {
            let is_public = !found.member.private && !found.member.protected;
            return is_public.then(|| Property {
                symbol: Some(Symbol::Property {
                    class: found.owner.name.clone(),
                    name: found.member.name.clone(),
                }),
                r#type: found.r#type.bind(&object, &object),
            });
        }
        let documented = found.map(|found| found.r#type.bind(&object, &object));
        let documented = documented.filter(Type::is_defined);
        match (self.property(wrapped, name, &object), documented) {
            (Some(property), Some(r#type)) => Some(Property { r#type, ..property }),
            (Some(property), None) => Some(property),
            (None, documented) => documented.map(|r#type| Property {
                symbol: None,
                r#type,
            }),
        }
    }

    /// 包んだクラスの、読めるプロパティの名前。
    pub(super) fn wrapped_names(&self, wrapped: &str) -> Vec<String> {
        let mut names = self.property_names(wrapped);
        let members = self.index.members(wrapped).into_iter();
        let properties = members.filter(|member| {
            member.kind == MemberKind::Property
                && member.visibility == Visibility::Public
                && !member.is_static
        });
        names.extend(properties.map(|property| property.name.to_string()));
        names
    }
}
