//! Laravel の規則。
//!
//! 仕組みは Laravel のソースのとおりにたどり、名前の対応はできるだけ、索引にあるソースから集めた
//! [`super::facts`] を使う。

mod columns;
mod keys;
mod offered;
mod resource;
mod strings;
mod views;

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use foldhash::{HashMap, HashSet};
use mago_syntax::cst::{
    Access, ArrayElement, Call, ClassLikeConstantSelector, ClassLikeMemberSelector, Expression,
    Literal, Node,
};

use super::facts::{Cast, Casts, ClassFacts, FileFacts};
use super::naming::snake;
use super::{Method, Names, Property};
use crate::framework::schema::Columns;
use crate::index::{Class, ClassKind, Found, Function, Index, MemberKind, Visibility};
use crate::infer::Symbol;
use crate::names::{NameScope, string_content as content, text};
use crate::parse::TextRange;
use crate::types::Type;
pub(crate) use keys::Keys;
pub(super) use keys::directive_keys;
pub(crate) use views::{COMPONENTS, SLOT, component_class};
pub(super) use views::{attribute_variable, declared, given_by_name, included, slot_variable};

const APPLICATION: &str = "Illuminate\\Foundation\\Application";
const FACADE: &str = "Illuminate\\Support\\Facades\\Facade";
const PROVIDER: &str = "Illuminate\\Support\\ServiceProvider";
const AUTHENTICATABLE: &str = "Illuminate\\Contracts\\Auth\\Authenticatable";
const REQUEST: &str = "Illuminate\\Http\\Request";
const MODEL: &str = "Illuminate\\Database\\Eloquent\\Model";
const BUILDER: &str = "Illuminate\\Database\\Eloquent\\Builder";
const COLLECTION: &str = "Illuminate\\Database\\Eloquent\\Collection";
const QUERY: &str = "Illuminate\\Database\\Query\\Builder";
const RELATION: &str = "Illuminate\\Database\\Eloquent\\Relations\\Relation";
const ATTRIBUTE: &str = "Illuminate\\Database\\Eloquent\\Casts\\Attribute";
const CASTS_ATTRIBUTES: &str = "Illuminate\\Contracts\\Database\\Eloquent\\CastsAttributes";
const ELOQUENT: &str = "Illuminate\\Database\\Eloquent\\";

/// プロパティとして読むと、コレクションになる関係。どれも `getResults` を実装したもの。
const TO_MANY: [&str; 4] = [
    "Illuminate\\Database\\Eloquent\\Relations\\HasMany",
    "Illuminate\\Database\\Eloquent\\Relations\\MorphMany",
    "Illuminate\\Database\\Eloquent\\Relations\\HasManyThrough",
    "Illuminate\\Database\\Eloquent\\Relations\\BelongsToMany",
];
const TO_ONE: [&str; 4] = [
    "Illuminate\\Database\\Eloquent\\Relations\\HasOne",
    "Illuminate\\Database\\Eloquent\\Relations\\MorphOne",
    "Illuminate\\Database\\Eloquent\\Relations\\HasOneThrough",
    "Illuminate\\Database\\Eloquent\\Relations\\BelongsTo",
];

/// 経路を登録するメソッドと、処理を渡す引数の位置。
///
/// 引数の型からは分からないので、名前で決める。
const TAKES_ACTION: [(&str, usize); 10] = [
    ("get", 1),
    ("post", 1),
    ("put", 1),
    ("patch", 1),
    ("delete", 1),
    ("options", 1),
    ("any", 1),
    ("query", 1),
    ("match", 2),
    ("fallback", 0),
];

/// 経路を登録できるクラス。
const ROUTERS: [&str; 3] = [
    "Illuminate\\Support\\Facades\\Route",
    "Illuminate\\Routing\\Router",
    "Illuminate\\Routing\\RouteRegistrar",
];

/// 特別な動きをするクラスの種類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Facade,
    Model,
    Builder,
    Relation,
    /// API リソース。値を並べるもの（`ResourceCollection`）は含まない。
    Resource,
    Other,
}

pub(super) struct Laravel<'a> {
    index: &'a Index,
    kinds: RefCell<HashMap<String, Kind>>,
    /// 小文字にした別名から、クラス。
    aliases: OnceCell<HashMap<String, Arc<str>>>,
    /// `Application` の決めた、容器の名前。
    core_bindings: OnceCell<HashMap<Arc<str>, Arc<str>>>,
    /// サービスプロバイダーの決めた、容器の名前。違うクラスを作るものが複数あれば `None`。
    bindings: OnceCell<HashMap<Arc<str>, Option<Arc<str>>>>,
    user: OnceCell<Option<Type>>,
    /// モデルと、その独自の Builder。
    builders: RefCell<HashMap<String, Option<Arc<str>>>>,
    /// API リソースと、包むクラス。
    wrapped: RefCell<HashMap<String, Option<Arc<str>>>>,
    /// モデルと、その表の列。
    columns: RefCell<HashMap<String, Option<Arc<Columns>>>>,
    /// モデルと、[`Self::added_names`]。
    added: RefCell<HashMap<String, Rc<HashSet<String>>>>,
}

impl<'a> Laravel<'a> {
    pub(super) fn of(index: &'a Index) -> Option<Self> {
        index.class(APPLICATION)?;
        Some(Self {
            index,
            kinds: RefCell::default(),
            aliases: OnceCell::new(),
            core_bindings: OnceCell::new(),
            bindings: OnceCell::new(),
            user: OnceCell::new(),
            builders: RefCell::default(),
            wrapped: RefCell::default(),
            columns: RefCell::default(),
            added: RefCell::default(),
        })
    }

    fn kind(&self, class: &str) -> Kind {
        if let Some(kind) = self.kinds.borrow().get(class) {
            return *kind;
        }
        let kinds = [
            (FACADE, Kind::Facade),
            (MODEL, Kind::Model),
            (BUILDER, Kind::Builder),
            (RELATION, Kind::Relation),
            (resource::COLLECTION, Kind::Other),
            (resource::RESOURCE, Kind::Resource),
        ];
        let mut parents = self.parents(class);
        let kind = parents.find_map(|class| {
            let mut kinds = kinds.iter();
            kinds.find_map(|(base, kind)| base.eq_ignore_ascii_case(&class.name).then_some(*kind))
        });
        let kind = kind.unwrap_or(Kind::Other);
        self.kinds.borrow_mut().insert(class.to_owned(), kind);
        kind
    }

    /// 自身と、親のクラス。
    fn parents(&self, class: &str) -> impl Iterator<Item = &'a Class> + use<'a> {
        let index = self.index;
        let next = |class: &&'a Class| index.class(class.parents.first()?);
        // 自分自身を継承する書きかけのコードで止まらないように、深さを限る。
        std::iter::successors(index.class(class), move |class| next(class)).take(64)
    }

    /// 自身・トレイト・親の順の、クラスに書かれたこと。
    fn facts(&self, class: &str) -> impl Iterator<Item = &'a ClassFacts> + use<'a> {
        let class = self.index.class(class).into_iter();
        let lineage = class.flat_map(|class| self.index.lineage(class));
        lineage.filter_map(|(class, _)| class.framework.as_deref())
    }

    fn declared(&self, class: &str, name: &str) -> Option<Found<'a, Function>> {
        self.index.method(class, name).filter(|m| m.is_declared)
    }

    // 設定。

    /// 設定のファイル。`path` は、アプリのディレクトリから。
    fn file(&self, path: &str) -> Option<&'a FileFacts> {
        let suffix =
            Path::new("vendor/laravel/framework/src/Illuminate/Foundation/Application.php");
        let (application, _) = self.index.classes(APPLICATION).next()?;
        let application = application?;
        if !application.ends_with(suffix) {
            return None;
        }
        let root: PathBuf = application.ancestors().nth(suffix.iter().count())?.into();
        self.index.file(&root.join(path))?.framework.as_deref()
    }

    /// アプリの設定と、それに書かれていないものを補う Laravel の設定。
    fn configured(&self, name: &str) -> impl Iterator<Item = &'a FileFacts> {
        let app = self.file(&format!("config/{name}.php"));
        let base = self.file(&format!("vendor/laravel/framework/config/{name}.php"));
        app.into_iter().chain(base)
    }

    pub(super) fn alias(&self, name: &str) -> Option<&'a Arc<str>> {
        if name.contains('\\') || self.index.class(name).is_some() {
            return None;
        }
        let aliases = self.aliases.get_or_init(|| {
            let mut aliases = HashMap::default();
            let mut add = |entries: &[(Arc<str>, Arc<str>)]| {
                let entries = entries.iter();
                aliases.extend(entries.map(|(name, class)| (name.to_lowercase(), class.clone())));
            };
            let configured = self
                .configured("app")
                .find_map(|file| file.aliases.as_ref());
            if configured.is_none_or(|aliases| aliases.extends_defaults) {
                self.facts(FACADE).for_each(|facts| add(&facts.aliases));
            }
            if let Some(configured) = configured {
                add(&configured.entries);
            }
            if let Some(packages) = self.file("bootstrap/cache/packages.php") {
                add(&packages.package_aliases);
            }
            aliases
        });
        let class = aliases.get(&name.to_lowercase())?;
        Some(&self.index.class(class)?.name)
    }

    /// 容器の名前（かクラス）`id` から作られるクラス。
    fn made(&self, id: &str) -> Option<&'a Arc<str>> {
        let mut id: Arc<str> = id.into();
        // 名前から契約、契約から実装とたどる。互いを指していても止まる。
        for _ in 0..4 {
            match self.binding(&id) {
                Some(class) if class != id => id = class,
                _ => break,
            }
        }
        Some(&self.index.class(&id)?.name)
    }

    fn binding(&self, id: &str) -> Option<Arc<str>> {
        let core = self.core_bindings.get_or_init(|| {
            let facts = self
                .index
                .class(APPLICATION)
                .and_then(|c| c.framework.as_ref());
            facts
                .into_iter()
                .flat_map(|facts| facts.bindings.iter().cloned())
                .collect()
        });
        if let Some(class) = core.get(id) {
            return Some(class.clone());
        }
        let bindings = self.bindings.get_or_init(|| {
            let mut bindings: HashMap<Arc<str>, Option<Arc<str>>> = HashMap::default();
            let providers = self.index.descendants(PROVIDER).into_iter();
            let facts = providers.filter_map(|(_, class)| class.framework.as_ref());
            for (id, class) in facts.flat_map(|facts| &facts.bindings) {
                bindings
                    .entry(id.clone())
                    .and_modify(|known| {
                        if known.as_ref() != Some(class) {
                            *known = None;
                        }
                    })
                    .or_insert_with(|| Some(class.clone()));
            }
            bindings
        });
        bindings.get(id)?.clone()
    }

    /// ログインしている利用者のモデル。取り出し方によって違うモデルになるなら、分からないとする。
    fn user(&self) -> Option<&Type> {
        let user = self.user.get_or_init(|| {
            let mut models: BTreeMap<&str, &str> = BTreeMap::new();
            for (provider, model) in self.configured("auth").flat_map(|file| &file.user_models) {
                models.entry(provider).or_insert(model);
            }
            let mut models = models.into_values();
            let model = models.next()?;
            if models.any(|other| other != model) {
                return None;
            }
            Some(Type::class(&self.index.class(model)?.name))
        });
        user.as_ref()
    }

    /// 宣言では `Authenticatable` としか書かれていない、利用者の型。
    fn with_user(&self, found: &Found<Function>, r#type: &Type) -> Option<Type> {
        if !found.owner.name.starts_with("Illuminate\\") {
            return None;
        }
        // `@return mixed` と書いてある。
        if *found.owner.name == *REQUEST && found.member.name.eq_ignore_ascii_case("user") {
            return Some(nullable(self.user()?.clone()));
        }
        let is_user =
            |t: &Type| matches!(t, Type::Class { name, .. } if **name == *AUTHENTICATABLE);
        match r#type {
            r#type if is_user(r#type) => self.user().cloned(),
            Type::Nullable(inner) if is_user(inner) => Some(nullable(self.user()?.clone())),
            _ => None,
        }
    }

    // メソッド。

    pub(super) fn method(
        &self,
        (class, name): (&str, &str),
        object: &Type,
        from: Option<&str>,
        found: Option<Found<'a, Function>>,
    ) -> Option<Method<'a>> {
        let mut method = match self.kind(class) {
            Kind::Facade => self.behind_facade(class, name, object, found),
            Kind::Model => self.on_model((class, name), object, from, found),
            Kind::Builder | Kind::Relation => {
                let model = self.model_of(object);
                self.on_builder((class, name), object, model.as_deref(), found)
            }
            Kind::Resource => self.on_resource((class, name), object, found),
            Kind::Other => {
                let Some(found) = found else {
                    // 契約にないメソッドは、容器が作る実装のもの。
                    let made = self.made(class).filter(|made| ***made != *class)?;
                    let found = self.declared(made, name)?;
                    return Some(self.finish(Method::declared(found, &Type::class(made))));
                };
                Some(Method::declared(found, object))
            }
        }?;
        method = self.finish(method);
        Some(method)
    }

    fn finish(&self, mut method: Method<'a>) -> Method<'a> {
        let returned = method.returned.as_ref().unwrap_or(&method.found.r#type);
        if let Some(user) = self.with_user(&method.found, returned) {
            method.returned = Some(user);
        }
        method
    }

    /// ファサードの静的な呼び出しは、`getFacadeAccessor` の指すものに渡される。
    fn behind_facade(
        &self,
        class: &str,
        name: &str,
        object: &Type,
        found: Option<Found<'a, Function>>,
    ) -> Option<Method<'a>> {
        if found.as_ref().is_some_and(|found| found.is_declared) {
            return found.map(|found| Method::declared(found, object));
        }
        let behind = self.behind(class).find_map(|class| {
            // 外から呼ぶので、見えないものは `__call` に渡る。
            let found = self.declared(class, name).filter(is_public)?;
            Some(Method::declared(found, &Type::class(class)))
        });
        let Some(mut method) = behind else {
            return found.map(|found| Method::declared(found, object));
        };
        // 本物の宣言に型がなければ、ファサードの `@method` の型を使う。
        if let Some(documented) = found
            && matches!(method.found.r#type, Type::Missing | Type::Mixed)
            && documented.r#type.is_defined()
        {
            method.returned = Some(documented.r#type);
        }
        Some(method)
    }

    /// ファサード `class` の呼び出しを受け取るクラス。先のものを優先する。
    fn behind(&self, class: &str) -> impl Iterator<Item = &'a Arc<str>> {
        let mut parents = self.parents(class);
        let accessor = parents.find_map(|class| class.framework.as_ref()?.accessor.as_ref());
        let written = accessor.and_then(|id| self.index.class(id));
        let made = accessor.and_then(|id| self.made(id));
        made.into_iter().chain(written.map(|class| &class.name))
    }

    /// モデルにないメソッドは、クエリのものとして呼ばれる。
    fn on_model(
        &self,
        (class, name): (&str, &str),
        object: &Type,
        from: Option<&str>,
        found: Option<Found<'a, Function>>,
    ) -> Option<Method<'a>> {
        match found {
            Some(found) if found.is_declared => {
                // 外からは見えないので、`__callStatic` か `__call` を通る。
                if is_scope(&found) && !self.is_inside(from, &found) {
                    return Some(self.scope(found, &self.query(class)));
                }
                let mut method = Method::declared(found, object);
                method.returned = self
                    .relation(&method.found, object)
                    .filter(|r#type| *r#type != method.found.r#type)
                    .or_else(|| self.custom_query(class, &method.found))
                    .or_else(|| self.custom_get(class, &method.found));
                Some(method)
            }
            found => {
                let query = self.query(class);
                let builder = query.class_name()?;
                let forwarded = self.index.method(builder, name);
                self.on_builder((builder, name), &query, Some(class), forwarded)
                    .or_else(|| found.map(|found| Method::declared(found, object)))
            }
        }
    }

    /// クラス `from` の中から、`protected` のメソッドを使えるか。
    fn is_inside(&self, from: Option<&str>, found: &Found<Function>) -> bool {
        from.is_some_and(|from| {
            self.index.is_subclass(from, found.user) || self.index.is_subclass(found.user, from)
        })
    }

    /// モデルのクエリの型。
    fn query(&self, model: &str) -> Type {
        let class = self.custom_builder(model);
        Type::Class {
            name: class.map_or_else(|| BUILDER.into(), Clone::clone),
            arguments: vec![Type::class(model)],
        }
    }

    /// モデルの決めた、独自の Builder。
    fn custom_builder(&self, model: &str) -> Option<&'a Arc<str>> {
        if let Some(builder) = self.builders.borrow().get(model) {
            return Some(&self.index.class(builder.as_ref()?)?.name);
        }
        let builder = self.find_custom_builder(model);
        self.builders
            .borrow_mut()
            .insert(model.to_owned(), builder.cloned());
        builder
    }

    fn find_custom_builder(&self, model: &str) -> Option<&'a Arc<str>> {
        let class = |name: &str| Some(&self.index.class(name)?.name);
        let written = self.facts(model).find_map(|facts| facts.builder.as_ref());
        if let Some(written) = written.filter(|name| ***name != *BUILDER) {
            return class(written);
        }
        let made = self.declared(model, "newEloquentBuilder")?;
        class(made.r#type.class_name()?).filter(|name| ***name != *BUILDER)
    }

    /// `query()` など、宣言では `Builder` としか書かれていないメソッドの、独自の Builder。
    fn custom_query(&self, model: &str, found: &Found<Function>) -> Option<Type> {
        let returns_query = matches!(&found.r#type,
            Type::Class { name, .. } if **name == *BUILDER)
            && *found.owner.name == *MODEL;
        (returns_query && self.custom_builder(model).is_some()).then(|| self.query(model))
    }

    /// Builder か関係が扱うモデル。
    fn model_of(&self, object: &Type) -> Option<Arc<str>> {
        let Type::Class { name, arguments } = object else {
            return None;
        };
        let is_base = |name: &str| [BUILDER, RELATION].contains(&name);
        let index = self.index;
        let found = index.find_arguments(name, arguments, &is_base);
        // `@extends` を書いていない独自の Builder には、[`Self::query`] がモデルを付けている。
        let model = found.as_ref().unwrap_or(arguments).first();
        model?.class_name().cloned()
    }

    /// Builder と関係のメソッド。自身にないものは、スコープ、`Query\Builder` の順に探される。
    fn on_builder(
        &self,
        (class, name): (&str, &str),
        object: &Type,
        model: Option<&str>,
        found: Option<Found<'a, Function>>,
    ) -> Option<Method<'a>> {
        let is_own = |owner: &str| self.index.is_subclass(class, owner);
        match found {
            Some(found) if found.is_declared && is_own(&found.owner.name) => {
                let mut method = Method::declared(found, object);
                method.returned = model.and_then(|model| self.custom_get(model, &method.found));
                Some(method)
            }
            found => {
                if let Some(scope) = model.and_then(|model| self.scope_named(model, name)) {
                    return Some(self.scope(scope, object));
                }
                // 関係は、相手のモデルの Builder に渡す。
                let custom = model.and_then(|model| self.custom_builder(model));
                if let Some(found) = custom.and_then(|class| self.declared(class, name))
                    && *found.owner.name != *QUERY
                {
                    return Some(self.forwarded(found, object, model));
                }
                match found {
                    Some(found) => {
                        let mut method = self.forwarded(found, object, model);
                        if *method.found.owner.name != *BUILDER
                            && self.index.is_subclass(QUERY, &method.found.owner.name)
                            && !self.index.is_subclass(BUILDER, &method.found.owner.name)
                            && !self.passes_through(name)
                        {
                            // `Query\Builder` の結果は捨てて、自分自身を返す。
                            method.returned = Some(object.clone());
                        }
                        Some(method)
                    }
                    // `SoftDeletes` の `withTrashed` など、モデルの `@method` だけにあるもの。
                    None => {
                        let model = model?;
                        let found = self.index.method(model, name)?;
                        let object = Type::class(model);
                        (!found.is_declared).then(|| Method::declared(found, &object))
                    }
                }
            }
        }
    }

    /// `object` にないので、`Builder` のものとして呼ばれるメソッド。
    fn forwarded(
        &self,
        found: Found<'a, Function>,
        object: &Type,
        model: Option<&str>,
    ) -> Method<'a> {
        let mut method = Method::declared(found, object);
        let is_relation = |class: &Arc<str>| self.kind(class) == Kind::Relation;
        if object.class_name().is_some_and(is_relation) {
            // 相手のモデルのクエリで動く。クエリ自身を返すものは、関係自身を返す。
            method.object = model.map_or_else(|| Type::class(BUILDER), |model| self.query(model));
            let written = &method.found.r#type;
            let bound = written.bind(&Type::class(method.found.user), object);
            method.returned = Some(bound).filter(|bound| bound != written);
        }
        if let Some(collection) = model.and_then(|model| self.custom_get(model, &method.found)) {
            method.returned = Some(collection);
        }
        method
    }

    /// `get()` など、宣言では `Collection` としか書かれていないメソッドの、独自のコレクション。
    fn custom_get(&self, model: &str, found: &Found<Function>) -> Option<Type> {
        let returns_models = matches!(&found.r#type,
            Type::Class { name, .. } if **name == *COLLECTION)
            && found.owner.name.starts_with(ELOQUENT);
        returns_models.then(|| self.collection(model).map(|class| Type::class(class)))?
    }

    /// `Builder` が、`Query\Builder` の結果をそのまま返すメソッドか。
    fn passes_through(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.facts(BUILDER)
            .any(|facts| facts.passthru.iter().any(|passed| **passed == *name))
    }

    /// 呼ぶときの名前が `name` のスコープ。
    fn scope_named(&self, model: &str, name: &str) -> Option<Found<'a, Function>> {
        self.declared(model, &format!("scope{name}"))
            .or_else(|| self.declared(model, name).filter(is_scope))
    }

    /// スコープを `query` で呼ぶ。最初の引数は Laravel が渡し、何も返さなければ `query` を返す。
    fn scope(&self, found: Found<'a, Function>, query: &Type) -> Method<'a> {
        let returns_query = |r#type: &Type| match r#type {
            // 戻り値を書いていないスコープも、クエリか何も返さないことになっている。
            Type::Missing | Type::Mixed | Type::Void | Type::Null => true,
            Type::Class { name, .. } => {
                **name == *QUERY || matches!(self.kind(name), Kind::Builder | Kind::Relation)
            }
            _ => false,
        };
        let value = found.r#type.clone().strip_null();
        let returned = if returns_query(&value) {
            query.clone()
        } else if found.r#type.is_nullable() {
            Type::known_union([value, query.clone()])
        } else {
            value
        };
        let model = Type::class(found.user);
        Method {
            returned: Some(returned.bind(&model, &model)),
            object: query.clone(),
            found,
            supplied: 1,
        }
    }

    // プロパティ。

    pub(super) fn property(&self, class: &str, name: &str, object: &Type) -> Option<Property> {
        let mut property = match self.wrapped(class) {
            Some(wrapped) => self.wrapped_property(&wrapped?, name)?,
            None => self.magic(class, name, object)?,
        };
        if property.r#type.has_placeholders() {
            property.r#type = Type::Missing;
        }
        Some(property)
    }

    /// 見えないプロパティを、`__get` が名前で読むクラスか。
    pub(super) fn reads_by_name(&self, class: &str) -> bool {
        self.kind(class) == Kind::Model || self.wrapped(class).is_some()
    }

    /// `Model::getAttribute` の探す順に探す。
    fn magic(&self, class: &str, name: &str, object: &Type) -> Option<Property> {
        if self.kind(class) != Kind::Model {
            return None;
        }
        let method = |found: &Found<Function>| Symbol::Method {
            class: found.owner.name.clone(),
            name: found.member.name.clone(),
        };
        // メソッドの名前は大文字と小文字を区別しないので、`full_name` を `FullName` にはしない。
        let joined = name.replace('_', "");
        if let Some(accessor) = self.added(class, &format!("get{joined}Attribute"))
            && !self.is_built_in(&accessor)
        {
            return Some(Property {
                symbol: Some(method(&accessor)),
                model: None,
                r#type: accessor.r#type.bind(object, object),
            });
        }
        if let Some(found) = self.added(class, &joined)
            && let Some(r#type) = attribute(&found)
        {
            return Some(Property {
                symbol: Some(method(&found)),
                model: None,
                r#type: r#type.bind(object, object),
            });
        }
        if let Some(cast) = self.cast(class, name) {
            return Some(Property {
                symbol: None,
                model: Some(class.into()),
                r#type: cast.map_or(Type::Missing, |cast| self.cast_type(cast)),
            });
        }
        if let Some(kind) = self.column(class, name) {
            return Some(Property {
                symbol: None,
                model: Some(class.into()),
                r#type: self.column_type(class, name, kind),
            });
        }
        let found = self.added(class, name)?;
        if self.is_built_in(&found) {
            return None;
        }
        let relation = self.relation(&found, object)?;
        Some(Property {
            symbol: Some(method(&found)),
            model: None,
            r#type: self.related(&found, &relation),
        })
    }

    /// モデル `class` の、宣言したメソッド `name`。`Model` そのものにしかなければ `None` のことがある。
    ///
    /// ほとんどの列にはアクセサーがない。読むたびに `Model` のトレイトまでたどらないように、どこにも宣言の
    /// ない名前を先に除く。
    fn added(&self, class: &str, name: &str) -> Option<Found<'a, Function>> {
        let is_written = self.added_names(class).contains(&name.to_ascii_lowercase());
        is_written.then(|| self.declared(class, name)).flatten()
    }

    /// [`Self::declared`] がモデル `class` で見つけうるメソッドの、小文字にした名前。`Model` そのもののものは除く。
    fn added_names(&self, class: &str) -> Rc<HashSet<String>> {
        if let Some(known) = self.added.borrow().get(class) {
            return known.clone();
        }
        let lineage = |class: &str| {
            let class = self.index.class(class).into_iter();
            class.flat_map(|class| self.index.lineage(class).map(|(class, _)| class))
        };
        let built_in: HashSet<&str> = lineage(MODEL).map(|class| &*class.name).collect();
        let mut seen: HashSet<&str> = HashSet::default();
        let mut names = HashSet::default();
        let mut pending: Vec<&Class> = lineage(class).collect();
        while let Some(class) = pending.pop() {
            if !seen.insert(&class.name) {
                continue;
            }
            if !built_in.contains(&*class.name) {
                let methods = class.methods.iter().map(|method| &method.name);
                let aliases = class.aliases.iter().map(|alias| &alias.alias);
                names.extend(methods.chain(aliases).map(|name| name.to_ascii_lowercase()));
            }
            let docs = class.documented.iter();
            let mixins = docs.flat_map(|docs| &docs.mixins);
            pending.extend(
                mixins
                    .filter_map(Type::class_name)
                    .flat_map(|name| lineage(name)),
            );
        }
        let names = Rc::new(names);
        self.added
            .borrow_mut()
            .insert(class.to_owned(), names.clone());
        names
    }

    /// `Model` そのもののメソッドか。関係やアクセサーとしては読まれない。
    fn is_built_in(&self, found: &Found<Function>) -> bool {
        self.index.is_subclass(MODEL, &found.owner.name)
    }

    /// 列 `name` の変換。変換の式が読めなければ `Some(None)`。
    fn cast(&self, class: &str, name: &str) -> Option<Option<&'a Cast>> {
        let find = |casts: &'a Casts| {
            // 後に書いたものが勝つ。
            let mut entries = casts.entries.iter().rev();
            let (_, cast) = entries.find(|(key, _)| **key == *name)?;
            Some(cast.as_ref())
        };
        for casts in self.facts(class).filter_map(|f| f.casts_method.as_ref()) {
            if let Some(found) = find(casts) {
                return Some(found);
            }
            if !casts.extends {
                break;
            }
        }
        // 子の `$casts` は、親のものを置き換える。
        self.facts(class)
            .find_map(|f| f.casts.as_ref())
            .and_then(find)
    }

    /// 変換した値の型。列に null が入るかは索引から分からないので、いつも null を含める。
    fn cast_type(&self, cast: &Cast) -> Type {
        // `Model` のメソッドの型は、Laravel のソースのもの。
        let model = |method: &str| {
            let found = self.declared(MODEL, method);
            found.map_or(Type::Missing, |found| found.r#type)
        };
        let r#type = match cast {
            Cast::Name(name) => {
                let name = name.to_ascii_lowercase();
                let (kind, format) = name.split_once(':').unwrap_or((&name, ""));
                match (kind.trim(), format) {
                    ("int" | "integer" | "timestamp", _) => Type::Int,
                    ("real" | "float" | "double", _) => Type::Float,
                    ("bool" | "boolean", _) => Type::Bool,
                    ("string" | "decimal" | "hashed", _) | ("encrypted", "") => Type::String,
                    ("array" | "json", _) | ("encrypted", "array" | "json") => {
                        Type::array_of(Type::Missing)
                    }
                    ("object", _) | ("encrypted", "object") => Type::Object,
                    ("collection", _) | ("encrypted", "collection") => {
                        Type::class("Illuminate\\Support\\Collection")
                    }
                    ("date", _) => model("asDate"),
                    ("datetime", _) => model("asDateTime"),
                    ("immutable_date" | "immutable_datetime", _) => {
                        let date = model("asDateTime");
                        let date = date.class_name();
                        let method = date.and_then(|date| self.declared(date, "toImmutable"));
                        method.map_or(Type::Missing, |method| method.r#type)
                    }
                    _ => Type::Missing,
                }
            }
            Cast::Class(name) => match self.index.class(name) {
                Some(class) if class.kind == ClassKind::Enum => Type::class(&class.name),
                Some(class) => self.cast_by(class),
                None => Type::Missing,
            },
        };
        if r#type.is_defined() {
            nullable(r#type)
        } else {
            r#type
        }
    }

    /// 変換のクラスが返す値の型。
    fn cast_by(&self, class: &'a Class) -> Type {
        let argument = |r#type: &Type| match r#type {
            Type::Class { name, arguments } if **name == *CASTS_ATTRIBUTES => arguments
                .first()
                .filter(|argument| !argument.has_placeholders())
                .cloned(),
            _ => None,
        };
        // `Castable` は、変換するクラスを `castUsing` で返す。
        if let Some(using) = self.declared(&class.name, "castUsing") {
            return argument(&using.r#type).unwrap_or(Type::Missing);
        }
        let docs = class.documented.iter().flat_map(|docs| &docs.ancestors);
        if let Some(documented) = docs.into_iter().find_map(argument) {
            return documented;
        }
        let get = self.declared(&class.name, "get");
        let get = get.filter(|get| *get.owner.name != *CASTS_ATTRIBUTES);
        get.map_or(Type::Missing, |get| match get.r#type.strip_null() {
            Type::Mixed => Type::Missing,
            other => other,
        })
    }

    /// 関係を返すメソッドの型に、中身から分かる相手のモデルを補ったもの。
    fn relation(&self, found: &Found<Function>, object: &Type) -> Option<Type> {
        let facts = found.owner.framework.as_ref();
        let written = facts.and_then(|facts| {
            let mut relations = facts.relations.iter();
            relations.find(|relation| relation.method == found.member.name)
        });
        let declared = found.r#type.bind(object, object).strip_null();
        let class = match &declared {
            Type::Class { name, arguments } if self.kind(name) == Kind::Relation => {
                if !arguments.is_empty() && !declared.has_placeholders() {
                    return Some(declared);
                }
                name.clone()
            }
            Type::Missing | Type::Mixed => {
                let made = self.declared(MODEL, &written?.kind)?;
                made.r#type.class_name()?.clone()
            }
            _ => return None,
        };
        let related = written.and_then(|relation| {
            let morph = (*relation.kind == *"morphTo").then_some(MODEL);
            let related = relation.related.as_deref().or(morph)?;
            Some(Type::class(&self.index.class(related)?.name))
        });
        Some(Type::Class {
            arguments: match related {
                // 2 つめの型引数は、途中のモデル。
                Some(related) if class.ends_with("Through") => vec![related],
                Some(related) => vec![related, object.clone()],
                None => Vec::new(),
            },
            name: class,
        })
    }

    /// 関係 `relation` を返すメソッドを、プロパティとして読んだ値。
    fn related(&self, found: &Found<Function>, relation: &Type) -> Type {
        let Type::Class { name, arguments } = relation else {
            return Type::Missing;
        };
        let is = |classes: &[&str]| {
            classes
                .iter()
                .any(|base| self.index.is_subclass(name, base))
        };
        let related = arguments.first();
        if is(&TO_MANY) {
            let custom = related.and_then(|related| self.collection(related.class_name()?));
            return custom.map_or_else(
                || Type::Class {
                    name: COLLECTION.into(),
                    arguments: related.map_or_else(Vec::new, |r| vec![Type::Int, r.clone()]),
                },
                |custom| Type::class(custom),
            );
        }
        let facts = found.owner.framework.as_ref();
        let mut relations = facts.iter().flat_map(|facts| &facts.relations);
        let has_default = relations.any(|r| r.method == found.member.name && r.has_default);
        match related {
            Some(related) if is(&TO_ONE) && has_default => related.clone(),
            Some(related) if is(&TO_ONE) => nullable(related.clone()),
            _ => Type::Missing,
        }
    }

    /// モデルの決めた、独自のコレクション。
    fn collection(&self, model: &str) -> Option<&'a Arc<str>> {
        let class = |name: &str| Some(&self.index.class(name)?.name);
        let written = self
            .facts(model)
            .find_map(|facts| facts.collection.as_ref());
        if let Some(written) = written.filter(|name| ***name != *COLLECTION) {
            return class(written);
        }
        let made = self.declared(model, "newCollection")?;
        class(made.r#type.class_name()?).filter(|name| ***name != *COLLECTION)
    }

    // メンバーの一覧。名前だけを集める。行き先は、1 つずつの名前に答える規則で決めるので、答えのない名前を
    // 含んでもよい。

    pub(super) fn method_names(
        &self,
        (class, object): (&str, &Type),
        through_instance: bool,
        from: Option<&str>,
        wanted: &dyn Fn(&str) -> bool,
    ) -> Vec<String> {
        let mut names = Vec::new();
        match self.kind(class) {
            Kind::Facade if !through_instance => {
                for behind in self.behind(class) {
                    names.extend(self.public_methods(behind));
                }
            }
            Kind::Model => names.extend(self.query_methods(class)),
            Kind::Builder | Kind::Relation if through_instance => {
                if let Some(model) = self.model_of(object) {
                    names.extend(self.query_methods(&model));
                    // モデルの `@method` だけにあるもの。宣言のあるものには、規則が答えない。
                    names.extend(self.public_methods(&model));
                }
            }
            Kind::Resource if through_instance => {
                if let Some(wrapped) = self.wrapped(class).flatten() {
                    names.extend(self.public_methods(&wrapped));
                    if self.kind(&wrapped) == Kind::Model {
                        names.extend(self.query_methods(&wrapped));
                    }
                }
            }
            _ => {}
        }
        // 宣言のとおりに呼べるものを除く。
        names.retain(|name| {
            let is_written = |own: Found<Function>| is_public(&own) || self.is_inside(from, &own);
            wanted(name) && !self.declared(class, name).is_some_and(is_written)
        });
        names
    }

    /// モデルのクエリで呼べる、スコープと Builder のメソッドの名前。
    fn query_methods(&self, model: &str) -> Vec<String> {
        let members = self.index.members(model).into_iter();
        // `private` のものは、`Model` から呼べない。
        let methods =
            members.filter(|m| m.kind == MemberKind::Method && m.visibility != Visibility::Private);
        let scopes = methods.filter_map(|method| {
            let name = method.name;
            match strip_word(name, "scope") {
                Some(scope) => Some(lower_first(scope)),
                None => self
                    .declared(model, name)
                    .is_some_and(|found| is_scope(&found))
                    .then(|| name.to_string()),
            }
        });
        let mut names: Vec<_> = scopes.collect();
        if let Some(builder) = self.query(model).class_name() {
            names.extend(self.public_methods(builder));
        }
        names
    }

    fn public_methods(&self, class: &str) -> impl Iterator<Item = String> {
        let members = self.index.members(class).into_iter();
        let methods =
            members.filter(|m| m.kind == MemberKind::Method && m.visibility == Visibility::Public);
        let names = methods.map(|method| method.name.to_string());
        names.filter(|name| !name.starts_with("__"))
    }

    pub(super) fn property_names(&self, class: &str) -> Vec<String> {
        if let Some(wrapped) = self.wrapped(class) {
            return wrapped.map_or_else(Vec::new, |wrapped| self.wrapped_names(&wrapped));
        }
        if self.kind(class) != Kind::Model {
            return Vec::new();
        }
        let mut names = Vec::new();
        for method in self.index.members(class) {
            // `Model` そのもののメソッドは、関係やアクセサーとして読まれない。
            if method.kind != MemberKind::Method
                || method.visibility == Visibility::Private
                || self.index.is_subclass(MODEL, method.user)
            {
                continue;
            }
            let symbol = Symbol::Method {
                class: method.user.clone(),
                name: method.name.clone(),
            };
            // `full_name` と `fullName` のどちらでも読めるものは、列と同じ書き方だけにする。
            let other = self.other_names(&symbol).into_iter().next();
            names.push(other.unwrap_or_else(|| method.name.to_string()));
        }
        for facts in self.facts(class) {
            let casts = facts.casts_method.iter().chain(&facts.casts);
            let entries = casts.flat_map(|casts| &casts.entries);
            names.extend(entries.map(|(name, _)| name.to_string()));
        }
        if let Some(columns) = self.columns(class) {
            names.extend(columns.iter().map(|(name, _)| name.to_string()));
        }
        names
    }

    // 引数の値。

    /// `app('db')` や `App::make('db')` で作るもの。
    pub(super) fn returned(&self, called: &Symbol, arguments: &[Type]) -> Option<Type> {
        let Some(Type::StringLiteral(id)) = arguments.first() else {
            return None;
        };
        let makes = match called {
            Symbol::Function(name) => ["app", "resolve"].contains(&&**name),
            Symbol::Method { class, name } => {
                ["make", "makeWith", "get"].contains(&&**name)
                    && [APPLICATION, "Illuminate\\Container\\Container"]
                        .iter()
                        .any(|container| self.index.is_subclass(container, class))
            }
            _ => false,
        };
        if !makes {
            return None;
        }
        self.made(id).map(|class| Type::class(class))
    }

    /// `@inject('変数', 'サービス')`。
    pub(super) fn injected(
        &self,
        directive: &[u8],
        arguments: &[Type],
    ) -> Option<(Arc<str>, Type)> {
        let [Type::StringLiteral(name), service, ..] = arguments else {
            return None;
        };
        if !directive.eq_ignore_ascii_case(b"@inject") {
            return None;
        }
        let made = match service {
            Type::ClassString(Some(class)) => Some(Type::class(class)),
            Type::StringLiteral(id) => self.made(id).map(|class| Type::class(class)),
            _ => None,
        };
        Some((name.clone(), made.unwrap_or_default()))
    }

    pub(super) fn names_in(
        &self,
        call: &Call,
        called: Option<&Symbol>,
        receiver: &Type,
        from: Option<&str>,
        names: &NameScope,
    ) -> Names {
        let mut written = Names::default();
        let Some(name) = method_name(call) else {
            return written;
        };
        let name = name.to_lowercase();
        let arguments = &call.get_argument_list().arguments;
        self.members_in(call, &name, called, receiver, &mut written);
        self.columns_in(call, &name, called, receiver, &mut written);
        self.actions_named_in(call, &name, (receiver, from), names, &mut written);
        let is_router = |r#type: &Type| {
            let class = r#type.class_name();
            class.is_some_and(|class| ROUTERS.contains(&&**class))
        };
        if is_router(receiver) {
            if name == "group"
                && let Some(controller) = controller(call, names)
            {
                for argument in arguments {
                    self.actions_in(
                        Node::Expression(argument.value()),
                        &controller,
                        names,
                        &mut written.found,
                    );
                }
            }
            if let Some(action) = action(call, &name) {
                written.found.extend(self.action(action, names));
            }
        }
        written
    }

    /// `[PostController::class, 'index']` か `'App\Http\Controllers\PostController@index'`。
    fn action(&self, value: &Expression, names: &NameScope) -> Option<(TextRange, Symbol)> {
        let mut elements = match value {
            Expression::Array(array) => array.elements.iter(),
            Expression::LegacyArray(array) => array.elements.iter(),
            Expression::Literal(Literal::String(string)) => {
                let (written, start) = content(string)?;
                let (class, method) = written.split_once('@')?;
                let range = TextRange::at(start + class.len() + 1, method.len());
                return self.controller_method(class, method, range);
            }
            _ => return None,
        };
        let (Some(ArrayElement::Value(class)), Some(ArrayElement::Value(method)), None) =
            (elements.next(), elements.next(), elements.next())
        else {
            return None;
        };
        let class = class_constant(class.value, names)?;
        self.string_method(&class, method.value)
    }

    fn string_method(&self, class: &str, value: &Expression) -> Option<(TextRange, Symbol)> {
        let Expression::Literal(Literal::String(string)) = value else {
            return None;
        };
        let (method, start) = content(string)?;
        self.controller_method(class, &method, TextRange::at(start, method.len()))
    }

    fn controller_method(
        &self,
        class: &str,
        method: &str,
        range: TextRange,
    ) -> Option<(TextRange, Symbol)> {
        let found = self.declared(class.trim_start_matches('\\'), method)?;
        let symbol = Symbol::Method {
            class: found.owner.name.clone(),
            name: found.member.name.clone(),
        };
        Some((range, symbol))
    }

    /// `Route::controller(X::class)->group(...)` の中の、メソッドの名前だけの処理。
    fn actions_in(
        &self,
        node: Node,
        class: &str,
        names: &NameScope,
        found: &mut Vec<(TextRange, Symbol)>,
    ) {
        let call = match node {
            Node::Call(call) => Some(call),
            _ => None,
        };
        if let Some(call) = call
            && let Some(name) = method_name(call)
        {
            // 内側の `controller` が優先される。
            if name.eq_ignore_ascii_case("group") && controller(call, names).is_some() {
                return;
            }
            if self.starts_from_route(call, names)
                && let Some(action) = action(call, &name.to_lowercase())
            {
                found.extend(self.string_method(class, action));
            }
        }
        node.visit_children(|child| self.actions_in(child, class, names, found));
    }

    /// `Route::get(...)` や `Route::prefix(...)->get(...)` か。
    fn starts_from_route(&self, call: &Call, names: &NameScope) -> bool {
        match call {
            Call::StaticMethod(call) => {
                let Expression::Identifier(name) = call.class else {
                    return false;
                };
                let class = names.class(name);
                let class = self.alias(&class).map_or(&*class, |class| &**class);
                ROUTERS.contains(&class)
            }
            Call::Method(call) => match call.object {
                Expression::Call(call) => self.starts_from_route(call, names),
                _ => false,
            },
            Call::NullSafeMethod(_) | Call::Function(_) => false,
        }
    }

    // 参照の検索。

    /// トレイトは、どのモデルで使うか分からない。
    fn can_be_model(&self, class: &Class) -> bool {
        class.kind == ClassKind::Trait || self.kind(&class.name) == Kind::Model
    }

    pub(super) fn other_names(&self, symbol: &Symbol) -> Vec<String> {
        let Symbol::Method { class, name } = symbol else {
            return Vec::new();
        };
        let class = self.index.class(class);
        if !class.is_some_and(|class| self.can_be_model(class)) {
            return Vec::new();
        }
        if let Some(scope) = strip_word(name, "scope") {
            return vec![lower_first(scope)];
        }
        let accessor = ["get", "set"]
            .iter()
            .find_map(|prefix| strip_word(name, prefix)?.strip_suffix("Attribute"))
            .filter(|accessor| !accessor.is_empty());
        let is_attribute = || {
            let found = class.and_then(|class| self.declared(&class.name, name));
            found.is_some_and(|found| attribute(&found).is_some())
        };
        let Some(accessor) = accessor.or_else(|| is_attribute().then_some(name)) else {
            return Vec::new();
        };
        let mut names = vec![snake(accessor), lower_first(accessor)];
        names.dedup();
        names.retain(|other| other != &**name);
        names
    }
}

fn is_public(found: &Found<Function>) -> bool {
    !found.member.private && !found.member.protected
}

/// `#[Scope]` を付けたメソッドか。
fn is_scope(found: &Found<Function>) -> bool {
    let facts = found.owner.framework.as_ref();
    facts.is_some_and(|facts| facts.scopes.contains(&found.member.name))
}

/// `Attribute` を返すメソッドなら、読んだときの型。
fn attribute(found: &Found<Function>) -> Option<Type> {
    match &found.r#type {
        Type::Class { name, arguments } if **name == *ATTRIBUTE => {
            let get = arguments.first().cloned();
            // 書くためだけのもの（`Attribute<never, string>`）は、列の値になる。
            Some(get.filter(|get| *get != Type::Never).unwrap_or_default())
        }
        _ => None,
    }
}

fn nullable(r#type: Type) -> Type {
    Type::join([r#type, Type::Null])
}

fn method_name(call: &Call) -> Option<String> {
    let selector = match call {
        Call::Function(_) => return None,
        Call::Method(call) => &call.method,
        Call::NullSafeMethod(call) => &call.method,
        Call::StaticMethod(call) => &call.method,
    };
    match selector {
        ClassLikeMemberSelector::Identifier(name) => Some(text(name.value)),
        _ => None,
    }
}

/// 経路を登録する呼び出しの、処理を渡す引数。
fn action<'a>(call: &'a Call<'a>, name: &str) -> Option<&'a Expression<'a>> {
    let (_, position) = TAKES_ACTION.iter().find(|(method, _)| *method == name)?;
    let argument = call.get_argument_list().arguments.iter().nth(*position)?;
    argument.is_positional().then(|| argument.value())
}

/// `group` を呼ぶ前に `controller(X::class)` で決めたクラス。
fn controller(call: &Call, names: &NameScope) -> Option<String> {
    if method_name(call)?.eq_ignore_ascii_case("controller") {
        let first = call.get_argument_list().arguments.iter().next()?;
        return class_constant(first.value(), names);
    }
    match call {
        Call::Method(call) => match call.object {
            Expression::Call(call) => controller(call, names),
            _ => None,
        },
        _ => None,
    }
}

fn class_constant(value: &Expression, names: &NameScope) -> Option<String> {
    let Expression::Access(Access::ClassConstant(access)) = value else {
        return None;
    };
    match (access.class, &access.constant) {
        (Expression::Identifier(class), ClassLikeConstantSelector::Identifier(name))
            if name.value.eq_ignore_ascii_case(b"class") =>
        {
            Some(names.class(class))
        }
        _ => None,
    }
}

/// 単語 `prefix` の後の部分。
fn strip_word<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = name.strip_prefix(prefix)?;
    rest.starts_with(|first: char| first.is_uppercase())
        .then_some(rest)
}

fn lower_first(name: &str) -> String {
    let mut chars = name.chars();
    let first = chars.next().into_iter().flat_map(char::to_lowercase);
    first.chain(chars.as_str().chars()).collect()
}

/// Blade の `directive` のブロックの中だけで使える変数。
pub(super) fn given(directive: &[u8]) -> Option<(&'static str, Type)> {
    Some(match &*directive.to_ascii_lowercase() {
        b"@foreach" | b"@forelse" => ("loop", Type::class("stdClass")),
        b"@error" => ("message", Type::String),
        b"@session" | b"@context" => ("value", Type::Mixed),
        _ => return None,
    })
}
