//! 宣言の要約に残らないが、フレームワークの規則が使うもの。
//!
//! 構文だけを読み、索引より下に置く。値は、書かれたままで分かるもの（文字列と `Foo::class`）だけを集める。

use std::sync::Arc;

use mago_syntax::cst::{
    Access, Argument, ArgumentList, ArrayElement, AttributeList, Block, Call,
    ClassLikeConstantSelector, ClassLikeMember, ClassLikeMemberSelector, Expression, ForeachTarget,
    Literal, Method, MethodBody, Node, PartialArgument, Property, PropertyItem, Statement,
    Variable,
};

use super::passed::Passed;
use super::schema::Operation;
use super::snapshot::Snapshot;
use super::views::Renderer;
use crate::hint::hint_type;
use crate::names::{NameScope, text, variable_name, written};

/// 名前と、それが指すクラスの組。
type Named = (Arc<str>, Arc<str>);

/// 1 つのクラスに書かれたこと。
#[derive(Debug, Default, PartialEq)]
pub struct ClassFacts {
    /// `getFacadeAccessor` の返す、容器の名前かクラス。
    pub accessor: Option<Arc<str>>,
    /// `Facade::defaultAliases` の、別名とクラス。
    pub aliases: Vec<Named>,
    /// 容器の名前（かクラス）と、それで作られるクラス。
    pub bindings: Vec<Named>,
    /// `$casts`。
    pub casts: Option<Casts>,
    /// `casts()`。`$casts` に重ねられる。
    pub casts_method: Option<Casts>,
    pub relations: Vec<Relation>,
    /// `#[Scope]` を付けたメソッド。
    pub scopes: Vec<Arc<str>>,
    /// `Eloquent\Builder` が結果をそのまま返す、`Query\Builder` のメソッド（小文字）。
    pub passthru: Vec<Arc<str>>,
    /// `#[UseEloquentBuilder]` か `$builder`。
    pub builder: Option<Arc<str>>,
    /// `#[CollectedBy]` か `$collectionClass`。
    pub collection: Option<Arc<str>>,
    pub entity: Option<Entity>,
    /// `ServiceEntityRepository` のコンストラクターに渡す、扱うエンティティ。
    pub managed: Option<Arc<str>>,
    /// モデルの `$table` か `getTable()` か `#[Table]`。書かれたままでは分からなければ `Some(None)`。
    pub table: Option<Option<Arc<str>>>,
    /// モデルの `$timestamps` か、同じ意味の属性。
    pub timestamps: Option<bool>,
    /// フォームの `data_class`。クラスの名前が読めないか、null なら `Some(None)`。
    pub data_class: Option<Option<Arc<str>>>,
}

/// `#[ORM\Entity]` か `#[ORM\MappedSuperclass]`。
#[derive(Debug, PartialEq)]
pub struct Entity {
    pub repository: Option<Arc<str>>,
    pub is_superclass: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Casts {
    /// 書かれたままでは値の分からないものは `None`。
    pub entries: Vec<(Arc<str>, Option<Cast>)>,
    /// `parent::casts()` を含む。
    pub extends: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cast {
    /// `Foo::class`。後ろに引数が続くこともある。
    Class(Arc<str>),
    /// `'datetime:Y-m-d'` など。
    Name(Arc<str>),
}

/// 中身から分かる関係（`return $this->hasMany(Comment::class);`）。
#[derive(Debug, PartialEq)]
pub struct Relation {
    pub method: Arc<str>,
    /// `hasMany` など、呼んだメソッド。
    pub kind: Arc<str>,
    /// 相手のモデル。`morphTo` などでは分からない。
    pub related: Option<Arc<str>>,
    /// 相手がなくても null にならない（`withDefault`）。
    pub has_default: bool,
}

/// 1 つのファイルに書かれたこと。[`Self::passed`] から後のもののほかは、設定のファイル（配列を返すだけのファイル）のもの。
#[derive(Debug, Default, PartialEq)]
pub struct FileFacts {
    /// `config/app.php` の `aliases`。
    pub aliases: Option<Aliases>,
    /// `bootstrap/cache/packages.php` の、パッケージの別名。
    pub package_aliases: Vec<Named>,
    /// `config/auth.php` の、利用者を取り出す方法の名前と、そのモデル。
    pub user_models: Vec<Named>,
    /// Symfony の `security` の設定の、利用者のクラス。エンティティでないものは `None`。
    pub user_classes: Vec<Option<Arc<str>>>,
    /// API リソースに渡した値。
    pub passed: Vec<Passed>,
    pub renderer: Option<Renderer>,
    /// マイグレーションの、表への操作。
    pub migration: Option<Vec<Operation>>,
    /// `schema:dump` の書き出したもの。
    pub snapshot: Option<Snapshot>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Aliases {
    pub entries: Vec<Named>,
    /// `Facade::defaultAliases()` に足している。
    pub extends_defaults: bool,
}

const MODEL_ATTRIBUTES: &str = "Illuminate\\Database\\Eloquent\\Attributes\\";

/// 関係を作るメソッド。ほかのメソッドの中身は残さないので、要約するときに名前で選ぶ。
const RELATIONS: [&str; 11] = [
    "hasOne",
    "hasOneThrough",
    "hasMany",
    "hasManyThrough",
    "belongsTo",
    "belongsToMany",
    "morphOne",
    "morphMany",
    "morphTo",
    "morphToMany",
    "morphedByMany",
];

/// クラスに書かれたことを集める。何もなければ `None`。
pub fn of_class<'a>(
    class: &str,
    parents: &[Arc<str>],
    attributes: &'a [AttributeList<'a>],
    members: &[ClassLikeMember],
    names: &NameScope,
) -> Option<Box<ClassFacts>> {
    let mut reader = Reader {
        class,
        names,
        facts: ClassFacts::default(),
    };
    for (name, value) in reader.attributes(attributes) {
        match &*name {
            "UseEloquentBuilder" => reader.facts.builder = value,
            "CollectedBy" => reader.facts.collection = value,
            _ => {}
        }
    }
    reader.model(attributes);
    reader.facts.entity = reader.entity(attributes);
    let is_repository = parents
        .iter()
        .any(|name| name.ends_with("ServiceEntityRepository"));
    let is_provider = parents.iter().any(|name| name.ends_with("ServiceProvider"));
    for member in members {
        match member {
            ClassLikeMember::Method(method) => {
                reader.method(method, is_provider);
                if is_repository && method.name.value.eq_ignore_ascii_case(b"__construct") {
                    reader.facts.managed = reader.managed(Node::Method(method));
                } else if method.name.value.eq_ignore_ascii_case(b"configureOptions") {
                    reader.data_class(Node::Method(method));
                }
            }
            ClassLikeMember::Property(Property::Plain(property)) => {
                for item in &property.items {
                    if let PropertyItem::Concrete(item) = item {
                        reader.property(&variable_name(&item.variable), item.value);
                    }
                }
            }
            _ => {}
        }
    }
    (reader.facts != ClassFacts::default()).then(|| Box::new(reader.facts))
}

/// ファイルが返す配列から、設定を集める。
pub fn of_returned(value: &Expression, names: &NameScope) -> Option<Box<FileFacts>> {
    let reader = Reader {
        class: "",
        names,
        facts: ClassFacts::default(),
    };
    let mut facts = FileFacts::default();
    for (key, value) in entries(value) {
        match &*key {
            "aliases" => {
                let mut aliases = Aliases::default();
                reader.merged(value, &mut |part| match part {
                    Part::Entries(array) => aliases.entries.extend(reader.classes(array)),
                    Part::Call(name) => aliases.extends_defaults |= name == "defaultAliases",
                });
                facts.aliases = Some(aliases);
            }
            "providers" => {
                for (provider, settings) in entries(value) {
                    let mut settings = entries(settings);
                    let model = settings.find(|(key, _)| key == "model");
                    let model = model.and_then(|(_, value)| reader.class_or_string(default(value)));
                    facts
                        .user_models
                        .extend(model.map(|model| (provider.into(), model)));
                }
            }
            // パッケージの名前。
            package if package.contains('/') => {
                let aliases = entries(value).filter(|(key, _)| key == "aliases");
                let aliases = aliases.flat_map(|(_, aliases)| reader.classes(aliases));
                facts.package_aliases.extend(aliases);
            }
            _ => {}
        }
    }
    let mut security = Vec::new();
    security_settings(value, &mut security);
    for settings in security {
        let providers = user_providers(settings, names).into_iter();
        let classes = providers.map(|provider| Some(provider?.class));
        facts.user_classes.extend(classes);
    }
    (facts != FileFacts::default()).then(|| Box::new(facts))
}

/// 利用者をエンティティから取り出す設定。
pub(super) struct UserProvider<'a> {
    pub class: Arc<str>,
    /// 利用者を探すプロパティの名前。
    pub property: Option<&'a Expression<'a>>,
}

/// Symfony の設定のファイルが返す式のうち、`security` の設定。特定の環境だけのものも含む。
pub(super) fn security_settings<'a>(
    value: &'a Expression<'a>,
    found: &mut Vec<&'a Expression<'a>>,
) {
    match value {
        // `App::config([...])`
        Expression::Call(Call::StaticMethod(call)) => {
            if is_named(&call.method, b"config")
                && let Some(settings) = first(&call.argument_list)
            {
                security_settings(settings, found);
            }
        }
        // `function (ContainerConfigurator $container) { ... }`
        Expression::Closure(closure) => {
            extended_security(Node::Block(&closure.body), found);
        }
        _ => {
            for (key, value) in entries(value) {
                if key == "security" {
                    found.push(value);
                } else if key.starts_with("when@") {
                    security_settings(value, found);
                }
            }
        }
    }
}

/// `$container->extension('security', [...]);` の設定。
///
/// サービスを並べた長い式で深くなりすぎないように、式の中は調べない。
fn extended_security<'a>(node: Node<'a, 'a>, found: &mut Vec<&'a Expression<'a>>) {
    match node {
        Node::ExpressionStatement(statement) => {
            if let Expression::Call(Call::Method(call)) = statement.expression {
                found.extend(security_extension(&call.method, &call.argument_list));
            }
        }
        Node::Expression(_) => {}
        _ => node.visit_children(|child| extended_security(child, found)),
    }
}

pub(super) fn security_extension<'a>(
    method: &ClassLikeMemberSelector,
    list: &'a ArgumentList<'a>,
) -> Option<&'a Expression<'a>> {
    let mut arguments = list.arguments.iter().map(Argument::value);
    let (name, settings) = (arguments.next()?, arguments.next()?);
    let is_security = is_named(method, b"extension") && string(name)? == "security";
    is_security.then_some(settings)
}

/// `security` の設定の `providers`。エンティティから取り出さないものは `None`。
pub(super) fn user_providers<'a>(
    security: &'a Expression<'a>,
    names: &NameScope,
) -> Vec<Option<UserProvider<'a>>> {
    let reader = Reader {
        class: "",
        names,
        facts: ClassFacts::default(),
    };
    let providers = entries(security).filter(|(key, _)| key == "providers");
    let providers = providers.flat_map(|(_, providers)| elements(providers));
    let settings = providers.map(|provider| {
        let ArrayElement::KeyValue(provider) = provider else {
            return Some(None);
        };
        let (kind, settings) = entries(provider.value).next()?;
        Some(match &*kind {
            // ほかの方法を並べるだけのもの。
            "chain" => return None,
            "entity" => {
                let value = |name: &str| {
                    let (_, value) = entries(settings).find(|(key, _)| key == name)?;
                    Some(value)
                };
                let class = value("class").and_then(|class| reader.class_or_string(class));
                class.map(|class| UserProvider {
                    class,
                    property: value("property"),
                })
            }
            _ => None,
        })
    });
    settings.flatten().collect()
}

struct Reader<'a> {
    class: &'a str,
    names: &'a NameScope,
    facts: ClassFacts,
}

/// 合わせて 1 つの配列になる式の部分。
enum Part<'a> {
    Entries(&'a Expression<'a>),
    /// 配列を返す、ほかの呼び出し。
    Call(String),
}

impl Reader<'_> {
    /// 属性の、名前空間を除いた名前と、最初の引数のクラス。
    fn attributes<'a>(
        &self,
        lists: impl IntoIterator<Item = &'a AttributeList<'a>>,
    ) -> Vec<(String, Option<Arc<str>>)> {
        let attributes = lists.into_iter().flat_map(|list| list.attributes.iter());
        attributes
            .map(|attribute| {
                let name = self.names.class(&attribute.name);
                let arguments = attribute.argument_list.as_ref();
                let first = arguments.and_then(|list| list.arguments.iter().next()?.value());
                let short = name.rsplit('\\').next().unwrap_or(&name).to_owned();
                (short, first.and_then(|value| self.class_or_string(value)))
            })
            .collect()
    }

    fn method(&mut self, method: &Method, is_provider: bool) {
        let name = text(method.name.value);
        let attributes = self.attributes(&method.attribute_lists);
        if attributes.iter().any(|(name, _)| name == "Scope") {
            self.facts.scopes.push(name.as_str().into());
        }
        let MethodBody::Concrete(block) = &method.body else {
            return;
        };
        match &*name {
            "getFacadeAccessor" => {
                self.facts.accessor = returned(block).and_then(|value| self.class_or_string(value));
            }
            "defaultAliases" => {
                if let Some(Expression::Instantiation(new)) = returned(block)
                    && let Some(array) = new.argument_list.as_ref().and_then(first)
                {
                    self.facts.aliases = self.classes(array).collect();
                }
            }
            "casts" => {
                self.facts.casts_method = returned(block).map(|value| self.casts(value));
            }
            "getTable" => {
                self.facts.table = Some(returned(block).and_then(string).map(Arc::from));
            }
            "registerCoreContainerAliases" => self.core_bindings(block),
            _ if is_provider => {
                let mut found = Vec::new();
                self.bindings(Node::Block(block), &mut found);
                self.facts.bindings.extend(found);
            }
            _ if method.parameter_list.parameters.is_empty() => {
                let relation = returned(block).and_then(|value| self.relation(&name, value));
                self.facts.relations.extend(relation);
            }
            _ => {}
        }
    }

    /// モデルの表を決める属性。
    fn model(&mut self, attributes: &[AttributeList]) {
        for attribute in attributes.iter().flat_map(|list| list.attributes.iter()) {
            match self
                .names
                .class(&attribute.name)
                .strip_prefix(MODEL_ATTRIBUTES)
            {
                Some("WithoutTimestamps") => self.facts.timestamps = Some(false),
                Some("Table") => {
                    let list = attribute.argument_list.iter();
                    for (at, argument) in list.flat_map(|l| l.arguments.iter()).enumerate() {
                        let name = match argument {
                            PartialArgument::Named(named) => text(named.name.value),
                            _ => ["name", "key", "keyType", "incrementing", "timestamps"]
                                .get(at)
                                .map_or_else(String::new, ToString::to_string),
                        };
                        let Some(value) = argument.value() else {
                            continue;
                        };
                        match &*name {
                            "name" => self.facts.table = Some(string(value).map(Arc::from)),
                            "timestamps" => self.facts.timestamps = boolean(value),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn entity(&self, attributes: &[AttributeList]) -> Option<Entity> {
        let mut attributes = attributes.iter().flat_map(|list| list.attributes.iter());
        attributes.find_map(|attribute| {
            let is_superclass = match &*self.names.class(&attribute.name) {
                "Doctrine\\ORM\\Mapping\\Entity" => false,
                "Doctrine\\ORM\\Mapping\\MappedSuperclass" => true,
                _ => return None,
            };
            let list = attribute.argument_list.as_ref();
            let arguments = list.into_iter().flat_map(|list| list.arguments.iter());
            let mut repository = arguments.enumerate().filter_map(|(at, argument)| {
                let is_repository = match argument {
                    PartialArgument::Named(named) => named.name.value == b"repositoryClass",
                    _ => at == 0,
                };
                argument.value().filter(|_| is_repository)
            });
            Some(Entity {
                repository: repository
                    .next()
                    .and_then(|value| self.class_or_string(value)),
                is_superclass,
            })
        })
    }

    /// `parent::__construct($registry, Book::class)`。
    fn managed(&self, node: Node) -> Option<Arc<str>> {
        if let Node::StaticMethodCall(call) = node
            && let Expression::Parent(_) = call.class
            && is_named(&call.method, b"__construct")
        {
            let mut arguments = call.argument_list.arguments.iter().map(Argument::value);
            return arguments.find_map(|value| self.class_constant(value));
        }
        let mut found = None;
        node.visit_children(|child| found = found.take().or_else(|| self.managed(child)));
        found
    }

    /// `$resolver->setDefaults(['data_class' => Book::class])` か `setDefault('data_class', ...)`。
    fn data_class(&mut self, node: Node) {
        if let Node::MethodCall(call) = node {
            let mut arguments = call.argument_list.arguments.iter().map(Argument::value);
            let first = arguments.next();
            let value = if is_named(&call.method, b"setDefaults") {
                let mut defaults = first.into_iter().flat_map(entries);
                defaults
                    .find(|(key, _)| key == "data_class")
                    .map(|(_, value)| value)
            } else if is_named(&call.method, b"setDefault")
                && first.and_then(string).as_deref() == Some("data_class")
            {
                arguments.next()
            } else {
                None
            };
            if let Some(value) = value {
                self.facts.data_class = Some(self.class_or_string(value));
            }
        }
        node.visit_children(|child| self.data_class(child));
    }

    fn property(&mut self, name: &str, value: &Expression) {
        match name {
            "casts" => self.facts.casts = Some(self.casts(value)),
            "passthru" => {
                let values = elements(value).filter_map(|element| match element {
                    ArrayElement::Value(element) => string(element.value),
                    _ => None,
                });
                self.facts.passthru = values.map(|name| name.to_lowercase().into()).collect();
            }
            "table" if self.facts.table.is_none() || string(value).is_some() => {
                self.facts.table = Some(string(value).map(Arc::from));
            }
            "timestamps" if self.facts.timestamps.is_none() => {
                self.facts.timestamps = boolean(value);
            }
            // 属性の方を優先する。
            "builder" if self.facts.builder.is_none() => {
                self.facts.builder = self.class_or_string(value);
            }
            "collectionClass" if self.facts.collection.is_none() => {
                self.facts.collection = self.class_or_string(value);
            }
            _ => {}
        }
    }

    /// `Foo::class` か文字列。
    fn class_or_string(&self, value: &Expression) -> Option<Arc<str>> {
        match self.class_constant(value) {
            Some(class) => Some(class),
            None => string(value).map(|value| value.trim_start_matches('\\').into()),
        }
    }

    fn class_constant(&self, value: &Expression) -> Option<Arc<str>> {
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
            Expression::Identifier(name) => Some(self.names.class(name).into()),
            Expression::Self_(_) | Expression::Static(_) => Some(self.class.into()),
            _ => None,
        }
    }

    /// `['名前' => Foo::class]`。
    fn classes<'b>(&'b self, array: &'b Expression<'b>) -> impl Iterator<Item = Named> + 'b {
        entries(array).filter_map(|(key, value)| Some((key.into(), self.class_or_string(value)?)))
    }

    /// `array_merge` や `->merge()` でつないだ配列を、部分に分ける。
    fn merged<'b>(&self, value: &'b Expression<'b>, found: &mut impl FnMut(Part<'b>)) {
        match value {
            Expression::Array(_) | Expression::LegacyArray(_) => {
                found(Part::Entries(value));
                for element in elements(value) {
                    if let ArrayElement::Variadic(element) = element {
                        self.merged(element.value, found);
                    }
                }
            }
            Expression::Call(call) => {
                let selector = match call {
                    Call::Function(_) => None,
                    Call::Method(call) => {
                        self.merged(call.object, found);
                        Some(&call.method)
                    }
                    Call::NullSafeMethod(_) => return,
                    Call::StaticMethod(call) => Some(&call.method),
                };
                if let Some(ClassLikeMemberSelector::Identifier(name)) = selector {
                    found(Part::Call(text(name.value)));
                }
                for argument in &call.get_argument_list().arguments {
                    self.merged(argument.value(), found);
                }
            }
            _ => {}
        }
    }

    fn casts(&self, value: &Expression) -> Casts {
        let mut casts = Casts::default();
        self.merged(value, &mut |part| match part {
            Part::Entries(array) => {
                let entries = entries(array);
                let entries = entries.map(|(key, value)| (key.into(), self.cast(value)));
                casts.entries.extend(entries);
            }
            Part::Call(name) => casts.extends |= name == "casts",
        });
        casts
    }

    fn cast(&self, value: &Expression) -> Option<Cast> {
        match value {
            // `AsCollection::class.':'.Foo::class`
            Expression::Binary(binary) => match self.cast(binary.lhs)? {
                class @ Cast::Class(_) => Some(class),
                Cast::Name(_) => None,
            },
            // `AsEnumCollection::of(Foo::class)`
            Expression::Call(Call::StaticMethod(call)) => match call.class {
                Expression::Identifier(name) => Some(Cast::Class(self.names.class(name).into())),
                _ => None,
            },
            _ => {
                let class = self.class_constant(value).map(Cast::Class);
                class.or_else(|| Some(Cast::Name(string(value)?.into())))
            }
        }
    }

    /// `$this` から始まり、関係を作るメソッドを最初に呼ぶ式。
    fn relation(&self, method: &str, value: &Expression) -> Option<Relation> {
        let mut has_default = false;
        let mut value = value;
        loop {
            let Expression::Call(Call::Method(call)) = value else {
                return None;
            };
            let ClassLikeMemberSelector::Identifier(name) = &call.method else {
                return None;
            };
            if !is_this(call.object) {
                has_default |= name.value == b"withDefault";
                value = call.object;
                continue;
            }
            let kind = RELATIONS
                .iter()
                .find(|kind| kind.as_bytes() == name.value)?;
            let related = first(&call.argument_list).filter(|_| *kind != "morphTo");
            return Some(Relation {
                method: method.into(),
                kind: (*kind).into(),
                related: related.and_then(|value| self.class_or_string(value)),
                has_default,
            });
        }
    }

    /// `registerCoreContainerAliases` の `foreach (['名前' => [作るクラス, 別名...]] as ...)`。
    fn core_bindings(&mut self, block: &Block) {
        for statement in &block.statements {
            let Statement::Foreach(foreach) = statement else {
                continue;
            };
            if !matches!(foreach.target, ForeachTarget::KeyValue(_)) {
                continue;
            }
            for (key, value) in entries(foreach.expression) {
                let mut classes = elements(value).filter_map(|element| match element {
                    ArrayElement::Value(element) => self.class_constant(element.value),
                    _ => None,
                });
                let Some(class) = classes.next() else {
                    continue;
                };
                let aliases = classes.map(|alias| (alias, class.clone()));
                let mut bindings: Vec<Named> = aliases.collect();
                bindings.push((key.into(), class));
                self.facts.bindings.extend(bindings);
            }
        }
    }

    /// `$this->app->singleton('名前', fn () => new Foo)` など。
    fn bindings(&self, node: Node, found: &mut Vec<Named>) {
        if let Node::MethodCall(call) = node
            && let ClassLikeMemberSelector::Identifier(name) = &call.method
            && is_container(call.object)
        {
            let mut arguments = call.argument_list.arguments.iter().map(Argument::value);
            if let (Some(first), Some(second)) = (arguments.next(), arguments.next()) {
                let binding = match name.value {
                    b"alias" => self
                        .class_or_string(second)
                        .zip(self.class_or_string(first)),
                    b"bind" | b"bindIf" | b"singleton" | b"singletonIf" | b"scoped"
                    | b"scopedIf" => self.class_or_string(first).zip(self.built(second)),
                    _ => None,
                };
                found.extend(binding);
            }
        }
        node.visit_children(|child| self.bindings(child, found));
    }

    /// 容器に渡した式が作るクラス。
    fn built(&self, value: &Expression) -> Option<Arc<str>> {
        let (hint, made) = match value {
            Expression::Closure(closure) => (&closure.return_type_hint, returned(&closure.body)),
            Expression::ArrowFunction(function) => {
                (&function.return_type_hint, Some(function.expression))
            }
            value => return self.class_constant(value),
        };
        if let Some(Expression::Instantiation(new)) = made
            && let Expression::Identifier(name) = new.class
        {
            return Some(self.names.class(name).into());
        }
        let hint = hint.as_ref()?;
        hint_type(&hint.hint, self.names).class_name().cloned()
    }
}

/// 最後の文が返す式。
pub(super) fn returned<'a>(block: &'a Block<'a>) -> Option<&'a Expression<'a>> {
    match block.statements.last()? {
        Statement::Return(r#return) => r#return.value,
        _ => None,
    }
}

fn is_named(method: &ClassLikeMemberSelector, name: &[u8]) -> bool {
    matches!(method, ClassLikeMemberSelector::Identifier(written)
        if written.value.eq_ignore_ascii_case(name))
}

pub(super) fn elements<'a>(
    value: &'a Expression<'a>,
) -> impl Iterator<Item = &'a ArrayElement<'a>> {
    let elements = match value {
        Expression::Array(array) => Some(&array.elements),
        Expression::LegacyArray(array) => Some(&array.elements),
        _ => None,
    };
    elements.into_iter().flat_map(|elements| elements.iter())
}

/// キーが文字列の要素。
pub(super) fn entries<'a>(
    value: &'a Expression<'a>,
) -> impl Iterator<Item = (String, &'a Expression<'a>)> {
    elements(value).filter_map(|element| match element {
        ArrayElement::KeyValue(element) => Some((string(element.key)?, element.value)),
        _ => None,
    })
}

fn string(value: &Expression) -> Option<String> {
    match value {
        Expression::Literal(Literal::String(literal)) => Some(text(literal.value?)),
        _ => None,
    }
}

fn boolean(value: &Expression) -> Option<bool> {
    match value {
        Expression::Literal(Literal::True(_)) => Some(true),
        Expression::Literal(Literal::False(_)) => Some(false),
        _ => None,
    }
}

/// `env('名前', 既定値)` の既定値。環境変数の値は、ソースからは分からない。
fn default<'a>(value: &'a Expression<'a>) -> &'a Expression<'a> {
    if let Expression::Call(Call::Function(call)) = value
        && let Expression::Identifier(name) = call.function
        && written(name) == "env"
        && let Some(default) = call.argument_list.arguments.iter().nth(1)
    {
        return default.value();
    }
    value
}

fn first<'a>(list: &'a ArgumentList<'a>) -> Option<&'a Expression<'a>> {
    list.arguments.iter().next().map(Argument::value)
}

fn is_this(value: &Expression) -> bool {
    matches!(value, Expression::Variable(Variable::Direct(variable)) if variable.name == b"$this")
}

/// `$this->app` か `$app`。
fn is_container(value: &Expression) -> bool {
    match value {
        Expression::Variable(Variable::Direct(variable)) => variable.name == b"$app",
        Expression::Access(Access::Property(access)) => {
            is_this(access.object)
                && matches!(&access.property,
                    ClassLikeMemberSelector::Identifier(name) if name.value == b"app")
        }
        _ => false,
    }
}
