//! 文字列に書かれた、関係・属性・ポリシー・処理の名前。
//!
//! 引数の型は `string` か `array` としか書かれていないので、受け取るメソッドを名前で決める。クエリの列
//! （`where('title')` など）は、モデルのメンバーを読まないので含まない。

use std::sync::Arc;

use mago_syntax::cst::{
    Argument, ArrayElement, AttributeList, Call, ClassLikeMember, Expression, Literal,
    LiteralString, MethodBody, Node, PartialArgument, Property as DeclaredProperty, PropertyItem,
};

use super::{COLLECTION, ELOQUENT, Kind, Laravel, MODEL, attribute, class_constant, content};
use super::{method_name, resource, strip_word};
use crate::framework::Names;
use crate::framework::facts::returned;
use crate::index::{Found, Function};
use crate::infer::{Role, Symbol};
use crate::names::{NameScope, variable_name};
use crate::parse::TextRange;
use crate::types::Type;

const SUPPORT_COLLECTION: &str = "Illuminate\\Support\\Collection";
const FACTORY: &str = "Illuminate\\Database\\Eloquent\\Factories\\Factory";
const CONDITIONAL: &str = "Illuminate\\Http\\Resources\\";
const ATTRIBUTES: &str = "Illuminate\\Database\\Eloquent\\Attributes\\";
const AUTHORIZE: &str = "Illuminate\\Routing\\Attributes\\Controllers\\Authorize";
const MIDDLEWARE: &str = "Illuminate\\Routing\\Controllers\\Middleware";
/// コントローラーの `$this->middleware('auth')` の返すもの。
const MIDDLEWARE_OPTIONS: &str = "Illuminate\\Routing\\ControllerMiddlewareOptions";
/// `Route::resource('posts', PostController::class)` などの返すもの。
const REGISTRATIONS: [&str; 2] = [
    "Illuminate\\Routing\\PendingResourceRegistration",
    "Illuminate\\Routing\\PendingSingletonResourceRegistration",
];

/// 名前を渡す引数。
#[derive(Clone, Copy)]
pub(super) enum At {
    Only(usize),
    All,
}

use At::{All, Only};

/// 関係の名前。
const TAKES_RELATIONS: [(&str, At); 58] = [
    ("with", All),
    ("without", All),
    ("withonly", All),
    ("withcount", All),
    ("withexists", All),
    ("load", All),
    ("loadmissing", All),
    ("loadcount", All),
    ("loadexists", All),
    ("withwherehas", Only(0)),
    ("withaggregate", Only(0)),
    ("withsum", Only(0)),
    ("withmax", Only(0)),
    ("withmin", Only(0)),
    ("withavg", Only(0)),
    ("loadaggregate", Only(0)),
    ("loadsum", Only(0)),
    ("loadmax", Only(0)),
    ("loadmin", Only(0)),
    ("loadavg", Only(0)),
    ("loadmorph", Only(0)),
    ("loadmorphcount", Only(0)),
    ("has", Only(0)),
    ("orhas", Only(0)),
    ("doesnthave", Only(0)),
    ("ordoesnthave", Only(0)),
    ("wherehas", Only(0)),
    ("orwherehas", Only(0)),
    ("wheredoesnthave", Only(0)),
    ("orwheredoesnthave", Only(0)),
    ("hasmorph", Only(0)),
    ("orhasmorph", Only(0)),
    ("doesnthavemorph", Only(0)),
    ("ordoesnthavemorph", Only(0)),
    ("wherehasmorph", Only(0)),
    ("orwherehasmorph", Only(0)),
    ("wheredoesnthavemorph", Only(0)),
    ("orwheredoesnthavemorph", Only(0)),
    ("whererelation", Only(0)),
    ("orwhererelation", Only(0)),
    ("wheredoesnthaverelation", Only(0)),
    ("orwheredoesnthaverelation", Only(0)),
    ("wheremorphrelation", Only(0)),
    ("orwheremorphrelation", Only(0)),
    ("wherebelongsto", Only(1)),
    ("orwherebelongsto", Only(1)),
    ("whereattachedto", Only(1)),
    ("orwhereattachedto", Only(1)),
    ("getrelation", Only(0)),
    ("getrelationvalue", Only(0)),
    ("setrelation", Only(0)),
    ("unsetrelation", Only(0)),
    ("relationloaded", Only(0)),
    ("isrelation", Only(0)),
    // API リソース。
    ("whenloaded", Only(0)),
    ("whencounted", Only(0)),
    ("whenaggregated", Only(0)),
    ("whenexistsloaded", Only(0)),
];

/// ファクトリーが受け取る、関係の名前。
const FACTORY_RELATIONS: [(&str, At); 3] =
    [("has", Only(1)), ("for", Only(1)), ("hasattached", Only(2))];

/// 読む属性の名前。
const READS: [(&str, At); 17] = [
    ("getattribute", Only(0)),
    ("getattributevalue", Only(0)),
    ("append", All),
    ("setappends", All),
    ("mergeappends", All),
    ("hasappended", Only(0)),
    ("sethidden", All),
    ("mergehidden", All),
    ("makehidden", All),
    ("setvisible", All),
    ("mergevisible", All),
    ("makevisible", All),
    ("whenhas", Only(0)),
    ("whenappended", Only(0)),
    ("pluck", All),
    ("only", All),
    ("except", All),
];

/// 値の並びの、要素から読むもの。`pluck` は [`READS`] にある。
const READS_ITEMS: [&str; 19] = [
    "sortby",
    "sortbydesc",
    "groupby",
    "keyby",
    "countby",
    "unique",
    "duplicates",
    "where",
    "wherein",
    "wherenotin",
    "wherenull",
    "wherenotnull",
    "firstwhere",
    "contains",
    "sum",
    "avg",
    "max",
    "min",
    "value",
];

/// クエリの結果から、属性を 1 つだけ取り出すもの。
const READS_ROWS: [&str; 4] = ["pluck", "value", "valueorfail", "solevalue"];

/// 書く属性の名前を、配列のキーで受け取るもの。
const WRITES: [&str; 14] = [
    "fill",
    "forcefill",
    "update",
    "updatequietly",
    "updateorfail",
    "create",
    "createquietly",
    "forcecreate",
    "forcecreatequietly",
    "make",
    "firstornew",
    "firstorcreate",
    "createorfirst",
    "updateorcreate",
];

/// 許可を調べるもの。値は、能力の名前の位置と、呼ぶ相手が分からなくても名前で決められるか。
const TAKES_ABILITY: [(&str, usize, bool); 14] = [
    ("can", 0, true),
    ("cannot", 0, true),
    ("cant", 0, true),
    ("canany", 0, true),
    ("authorize", 0, true),
    ("authorizeforuser", 1, true),
    ("allows", 0, false),
    ("denies", 0, false),
    ("check", 0, false),
    ("any", 0, false),
    ("none", 0, false),
    ("inspect", 0, false),
    ("raw", 0, false),
    ("has", 0, false),
];

/// 相手が分からなくても、メソッドの名前で読み書きすると決められるもの。
const TELLING: [&str; 16] = [
    "getattribute",
    "getattributevalue",
    "append",
    "setappends",
    "makehidden",
    "makevisible",
    "pluck",
    "sortby",
    "sortbydesc",
    "groupby",
    "keyby",
    "fill",
    "forcefill",
    "firstornew",
    "firstorcreate",
    "updateorcreate",
];

impl Laravel<'_> {
    /// モデルのメンバーと、ポリシーのメソッド。`name` は、小文字にしたメソッドの名前。
    pub(super) fn members_in(
        &self,
        call: &Call,
        name: &str,
        called: Option<&Symbol>,
        receiver: &Type,
        written: &mut Names,
    ) {
        let owner = match called {
            Some(Symbol::Method { class, .. }) => Some(&**class),
            // 宣言が見つからないメソッドは、相手も分からないときだけ、名前で決める。
            None if !receiver.is_defined() || *receiver == Type::Mixed => None,
            _ => return,
        };
        let is_in = |prefix: &str| owner.is_none_or(|owner| owner.starts_with(prefix));
        if name.ends_with("middleware") {
            for string in arguments(call, All).flat_map(strings) {
                if let Some((value, start)) = content(string)
                    && let Some(rest) = value.strip_prefix("can:")
                {
                    let ability = rest.split(',').next().unwrap_or(rest);
                    let range = TextRange::at(start + "can:".len(), ability.len());
                    written.mention(range, Role::Ability, None);
                }
            }
            return;
        }
        let is_access = owner.is_some_and(|owner| {
            owner.starts_with("Illuminate\\") && owner.contains("\\Auth\\Access\\")
        });
        if let Some((_, at, telling)) = TAKES_ABILITY.iter().find(|(n, ..)| *n == name)
            && (is_access || (owner.is_none() && *telling))
        {
            for string in arguments(call, Only(*at)).flat_map(strings) {
                if let Some((value, start)) = content(string) {
                    let range = TextRange::at(start, value.len());
                    written.mention(range, Role::Ability, None);
                }
            }
            return;
        }
        // ほとんどの呼び出しは名前を受け取らないので、相手を調べる前に除く。
        if !takes_names(name) {
            return;
        }
        let model = self.receiving(receiver);
        let is_model = is_in(ELOQUENT) || is_in(CONDITIONAL);
        let relations: &[(&str, At)] = match owner {
            Some(FACTORY) => &FACTORY_RELATIONS,
            _ => &TAKES_RELATIONS,
        };
        if is_model && let Some((_, at)) = relations.iter().find(|(n, _)| *n == name) {
            for argument in arguments(call, *at) {
                self.relations_in(argument, model.as_ref(), written);
            }
            return;
        }
        if owner.is_none() && !TELLING.contains(&name) {
            return;
        }
        let of_items = owner.is_some_and(|owner| {
            self.index.is_subclass(COLLECTION, owner) || owner == "Illuminate\\Support\\Arr"
        });
        if WRITES.contains(&name) || name == "setattribute" {
            // クエリの `update` は、モデルを通さずに書く。
            let is_query = name == "update" && owner.is_some_and(|owner| owner != MODEL);
            if is_model && !of_items && !is_query {
                let at = if name == "setattribute" { Only(0) } else { All };
                for argument in arguments(call, at) {
                    for string in keys(argument, name == "setattribute") {
                        self.attribute_in(string, model.as_ref(), "set", written);
                    }
                }
            }
        } else if READS_ROWS.contains(&name) && owner.is_some() && !of_items {
            if is_model {
                for string in arguments(call, All).flat_map(strings) {
                    self.attribute_in(string, model.as_ref(), "get", written);
                }
            }
        } else if let Some((_, at)) = READS.iter().find(|(n, _)| *n == name) {
            if is_model || of_items {
                // コレクションの `only` と `except` は、主キーか配列のキーで選ぶ。
                if of_items && ["only", "except"].contains(&name) {
                    return;
                }
                for string in arguments(call, *at).flat_map(strings) {
                    self.read_in(string, model.as_ref(), written);
                }
            }
        } else if READS_ITEMS.contains(&name) && (of_items || owner.is_none()) {
            for string in arguments(call, Only(0)).flat_map(strings) {
                self.read_in(string, model.as_ref(), written);
            }
        }
    }

    /// `only('index')` などで選ぶ、コントローラーのメソッド。`from` は、呼び出しを書いたクラス。
    pub(super) fn actions_named_in(
        &self,
        call: &Call,
        name: &str,
        (receiver, from): (&Type, Option<&str>),
        names: &NameScope,
        written: &mut Names,
    ) {
        let Some(class) = receiver.class_name() else {
            return;
        };
        if !["only", "except"].contains(&name) {
            return;
        }
        let controller = if [MIDDLEWARE_OPTIONS, MIDDLEWARE].contains(&&**class) {
            from.map(str::to_owned)
        } else if REGISTRATIONS.contains(&&**class) {
            registered(call).and_then(|class| match class {
                Expression::Literal(Literal::String(class)) => Some(content(class)?.0),
                class => class_constant(class, names),
            })
        } else {
            None
        };
        let Some(controller) = controller else {
            return;
        };
        let known = self.index.class(&controller).is_some();
        let shortened = if known {
            Vec::new()
        } else {
            self.ending_with(&controller)
        };
        for string in arguments(call, All).flat_map(strings) {
            if known {
                self.action_in(string, &controller, written);
            } else if let Some((method, start)) = content(string) {
                let range = TextRange::at(start, method.len());
                for class in &shortened {
                    written.mention(range, Role::Action, Some(class));
                }
            }
        }
    }

    /// 設定で決めた名前空間を省いて書いた `written` の、もとのクラスかもしれないもの。
    fn ending_with(&self, written: &str) -> Vec<Arc<str>> {
        let short = written.rsplit('\\').next().unwrap_or(written);
        let suffix = format!("\\{}", written.to_ascii_lowercase());
        let files = self.index.files_with(short);
        let classes = files.filter_map(|path| self.index.file(path));
        let classes = classes
            .flat_map(|file| &file.classes)
            .map(|class| &class.name);
        let found = classes.filter(|name| name.to_ascii_lowercase().ends_with(&suffix));
        found.cloned().collect()
    }

    /// クラスのプロパティの初期値と、属性の引数。
    pub(in crate::framework) fn names_in_class(
        &self,
        class: &str,
        attributes: &[AttributeList],
        members: &[ClassLikeMember],
        names: &NameScope,
        written: &mut Names,
    ) {
        let model = match self.wrapped(class) {
            Some(wrapped) => wrapped,
            None => Some(Arc::from(class)),
        };
        let declared = self.index.class(class);
        let has_model = declared.is_some_and(|c| self.can_be_model(c))
            || self.index.is_subclass(class, resource::RESOURCE);
        let mut read = |name: &str, value: &Expression| match name {
            "with" | "withCount" | "touches" | "relationships" | "Touches" => {
                self.relations_in(value, model.as_ref(), written);
            }
            "appends" | "hidden" | "visible" | "attributes" | "Appends" | "Hidden" | "Visible" => {
                for string in strings(value) {
                    self.read_in(string, model.as_ref(), written);
                }
            }
            "casts" | "guarded" | "Guarded" => {
                if let Some(model) = &model {
                    self.offer_columns(value, model, written);
                }
            }
            "fillable" | "Fillable" => {
                if let Some(model) = &model {
                    self.offer_columns(value, model, written);
                }
                for string in strings(value) {
                    self.attribute_in(string, model.as_ref(), "set", written);
                }
            }
            _ => {}
        };
        if has_model {
            for attribute in attributes.iter().flat_map(|list| list.attributes.iter()) {
                let name = names.class(&attribute.name);
                if let Some(name) = name.strip_prefix(ATTRIBUTES) {
                    let list = attribute.argument_list.iter();
                    let values = list.flat_map(|list| list.arguments.iter());
                    values
                        .filter_map(PartialArgument::value)
                        .for_each(|value| read(name, value));
                }
            }
            for member in members {
                if let ClassLikeMember::Property(DeclaredProperty::Plain(property)) = member {
                    for item in &property.items {
                        if let PropertyItem::Concrete(item) = item
                            // モデルの `$attributes` は、列の初期値。
                            && let name = variable_name(&item.variable)
                            && (name != "attributes" || self.kind(class) == Kind::Resource)
                        {
                            read(&name, item.value);
                        }
                    }
                }
            }
        }
        for member in members {
            if has_model
                && let ClassLikeMember::Method(method) = member
                && method.name.value.eq_ignore_ascii_case(b"casts")
                && let MethodBody::Concrete(block) = &method.body
                && let Some(value) = returned(block)
            {
                read("casts", value);
            }
        }
        let methods = members.iter().filter_map(|member| match member {
            ClassLikeMember::Method(method) => Some(method),
            _ => None,
        });
        let own = attributes.iter();
        let lists = own.chain(methods.clone().flat_map(|m| m.attribute_lists.iter()));
        for attribute in lists.flat_map(|list| list.attributes.iter()) {
            let list = attribute.argument_list.iter();
            let mut values = list.flat_map(|list| list.arguments.iter());
            if let Some(PartialArgument::Positional(ability)) = values.next()
                && names.class(&attribute.name) == AUTHORIZE
            {
                for (value, start) in strings(ability.value).into_iter().filter_map(content) {
                    let range = TextRange::at(start, value.len());
                    written.mention(range, Role::Ability, None);
                }
            }
        }
        for method in methods.filter(|m| m.name.value.eq_ignore_ascii_case(b"middleware")) {
            self.middleware_in(Node::Method(method), class, names, written);
        }
    }

    /// `new Middleware('auth', only: ['index'])`。
    fn middleware_in(&self, node: Node, class: &str, names: &NameScope, written: &mut Names) {
        if let Node::Instantiation(new) = node
            && let Expression::Identifier(name) = new.class
            && names.class(name) == MIDDLEWARE
        {
            let list = new.argument_list.iter();
            for (at, argument) in list.flat_map(|list| list.arguments.iter()).enumerate() {
                let value = match argument {
                    Argument::Named(argument)
                        if [&b"only"[..], b"except"].contains(&argument.name.value) =>
                    {
                        argument.value
                    }
                    Argument::Positional(argument) if at > 0 => argument.value,
                    _ => continue,
                };
                for string in strings(value) {
                    self.action_in(string, class, written);
                }
            }
        }
        node.visit_children(|child| self.middleware_in(child, class, names, written));
    }

    /// `role` の名前が、`class` のメソッド `name` を指しうるか。
    pub(in crate::framework) fn fits(&self, role: Role, class: &str, name: &str) -> bool {
        let Some(owner) = self.index.class(class) else {
            return false;
        };
        let is_accessor = || {
            let by_name =
                |prefix| strip_word(name, prefix).is_some_and(|n| n.ends_with("Attribute"));
            let found = || self.declared(class, name);
            by_name("get") || by_name("set") || found().is_some_and(|f| attribute(&f).is_some())
        };
        let is_relation = || {
            let found = self.declared(class, name);
            found.is_some_and(|found| {
                let is_unknown = !found.r#type.is_defined() || found.r#type == Type::Mixed;
                is_unknown || self.relation(&found, &Type::class(class)).is_some()
            })
        };
        match role {
            Role::Relation => self.can_be_model(owner) && !is_accessor() && is_relation(),
            Role::Column => self.can_be_model(owner) && is_accessor(),
            Role::Key => self.can_be_model(owner) && (is_accessor() || is_relation()),
            Role::Ability => owner.name.ends_with("Policy") || owner.name.contains("\\Policies\\"),
            Role::Action => true,
            Role::Field => false,
        }
    }

    /// 名前を尋ねるモデル。コレクションでは要素、API リソースでは包んだもの。
    pub(super) fn receiving(&self, receiver: &Type) -> Option<Arc<str>> {
        let receiver = receiver.clone().strip_null();
        let class = receiver.class_name()?;
        match self.kind(class) {
            Kind::Model => Some(class.clone()),
            Kind::Builder | Kind::Relation => self.model_of(&receiver),
            Kind::Resource => self.wrapped(class)?,
            _ => match &receiver {
                Type::Class { name, arguments } => {
                    let find = |base: &str, at: usize| {
                        let is_base = |name: &str| *name == *base;
                        let found = self.index.find_arguments(name, arguments, &is_base)?;
                        found.get(at)?.class_name().cloned()
                    };
                    find(SUPPORT_COLLECTION, 1).or_else(|| find(FACTORY, 0))
                }
                _ => None,
            },
        }
    }

    /// 関係の名前を並べたもの。値に書いた配列は、その関係の先のもの。
    fn relations_in(&self, value: &Expression, model: Option<&Arc<str>>, written: &mut Names) {
        let elements = match value {
            Expression::Literal(Literal::String(string)) => {
                self.relation_path(string, model, written);
                return;
            }
            Expression::Array(array) => &array.elements,
            Expression::LegacyArray(array) => &array.elements,
            _ => return,
        };
        for element in elements {
            match element {
                ArrayElement::Value(element) => self.relations_in(element.value, model, written),
                ArrayElement::KeyValue(element) => {
                    if let Expression::Literal(Literal::String(key)) = element.key {
                        let related = self.relation_path(key, model, written);
                        if !matches!(element.value, Expression::Literal(_)) {
                            self.relations_in(element.value, related.as_ref(), written);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// `'comments.author:id,name'` の中の関係。最後の関係の先を返す。
    fn relation_path(
        &self,
        string: &LiteralString,
        model: Option<&Arc<str>>,
        written: &mut Names,
    ) -> Option<Arc<str>> {
        let (value, mut start) = content(string)?;
        let path = value.split([':', ' ']).next().unwrap_or(&value);
        let mut model = model.cloned();
        for name in path.split('.') {
            let range = TextRange::at(start, name.len());
            start += name.len() + 1;
            if let Some(model) = &model {
                written.offer(range, Role::Relation, model);
            }
            let found = model.as_ref().and_then(|model| {
                let method = self.declared(model, name)?;
                let relation = self.relation(&method, &Type::class(model))?;
                Some((symbol(&method), relation))
            });
            let Some((method, relation)) = found else {
                written.mention(range, Role::Relation, model.as_ref());
                model = None;
                continue;
            };
            written.found.push((range, method));
            model = match relation {
                Type::Class { arguments, .. } => {
                    arguments.first().and_then(|r| r.class_name().cloned())
                }
                _ => None,
            };
        }
        // `author:id,name` の列。
        if let (Some(model), Some(columns)) = (&model, value[path.len()..].strip_prefix(':')) {
            for column in columns.split(',') {
                let range = TextRange::at(start, column.len());
                start += column.len() + 1;
                written.offer(range, Role::Column, model);
            }
        }
        model
    }

    /// `'author.name'` のように、値から順に読む名前。
    fn read_in(&self, string: &LiteralString, model: Option<&Arc<str>>, written: &mut Names) {
        let Some((value, mut start)) = content(string) else {
            return;
        };
        let mut class = model.cloned();
        for name in value.split('.') {
            let range = TextRange::at(start, name.len());
            start += name.len() + 1;
            if let Some(class) = &class {
                written.offer(range, Role::Key, class);
            }
            let read = class
                .as_ref()
                .and_then(|class| self.wrapped_property(class, name));
            let Some(property) = read else {
                written.mention(range, Role::Key, class.as_ref());
                class = None;
                continue;
            };
            if let Some(symbol) = property.symbol {
                written.found.push((range, symbol));
            }
            class = property.r#type.strip_null().class_name().cloned();
        }
    }

    /// 属性の名前。`prefix` は、読むなら `get`、書くなら `set`。
    fn attribute_in(
        &self,
        string: &LiteralString,
        model: Option<&Arc<str>>,
        prefix: &str,
        written: &mut Names,
    ) {
        let Some((name, start)) = content(string) else {
            return;
        };
        let range = TextRange::at(start, name.len());
        let Some(model) = model.filter(|model| ***model != *MODEL) else {
            written.mention(range, Role::Column, model);
            return;
        };
        let joined = name.replace('_', "");
        let method = self
            .own_method(model, &format!("{prefix}{joined}Attribute"))
            .or_else(|| {
                let method = self.own_method(model, &joined)?;
                attribute(&method).is_some().then_some(method)
            });
        if let Some(method) = method {
            written.found.push((range, symbol(&method)));
        }
    }

    /// `Model` より手前で宣言したメソッド。
    ///
    /// `Model` のトレイトは多いので、列の名前のたびにたどらないように、先に手前だけを調べる。
    fn own_method(&self, model: &str, name: &str) -> Option<Found<'_, Function>> {
        let lineage = self.index.lineage(self.index.class(model)?);
        let mut own = lineage.take_while(|(class, _)| *class.name != *MODEL);
        let is_own = own.any(|(class, _)| {
            let mut methods = class.methods.iter();
            methods.any(|method| method.name.eq_ignore_ascii_case(name))
        });
        if is_own {
            self.declared(model, name)
        } else {
            None
        }
    }

    fn action_in(&self, string: &LiteralString, controller: &str, written: &mut Names) {
        if let Some((method, start)) = content(string) {
            let range = TextRange::at(start, method.len());
            match self.controller_method(controller, &method, range) {
                Some(found) => written.found.push(found),
                None => written.mention(range, Role::Action, Some(&controller.into())),
            }
        }
    }
}

fn takes_names(method: &str) -> bool {
    let is_in = |table: &[(&str, At)]| table.iter().any(|(name, _)| *name == method);
    is_in(&TAKES_RELATIONS)
        || is_in(&FACTORY_RELATIONS)
        || is_in(&READS)
        || method == "setattribute"
        || [&READS_ITEMS[..], &READS_ROWS, &WRITES]
            .iter()
            .any(|table| table.contains(&method))
}

fn symbol(method: &Found<Function>) -> Symbol {
    Symbol::Method {
        class: method.owner.name.clone(),
        name: method.member.name.clone(),
    }
}

pub(super) fn arguments<'a>(
    call: &'a Call<'a>,
    at: At,
) -> impl Iterator<Item = &'a Expression<'a>> {
    let (skip, take) = match at {
        Only(at) => (at, 1),
        All => (0, usize::MAX),
    };
    let arguments = call.get_argument_list().arguments.iter();
    arguments.skip(skip).take(take).map(Argument::value)
}

/// 文字列か、配列に並べた文字列（値を付けたものでは、キー）。
fn strings<'a>(value: &'a Expression<'a>) -> Vec<&'a LiteralString<'a>> {
    keys(value, true)
}

/// 配列のキー。`with_values` なら、キーのない文字列も含める。
fn keys<'a>(value: &'a Expression<'a>, with_values: bool) -> Vec<&'a LiteralString<'a>> {
    let string = |value: &'a Expression<'a>| match value {
        Expression::Literal(Literal::String(string)) => Some(string),
        _ => None,
    };
    let elements = match value {
        Expression::Array(array) => &array.elements,
        Expression::LegacyArray(array) => &array.elements,
        value => return string(value).filter(|_| with_values).into_iter().collect(),
    };
    let strings = elements.iter().filter_map(|element| match element {
        ArrayElement::KeyValue(element) => string(element.key),
        ArrayElement::Value(element) if with_values => string(element.value),
        _ => None,
    });
    strings.collect()
}

/// `Route::resource('posts', PostController::class)->only(...)` の、コントローラーを書いた引数。
fn registered<'a>(call: &'a Call<'a>) -> Option<&'a Expression<'a>> {
    if let Some(name) = method_name(call)
        && ["resource", "apiresource", "singleton", "apisingleton"].contains(&&*name.to_lowercase())
    {
        return arguments(call, Only(1)).next();
    }
    match call {
        Call::Method(call) => match call.object {
            Expression::Call(call) => registered(call),
            _ => None,
        },
        _ => None,
    }
}
