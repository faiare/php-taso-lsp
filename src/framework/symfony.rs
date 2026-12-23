//! Doctrine と Symfony の規則。
//!
//! Doctrine は Symfony なしでも使われるので、分けて判定する。仕組みは、それぞれのソースのとおりにたどる。

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mago_syntax::cst::{
    Access, Argument, ArgumentList, ArrayElement, Attribute, AttributeList, Call,
    ClassLikeConstantSelector, ClassLikeMember, ClassLikeMemberSelector, Expression, Literal,
    MethodBody, Node, PartialArgument, Property,
};

use super::facts::{
    ClassFacts, Entity, UserProvider, elements, entries, security_extension, security_settings,
    user_providers,
};
use super::{Method, Names as Written};
use crate::index::{Class, Index};
use crate::infer::{Role, Symbol};
use crate::names::{NameScope, text, variable_name};
use crate::parse::TextRange;
use crate::types::Type;

const ENTITY_REPOSITORY: &str = "Doctrine\\ORM\\EntityRepository";
const SERVICE_REPOSITORY: &str =
    "Doctrine\\Bundle\\DoctrineBundle\\Repository\\ServiceEntityRepository";
const OBJECT_REPOSITORY: &str = "Doctrine\\Persistence\\ObjectRepository";
const MAPPING: &str = "Doctrine\\ORM\\Mapping\\";
const UNIQUE_ENTITY: &str = "Symfony\\Bridge\\Doctrine\\Validator\\Constraints\\UniqueEntity";
const MAP_ENTITY: &str = "Symfony\\Bridge\\Doctrine\\Attribute\\MapEntity";

const CONTROLLER: &str = "Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController";
const CONTAINER: &str = "Psr\\Container\\ContainerInterface";
const COMMAND: &str = "Symfony\\Component\\Console\\Command\\Command";
const SUBSCRIBER: &str = "Symfony\\Component\\EventDispatcher\\EventSubscriberInterface";
const FORM: &str = "Symfony\\Component\\Form\\FormInterface";
const FORM_BUILDER: &str = "Symfony\\Component\\Form\\FormBuilderInterface";
/// `FormFactoryInterface` と `FormFactory`。
const FORM_FACTORY: &str = "Symfony\\Component\\Form\\FormFactory";
const FORM_FLOW: &str = "Symfony\\Component\\Form\\Flow\\FormFlowTypeInterface";
const CONFIGURATOR: &str = "Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\";

/// 条件や並び順のキーが、エンティティのプロパティの名前になるメソッドの引数。
const TAKES_FIELDS: [(&str, &[(&str, usize)]); 3] = [
    ("findBy", &[("criteria", 0), ("orderBy", 1)]),
    ("findOneBy", &[("criteria", 0), ("orderBy", 1)]),
    ("count", &[("criteria", 0)]),
];

/// `method` に、付けたクラスのメソッドの名前を渡す属性。
const TAKES_METHOD: [&str; 2] = [
    "Symfony\\Component\\EventDispatcher\\Attribute\\AsEventListener",
    "Doctrine\\Bundle\\DoctrineBundle\\Attribute\\AsEntityListener",
];

/// 最初の引数が、コントローラーか、`#[Route]` を付けたメソッドの経路の別名（`クラス::メソッド`）になる
/// メソッドと、その宣言のある所。
const TAKES_CONTROLLER: [(&str, &str); 5] = [
    ("controller", "Symfony\\Component\\Routing\\Loader\\"),
    ("forward", CONTROLLER),
    ("generateUrl", CONTROLLER),
    ("redirectToRoute", CONTROLLER),
    ("generate", "Symfony\\Component\\Routing\\Generator\\"),
];

/// `Application::getDefaultHelperSet` の作るもの。
const HELPERS: [(&str, &str); 4] = [
    (
        "formatter",
        "Symfony\\Component\\Console\\Helper\\FormatterHelper",
    ),
    (
        "debug_formatter",
        "Symfony\\Component\\Console\\Helper\\DebugFormatterHelper",
    ),
    (
        "process",
        "Symfony\\Component\\Console\\Helper\\ProcessHelper",
    ),
    (
        "question",
        "Symfony\\Component\\Console\\Helper\\QuestionHelper",
    ),
];

type Names = Vec<(TextRange, Symbol)>;

pub(super) struct Doctrine<'a> {
    index: &'a Index,
}

impl<'a> Doctrine<'a> {
    pub(super) fn of(index: &'a Index) -> Option<Self> {
        index.class(ENTITY_REPOSITORY)?;
        Some(Self { index })
    }

    /// `@extends` を書いていないリポジトリでも、扱うエンティティで型引数を決める。
    pub(super) fn bind(&self, method: &mut Method, object: &Type) {
        let owner = &method.found.owner.name;
        if ![ENTITY_REPOSITORY, SERVICE_REPOSITORY].contains(&&**owner)
            || self.documented_entity(object).is_some()
        {
            return;
        }
        if let Some(entity) = self.managed(object) {
            method.object = Type::Class {
                name: owner.clone(),
                arguments: vec![Type::class(&entity)],
            };
        }
    }

    /// `getRepository(Book::class)`。
    pub(super) fn returned(&self, called: &Symbol, arguments: &[Type]) -> Option<Type> {
        let (Symbol::Method { class, name }, Some(Type::ClassString(Some(entity)))) =
            (called, arguments.first())
        else {
            return None;
        };
        if &**name != "getRepository" || !class.starts_with("Doctrine\\") {
            return None;
        }
        let entity = self.index.class(entity)?;
        let managed = vec![Type::class(&entity.name)];
        let Some(repository) = self.repository(entity)? else {
            return Some(Type::Class {
                name: ENTITY_REPOSITORY.into(),
                arguments: managed,
            });
        };
        let repository = Type::class(&self.index.class(repository)?.name);
        if self.entity(&repository).is_some() {
            return Some(repository);
        }
        // どのエンティティのものか書いていないリポジトリには、型引数として付けておく。
        Some(Type::Class {
            name: repository.class_name()?.clone(),
            arguments: managed,
        })
    }

    /// 属性の決めた、`class` のリポジトリ。エンティティだと分からなければ `None`。
    fn repository(&self, class: &'a Class) -> Option<Option<&'a Arc<str>>> {
        let entity = |class: &'a Class| class.framework.as_ref()?.entity.as_ref();
        let own: &Entity = entity(class)?;
        if own.repository.is_some() {
            return Some(own.repository.as_ref());
        }
        // 親が `#[MappedSuperclass]` の間だけ、親のものを引き継ぐ。
        let next = |class: &&'a Class| self.index.class(class.parents.first()?);
        let parents = std::iter::successors(next(&class), next).take(64);
        // 属性のない親は、対応付けに関わらない。
        let mut mapped = parents.filter_map(entity).take_while(|e| e.is_superclass);
        Some(mapped.find_map(|entity| entity.repository.as_ref()))
    }

    /// リポジトリの扱うエンティティ。
    fn entity(&self, repository: &Type) -> Option<Arc<str>> {
        self.documented_entity(repository)
            .or_else(|| self.managed(repository))
    }

    /// docblock の型引数で分かるもの。
    fn documented_entity(&self, repository: &Type) -> Option<Arc<str>> {
        let Type::Class { name, arguments } = repository else {
            return None;
        };
        let is_base = |name: &str| [ENTITY_REPOSITORY, OBJECT_REPOSITORY].contains(&name);
        let found = self.index.find_arguments(name, arguments, &is_base)?;
        found.first()?.class_name().cloned()
    }

    /// [`Self::returned`] が付けたものか、コンストラクターに書かれたもの。
    fn managed(&self, repository: &Type) -> Option<Arc<str>> {
        let Type::Class { name, arguments } = repository else {
            return None;
        };
        if !self.index.is_subclass(name, OBJECT_REPOSITORY) {
            return None;
        }
        let given = arguments.first().and_then(Type::class_name);
        given
            .or_else(|| facts(self.index, name).find_map(|facts| facts.managed.as_ref()))
            .cloned()
    }

    /// `findBy(['title' => ...], ['id' => 'ASC'])` のキー。
    pub(super) fn names_in(&self, call: &Call, receiver: &Type, written: &mut Written) {
        let Some(method) = method_name(call) else {
            return;
        };
        let mut methods = TAKES_FIELDS.iter();
        let Some((_, parameters)) =
            methods.find(|(name, _)| name.as_bytes().eq_ignore_ascii_case(method))
        else {
            return;
        };
        let receiver = receiver.clone().strip_null();
        let entity = self.entity(&receiver);
        // リポジトリと分かるか、何も分からないものだけ。
        let can_be_repository = match receiver.class_name() {
            Some(class) => self.index.is_subclass(class, OBJECT_REPOSITORY),
            None => !receiver.is_defined() || receiver == Type::Mixed,
        };
        if entity.is_none() && !can_be_repository {
            return;
        }
        for (name, position) in *parameters {
            if let Some(value) = passed(call.get_argument_list(), name, *position) {
                for (key, _) in pairs(value) {
                    if let Some(entity) = &entity {
                        written.found.extend(field(self.index, entity, key));
                    } else if let Some((name, start)) = content(key) {
                        written.mention(TextRange::at(start, name.len()), Role::Field, None);
                    }
                }
            }
        }
    }

    pub(super) fn names_in_class(
        &self,
        class: &str,
        attributes: &[AttributeList],
        members: &[ClassLikeMember],
        names: &NameScope,
        found: &mut Names,
    ) {
        for (name, attribute) in named(attributes, names) {
            if name == UNIQUE_ENTITY {
                self.unique_entity(class, attribute, names, found);
            } else if ["Index", "UniqueConstraint"]
                .iter()
                .any(|short| is_mapping(&name, short))
                && let Some(fields) = argument(self.index, &name, attribute, "fields")
            {
                let fields = values(fields);
                found.extend(fields.flat_map(|value| field(self.index, class, value)));
            }
        }
        for member in members {
            match member {
                ClassLikeMember::Property(property) => {
                    let (attributes, item) = match property {
                        Property::Plain(property) => {
                            (property.attribute_lists.as_slice(), property.items.first())
                        }
                        Property::Hooked(property) => {
                            (property.attribute_lists.as_slice(), Some(&property.item))
                        }
                    };
                    if let Some(item) = item {
                        let name = variable_name(item.variable());
                        self.association((class, &name), attributes, names, found);
                    }
                }
                ClassLikeMember::Method(method) => {
                    for parameter in &method.parameter_list.parameters {
                        if parameter.attribute_lists.is_empty() {
                            continue;
                        }
                        let attributes = parameter.attribute_lists.as_slice();
                        let name = variable_name(&parameter.variable);
                        if parameter.is_promoted_property() {
                            self.association((class, &name), attributes, names, found);
                        }
                        let method = text(method.name.value);
                        self.mapped((class, &method, &name), attributes, names, found);
                    }
                }
                _ => {}
            }
        }
    }

    /// `#[UniqueEntity]`。
    fn unique_entity(
        &self,
        class: &str,
        attribute: &Attribute,
        names: &NameScope,
        found: &mut Names,
    ) {
        let argument = |name: &str| argument(self.index, UNIQUE_ENTITY, attribute, name);
        let entity = match argument("entityClass") {
            Some(entity) => match class_written(entity, names, class) {
                Some(entity) => entity,
                None => return,
            },
            None => class.to_owned(),
        };
        let is_own = entity.eq_ignore_ascii_case(class);
        if let Some(fields) = argument("fields") {
            for (own, mapped) in pairs(fields) {
                found.extend(field(self.index, class, own));
                found.extend(field(self.index, &entity, mapped));
            }
            // キーのない名前は、付けたクラスとエンティティの両方のプロパティを指す。
            if is_own {
                let fields = values(fields);
                found.extend(fields.flat_map(|value| field(self.index, class, value)));
            }
        }
        if let Some(path) = argument("errorPath") {
            found.extend(field(self.index, class, path));
        }
        if let Some(ignored) = argument("ignoreNull").filter(|_| is_own) {
            let ignored = values(ignored);
            found.extend(ignored.flat_map(|value| field(self.index, class, value)));
        }
    }

    /// ほかのエンティティとの関係を表すプロパティの属性。
    fn association(
        &self,
        (class, property): (&str, &str),
        attributes: &[AttributeList],
        names: &NameScope,
        found: &mut Names,
    ) {
        let mapping: Vec<_> = named(attributes, names)
            .filter(|(name, _)| name.starts_with(MAPPING))
            .collect();
        let mut kinds = mapping.iter();
        let Some((kind, association)) = kinds.find(|(name, _)| {
            let kinds = ["OneToOne", "OneToMany", "ManyToOne", "ManyToMany"];
            kinds.iter().any(|kind| is_mapping(name, kind))
        }) else {
            return;
        };
        let written = argument(self.index, kind, association, "targetEntity");
        // 書いていなければ、型宣言のクラスになる。
        let target = match written {
            Some(written) => class_written(written, names, class),
            None => {
                let found = self.index.property(class, property);
                let declared = found.map(|found| found.r#type.strip_null());
                declared.and_then(|declared| Some(declared.class_name()?.to_string()))
            }
        };
        let Some(target) = target else {
            return;
        };
        for name in ["mappedBy", "inversedBy", "indexBy"] {
            if let Some(value) = argument(self.index, kind, association, name) {
                found.extend(field(self.index, &target, value));
            }
        }
        for (name, attribute) in &mapping {
            if is_mapping(name, "OrderBy")
                && let Some(order) = argument(self.index, name, attribute, "value")
            {
                let keys = pairs(order).map(|(key, _)| key);
                found.extend(keys.flat_map(|key| field(self.index, &target, key)));
            }
        }
    }

    /// 引数に付けた `#[MapEntity(mapping: ['経路の引数' => 'プロパティ'])]`。
    fn mapped(
        &self,
        (class, method, parameter): (&str, &str, &str),
        attributes: &[AttributeList],
        names: &NameScope,
        found: &mut Names,
    ) {
        let mut attributes = named(attributes, names);
        let Some((name, attribute)) = attributes.find(|(name, _)| name == MAP_ENTITY) else {
            return;
        };
        let entity = match argument(self.index, &name, attribute, "class") {
            Some(written) => class_written(written, names, class),
            None => self.index.method(class, method).and_then(|method| {
                let mut parameters = method.member.parameters.iter();
                let parameter = parameters.find(|p| *p.name == *parameter)?;
                let declared = parameter.r#type.clone().strip_null();
                Some(declared.class_name()?.to_string())
            }),
        };
        let Some(entity) = entity else {
            return;
        };
        if let Some(mapping) = argument(self.index, &name, attribute, "mapping") {
            let properties = pairs(mapping).map(|(_, property)| property);
            found.extend(properties.flat_map(|value| field(self.index, &entity, value)));
        }
    }
}

pub(super) struct Symfony<'a> {
    index: &'a Index,
    user: OnceCell<Option<Type>>,
}

impl<'a> Symfony<'a> {
    pub(super) fn of(index: &'a Index) -> Option<Self> {
        index.class(CONTROLLER)?;
        Some(Self {
            index,
            user: OnceCell::new(),
        })
    }

    /// フォームの値の型は、[`Self::form`] が `FormInterface` の型引数として付けたもの。
    pub(super) fn bind(&self, method: &mut Method, object: &Type) {
        if let Type::Class { name, arguments } = object
            && **name == *FORM
            && *method.found.owner.name == *FORM
            && &*method.found.member.name == "getData"
        {
            method.returned = arguments.first().cloned();
        }
    }

    pub(super) fn returned(&self, called: &Symbol, arguments: &[Type]) -> Option<Type> {
        let Symbol::Method { class, name } = called else {
            return None;
        };
        match (&**name, arguments) {
            // `$invalidBehavior` を渡すと、null になることがある。
            ("get", [Type::ClassString(Some(id))])
                if ["Symfony\\", "Psr\\"]
                    .iter()
                    .any(|own| class.starts_with(own))
                    && self.index.is_subclass(class, CONTAINER) =>
            {
                Some(Type::class(&self.index.class(id)?.name))
            }
            ("getUser", []) if **class == *CONTROLLER => self.user(),
            ("getHelper", [Type::StringLiteral(helper)]) if **class == *COMMAND => {
                let (_, class) = HELPERS.iter().find(|(name, _)| *name == &**helper)?;
                Some(Type::class(&self.index.class(class)?.name))
            }
            ("createForm", _) if **class == *CONTROLLER => self.form(arguments),
            ("create", _) if class.starts_with(FORM_FACTORY) => self.form(arguments),
            _ => None,
        }
    }

    /// `createForm(BookType::class, $book)` の作るフォーム。
    fn form(&self, arguments: &[Type]) -> Option<Type> {
        // オプションは `data_class` を変えられる。
        let (Type::ClassString(Some(class)), 1..=2) = (arguments.first()?, arguments.len()) else {
            return None;
        };
        if self.index.is_subclass(class, FORM_FLOW) {
            return None;
        }
        let data = match arguments.get(1) {
            Some(data) if data.clone().strip_null().class_name().is_some() => data.clone(),
            Some(Type::Null) | None => {
                // 送信されるまでは null。
                let data = facts(self.index, class).find_map(|facts| facts.data_class.as_ref())?;
                let data = Type::class(&self.index.class(data.as_ref()?)?.name);
                Type::Nullable(Box::new(data))
            }
            _ => return None,
        };
        Some(Type::Class {
            name: FORM.into(),
            arguments: vec![data],
        })
    }

    /// 設定に書かれた、ログインしている利用者のクラス。1 つに決まらなければ、分からないとする。
    fn user(&self) -> Option<Type> {
        let user = self.user.get_or_init(|| {
            let config = self.root()?.join("config");
            let files = self.index.paths().filter(|path| path.starts_with(&config));
            let files = files.filter_map(|path| self.index.file(path)?.framework.as_ref());
            let mut classes = files.flat_map(|file| &file.user_classes);
            let user = classes.next()?.as_ref()?;
            if classes.any(|other| other.as_ref() != Some(user)) {
                return None;
            }
            let user = Type::class(&self.index.class(user)?.name);
            Some(Type::Nullable(Box::new(user)))
        });
        user.clone()
    }

    /// アプリのディレクトリ。
    fn root(&self) -> Option<PathBuf> {
        let suffix = Path::new("vendor/symfony/framework-bundle/Controller/AbstractController.php");
        let (controller, _) = self.index.classes(CONTROLLER).next()?;
        let controller = controller?;
        if !controller.ends_with(suffix) {
            return None;
        }
        Some(controller.ancestors().nth(suffix.iter().count())?.into())
    }

    pub(super) fn names_in(
        &self,
        call: &Call,
        called: Option<&Symbol>,
        receiver: &Type,
        names: &NameScope,
        found: &mut Names,
    ) {
        let list = call.get_argument_list();
        // `App` は、設定を読むときに作られる別名なので、名前だけで決める。
        if let Call::StaticMethod(call) = call
            && let Expression::Identifier(class) = call.class
            && let Some("App" | "AppReference") = names.class(class).strip_prefix(CONFIGURATOR)
            && let Some(settings) = list.arguments.first()
        {
            let mut security = Vec::new();
            security_settings(settings.value(), &mut security);
            for settings in security {
                self.user_providers(settings, names, found);
            }
        }
        let Some(Symbol::Method { class, name }) = called else {
            return;
        };
        if let Call::Method(call) = call
            && class.starts_with(CONFIGURATOR)
            && let Some(settings) = security_extension(&call.method, list)
        {
            self.user_providers(settings, names, found);
        }
        let mut methods = TAKES_CONTROLLER.iter();
        if methods.any(|(method, owner)| **name == **method && class.starts_with(owner))
            && let Some(controller) = list.arguments.first()
        {
            let this = receiver.class_name().map_or("", |class| &**class);
            found.extend(self.controller(controller.value(), names, this));
        }
    }

    /// フォームのクラスの `$builder->add('title')`。`data_class` の値を、同じ名前で読み書きする。
    ///
    /// オプションとアクセサーで、違うプロパティにもなるので、断定しない。
    pub(super) fn fields_in(
        &self,
        call: &Call,
        called: Option<&Symbol>,
        from: Option<&str>,
        written: &mut Written,
    ) {
        if let Some(Symbol::Method { class, name }) = called
            && **class == *FORM_BUILDER
            && &**name == "add"
            && let Some(from) = from
            && let Some(Some(data)) =
                facts(self.index, from).find_map(|facts| facts.data_class.as_ref())
            && let Some(field) = passed(call.get_argument_list(), "child", 0)
            && let Some((name, start)) = content(field)
        {
            written.mention(TextRange::at(start, name.len()), Role::Field, Some(data));
        }
    }

    /// `['entity' => ['class' => Member::class, 'property' => 'email']]` の `email`。
    fn user_providers(&self, security: &Expression, names: &NameScope, found: &mut Names) {
        for provider in user_providers(security, names).into_iter().flatten() {
            let UserProvider { class, property } = provider;
            if let Some(property) = property {
                found.extend(field(self.index, &class, property));
            }
        }
    }

    /// `[BookController::class, 'show']`・`BookController::class.'::show'`・`'App\...\BookController::show'`。
    ///
    /// `this` は、`self` の指すクラス。
    fn controller(
        &self,
        value: &Expression,
        names: &NameScope,
        this: &str,
    ) -> Option<(TextRange, Symbol)> {
        if let Expression::Literal(Literal::String(string)) = value {
            let written = text(string.value?);
            let (class, method) = written.split_once("::")?;
            return self.method(class.trim_start_matches('\\'), method, value);
        }
        if let Expression::Binary(binary) = value {
            let class = class_constant(binary.lhs, names, this)?;
            let Expression::Literal(Literal::String(string)) = binary.rhs else {
                return None;
            };
            let written = text(string.value?);
            return self.method(&class, written.strip_prefix("::")?, binary.rhs);
        }
        let mut elements = elements(value);
        let (Some(ArrayElement::Value(class)), Some(ArrayElement::Value(method)), None) =
            (elements.next(), elements.next(), elements.next())
        else {
            return None;
        };
        let class = class_constant(class.value, names, this)?;
        let (written, _) = content(method.value)?;
        self.method(&class, &written, method.value)
    }

    /// `class` のメソッド `name`。`string` は、その名前で終わる文字列。
    fn method(&self, class: &str, name: &str, string: &Expression) -> Option<(TextRange, Symbol)> {
        let found = self.index.method(class, name).filter(|m| m.is_declared)?;
        let mut range = TextRange::of(string);
        range.end -= 1;
        let symbol = Symbol::Method {
            class: found.owner.name.clone(),
            name: found.member.name.clone(),
        };
        Some((range.last(name.len()), symbol))
    }

    pub(super) fn names_in_class(
        &self,
        class: &str,
        attributes: &[AttributeList],
        members: &[ClassLikeMember],
        names: &NameScope,
        found: &mut Names,
    ) {
        for (name, attribute) in named(attributes, names) {
            if TAKES_METHOD.contains(&&*name)
                && let Some(method) = argument(self.index, &name, attribute, "method")
            {
                found.extend(self.listener(class, method));
            }
        }
        for member in members {
            if let ClassLikeMember::Method(method) = member
                && method
                    .name
                    .value
                    .eq_ignore_ascii_case(b"getSubscribedEvents")
                && let MethodBody::Concrete(body) = &method.body
                && self.index.is_subclass(class, SUBSCRIBER)
            {
                self.subscribed(class, Node::Block(body), found);
            }
        }
    }

    fn listener(&self, class: &str, method: &Expression) -> Option<(TextRange, Symbol)> {
        let (name, _) = content(method)?;
        self.method(class, &name, method)
    }

    /// `getSubscribedEvents` の返す配列。値の読み方は `EventDispatcher::addSubscriber` と同じ。
    fn subscribed(&self, class: &str, node: Node, found: &mut Names) {
        // 中の関数の `return` は、別のもの。
        if matches!(
            node,
            Node::Closure(_) | Node::ArrowFunction(_) | Node::AnonymousClass(_)
        ) {
            return;
        }
        if let Node::Return(r#return) = node
            && let Some(events) = r#return.value
        {
            for (_, listeners) in pairs(events) {
                if let Some(method) = listener_method(listeners) {
                    found.extend(self.listener(class, method));
                } else {
                    let methods = values(listeners).filter_map(listener_method);
                    found.extend(methods.filter_map(|method| self.listener(class, method)));
                }
            }
            return;
        }
        node.visit_children(|child| self.subscribed(class, child, found));
    }
}

/// `'onSaved'`・`['onSaved', 10]`・`['method' => 'onSaved']` の、メソッドの名前。
fn listener_method<'a>(listener: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    if content(listener).is_some() {
        return Some(listener);
    }
    let mut named = entries(listener);
    let named = named.find(|(key, _)| key == "method");
    let method = named.map(|(_, method)| method);
    let method = method.or_else(|| values(listener).next())?;
    content(method).map(|_| method)
}

/// 自身・トレイト・親の順の、クラスに書かれたこと。
fn facts<'a>(index: &'a Index, class: &str) -> impl Iterator<Item = &'a ClassFacts> + use<'a> {
    let class = index.class(class).into_iter();
    let lineage = class.flat_map(|class| index.lineage(class));
    lineage.filter_map(|(class, _)| class.framework.as_deref())
}

/// `class` のプロパティの名前。`'address.city'` は、埋め込んだクラスのプロパティまでたどる。
fn field(index: &Index, class: &str, value: &Expression) -> Names {
    let mut found = Vec::new();
    let Some((path, mut start)) = content(value) else {
        return found;
    };
    let mut class: Arc<str> = class.into();
    for name in path.split('.') {
        let Some(property) = index.property(&class, name).filter(|p| p.is_declared) else {
            break;
        };
        let symbol = Symbol::Property {
            class: property.owner.name.clone(),
            name: property.member.name.clone(),
        };
        found.push((TextRange::at(start, name.len()), symbol));
        start += name.len() + 1;
        match property.r#type.strip_null().class_name() {
            Some(embedded) => class = embedded.clone(),
            None => break,
        }
    }
    found
}

/// 属性と、その完全な名前。
fn named<'a>(
    lists: &'a [AttributeList<'a>],
    names: &NameScope,
) -> impl Iterator<Item = (String, &'a Attribute<'a>)> {
    let attributes = lists.iter().flat_map(|list| list.attributes.iter());
    attributes.map(|attribute| (names.class(&attribute.name), attribute))
}

fn is_mapping(name: &str, short: &str) -> bool {
    name.strip_prefix(MAPPING) == Some(short)
}

/// 属性 `class` の引数 `name`。位置は、コンストラクターの宣言で決まる。
fn argument<'a>(
    index: &Index,
    class: &str,
    attribute: &'a Attribute<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    let arguments = &attribute.argument_list.as_ref()?.arguments;
    let named = arguments.iter().find_map(|argument| match argument {
        PartialArgument::Named(named) if named.name.value == name.as_bytes() => Some(named.value),
        _ => None,
    });
    named.or_else(|| {
        let constructor = index.method(class, "__construct")?;
        let mut parameters = constructor.member.parameters.iter();
        let position = parameters.position(|parameter| *parameter.name == *name)?;
        match arguments.iter().nth(position)? {
            PartialArgument::Positional(argument) => Some(argument.value),
            _ => None,
        }
    })
}

/// 呼び出しに名前か位置で渡した引数。
fn passed<'a>(
    list: &'a ArgumentList<'a>,
    name: &str,
    position: usize,
) -> Option<&'a Expression<'a>> {
    let mut arguments = list.arguments.iter().enumerate();
    arguments.find_map(|(at, argument)| match argument {
        Argument::Named(argument) => {
            (argument.name.value == name.as_bytes()).then_some(argument.value)
        }
        Argument::Positional(argument) => (at == position).then_some(argument.value),
    })
}

fn method_name<'a>(call: &'a Call<'a>) -> Option<&'a [u8]> {
    let selector = match call {
        Call::Function(_) => return None,
        Call::Method(call) => &call.method,
        Call::NullSafeMethod(call) => &call.method,
        Call::StaticMethod(call) => &call.method,
    };
    match selector {
        ClassLikeMemberSelector::Identifier(name) => Some(name.value),
        _ => None,
    }
}

/// 配列の、キーと値の組。
fn pairs<'a>(
    value: &'a Expression<'a>,
) -> impl Iterator<Item = (&'a Expression<'a>, &'a Expression<'a>)> {
    elements(value).filter_map(|element| match element {
        ArrayElement::KeyValue(element) => Some((element.key, element.value)),
        _ => None,
    })
}

/// 配列の、キーのない値。配列でなければ、その式。
fn values<'a>(value: &'a Expression<'a>) -> impl Iterator<Item = &'a Expression<'a>> {
    let single = content(value).map(|_| value);
    let listed = elements(value).filter_map(|element| match element {
        ArrayElement::Value(element) => Some(element.value),
        _ => None,
    });
    single.into_iter().chain(listed)
}

/// `Book::class` か、クラスの名前の文字列。
fn class_written(value: &Expression, names: &NameScope, this: &str) -> Option<String> {
    class_constant(value, names, this).or_else(|| match value {
        Expression::Literal(Literal::String(string)) => {
            Some(text(string.value?).trim_start_matches('\\').to_owned())
        }
        _ => None,
    })
}

fn class_constant(value: &Expression, names: &NameScope, this: &str) -> Option<String> {
    let Expression::Access(Access::ClassConstant(access)) = value else {
        return None;
    };
    let ClassLikeConstantSelector::Identifier(constant) = &access.constant else {
        return None;
    };
    if !constant.value.eq_ignore_ascii_case(b"class") {
        return None;
    }
    match access.class {
        Expression::Identifier(class) => Some(names.class(class)),
        Expression::Self_(_) | Expression::Static(_) => Some(this.to_owned()),
        _ => None,
    }
}

/// 文字列の中身と、その始まる位置。`\` などで綴りが値と違うものは除く。
fn content(value: &Expression) -> Option<(String, usize)> {
    let Expression::Literal(Literal::String(string)) = value else {
        return None;
    };
    let raw = string.raw.get(1..string.raw.len().checked_sub(1)?)?;
    let start = TextRange::of(string).start as usize + 1;
    (string.value? == raw).then(|| (text(raw), start))
}
