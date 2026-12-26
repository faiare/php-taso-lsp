//! フレームワークの決まりで、宣言だけからは分からないもの。
//!
//! 推論と参照の検索は、[`Framework`] だけに尋ねる。規則は、索引と、要約するときに集めた [`facts`] だけを
//! 読み、推論は使わない。規則のあるフレームワークが索引になければ、何もしない。

pub(crate) mod facts;
mod laravel;
mod naming;
pub(crate) mod passed;
mod phpunit;
pub(crate) mod schema;
pub(crate) mod snapshot;
mod symfony;
pub(crate) mod views;

use std::collections::HashSet;
use std::sync::Arc;

use mago_syntax::cst::{AttributeList, Call, ClassLikeMember};

use crate::index::{Class, ClassKind, Found, Function, Index, MemberKind, Visibility};
use crate::infer::{Mention, Observer, Role, Symbol};
use crate::names::NameScope;
use crate::parse::TextRange;
use crate::types::Type;
use laravel::Laravel;
pub(crate) use laravel::{COMPONENTS, Keys, SLOT, component_class};
use symfony::{Doctrine, Symfony};

/// 呼び出しの行き先。
pub(crate) struct Method<'a> {
    pub found: Found<'a, Function>,
    /// 宣言の `static` の指す型。
    pub object: Type,
    /// 宣言とは違う戻り値の型。
    pub returned: Option<Type>,
    /// フレームワークが渡すので、呼び出しには書かない、先頭の引数の数。
    pub supplied: usize,
}

impl<'a> Method<'a> {
    /// 宣言のとおりに呼ぶもの。
    fn declared(found: Found<'a, Function>, object: &Type) -> Self {
        Self {
            found,
            object: object.clone(),
            returned: None,
            supplied: 0,
        }
    }
}

/// 宣言のないプロパティの指すもの。
pub(crate) struct Property {
    /// 宣言がなければ（データベースの列など）`None`。
    pub symbol: Option<Symbol>,
    /// 列の値を持つモデル。
    pub model: Option<Arc<str>>,
    pub r#type: Type,
}

/// テンプレートが、受け取る変数として書いたもの。
pub(crate) struct Declared {
    /// 名前と、渡されないときの型。
    pub variables: Vec<(Arc<str>, Option<Type>)>,
    /// 書いていない属性は、変数でなくなる。
    pub is_complete: bool,
}

/// テンプレートと、渡す変数。
pub(crate) struct Rendered {
    /// ビューの名前。
    pub view: Arc<str>,
    pub given: Vec<(Arc<str>, Type)>,
    /// ほかにも、名前の分からない変数を渡す。
    pub is_open: bool,
    /// 書いた所で見える変数も渡す。
    pub inherits: bool,
}

/// 呼び出しの、テンプレートの使い方。
#[derive(Clone, Copy)]
pub(crate) enum Renders {
    /// この位置の引数がビューの名前で、次が渡す値。
    At(usize),
    /// [`Self::At`] と同じ。書いた所で見える変数も渡す。
    Inheriting(usize),
    /// ビューを選んだ後に、値を足す。
    With,
    /// 一覧の要素ごとに使う。
    Each,
    /// メールの本文。
    Content,
}

/// 文字列に書かれた、メンバーの名前とその場所。
#[derive(Default)]
pub(crate) struct Names {
    pub found: Vec<(TextRange, Symbol)>,
    /// 名前として読まれるが、指すものが決まらないもの。
    pub mentions: Vec<(TextRange, Mention)>,
    /// 持ち主のクラスと使われ方が決まるもの。その名前のメンバーがあるとは限らない。
    offered: Vec<(TextRange, Role, Arc<str>)>,
}

impl Names {
    pub(crate) fn report(self, observer: &mut dyn Observer) {
        for (range, symbol) in self.found {
            observer.reference(range, Some(&symbol));
        }
        for (range, mention) in self.mentions {
            observer.mention(range, &mention);
        }
        for (range, role, class) in self.offered {
            observer.member_name(range, role, &class);
        }
    }

    fn offer(&mut self, range: TextRange, role: Role, class: &Arc<str>) {
        self.offered.push((range, role, class.clone()));
    }

    fn mention(&mut self, range: TextRange, role: Role, class: Option<&Arc<str>>) {
        let class = class.cloned();
        self.mentions.push((range, Mention { role, class }));
    }
}

/// 1 つのファイルを評価する間だけ使う。
pub(crate) struct Framework<'a> {
    index: &'a Index,
    laravel: Option<Laravel<'a>>,
    doctrine: Option<Doctrine<'a>>,
    symfony: Option<Symfony<'a>>,
}

impl<'a> Framework<'a> {
    pub(crate) fn of(index: &'a Index) -> Self {
        Self {
            index,
            laravel: Laravel::of(index),
            doctrine: Doctrine::of(index),
            symfony: Symfony::of(index),
        }
    }

    /// 完全な名前 `name` のクラス。実行時に作られる別名も含める。
    pub(crate) fn class(&self, name: &str) -> Option<&'a Class> {
        self.index
            .class(name)
            .or_else(|| self.index.class(self.alias(name)?))
    }

    /// 索引にないクラスの名前 `name` を別名とする、本当の名前。
    pub(crate) fn alias(&self, name: &str) -> Option<&'a Arc<str>> {
        self.laravel.as_ref()?.alias(name)
    }

    /// `object` のクラス `class` で `name` を呼んだときの行き先。`found` は、宣言から分かるもの。
    ///
    /// `from` は、呼び出しを書いたクラス。
    pub(crate) fn method(
        &self,
        (class, name): (&str, &str),
        object: &Type,
        from: Option<&str>,
        found: Option<Found<'a, Function>>,
    ) -> Option<Method<'a>> {
        let mut method = match &self.laravel {
            Some(laravel) => laravel.method((class, name), object, from, found),
            None => found.map(|found| Method::declared(found, object)),
        }?;
        if let Some(doctrine) = &self.doctrine {
            doctrine.bind(&mut method, object);
        }
        if let Some(symfony) = &self.symfony {
            symfony.bind(&mut method, object);
        }
        Some(method)
    }

    /// `object` のクラス `class` の、実際の宣言のないプロパティ。
    pub(crate) fn property(&self, class: &str, name: &str, object: &Type) -> Option<Property> {
        self.laravel.as_ref()?.property(class, name, object)
    }

    /// `from` の中（外なら `None`）から `->name` で読む、クラス `class` のプロパティの宣言。
    ///
    /// 見えない宣言の代わりに `__get` が読むなら、`@property` だけを探す。
    pub(crate) fn read_property(
        &self,
        class: &str,
        name: &str,
        from: Option<&str>,
    ) -> Option<Found<'a, crate::index::Property>> {
        let found = self.index.property(class, name)?;
        if self.is_hidden(class, &found, from) {
            self.index.documented_property(class, name)
        } else {
            Some(found)
        }
    }

    /// クラス `class` のプロパティ `found` が `from` の中から見えず、代わりに `__get` が読むか。
    fn is_hidden(
        &self,
        class: &str,
        found: &Found<crate::index::Property>,
        from: Option<&str>,
    ) -> bool {
        let Some(laravel) = &self.laravel else {
            return false;
        };
        // トレイトの中から見えるかは、使うクラスで決まる。
        let is_trait = |from| {
            let from = self.index.class(from);
            from.is_some_and(|from| from.kind == ClassKind::Trait)
        };
        found.is_declared
            && (found.member.private || found.member.protected)
            && !self
                .index
                .is_property_visible(found.user, &found.member.name, from)
            && !from.is_some_and(is_trait)
            && laravel.reads_by_name(class)
    }

    /// `object` のクラス `class` で呼べる、宣言だけからは分からないメソッド。呼ぶときの名前と、
    /// [`Self::method`] の答え。`name` が `wanted` のものだけを返す。
    ///
    /// `through_instance` なら `->` で、でなければ `::` で呼ぶ。
    pub(crate) fn methods(
        &self,
        (class, object): (&str, &Type),
        through_instance: bool,
        from: Option<&str>,
        wanted: &dyn Fn(&str) -> bool,
    ) -> Vec<(String, Method<'a>)> {
        let laravel = self.laravel.as_ref();
        let mut names = laravel.map_or_else(Vec::new, |laravel| {
            laravel.method_names((class, object), through_instance, from, wanted)
        });
        let mut seen = HashSet::new();
        names.retain(|name| seen.insert(name.to_lowercase()));
        let methods = names.into_iter().filter_map(|name| {
            let found = self.index.method(class, &name);
            let is_documented = found.is_some();
            let method = self.method((class, &name), object, from, found)?;
            // `@method` のとおりにしか分からないなら、書かれているもの。
            (method.found.is_declared || !is_documented).then_some((name, method))
        });
        methods.collect()
    }

    /// `object` のクラス `class` の、どこにも書かれていないか、宣言が `from` から見えないプロパティ。名前と、
    /// [`Self::property`] の答え。
    pub(crate) fn properties(
        &self,
        (class, object): (&str, &Type),
        from: Option<&str>,
        wanted: &dyn Fn(&str) -> bool,
    ) -> Vec<(String, Property)> {
        let laravel = self.laravel.as_ref();
        let mut names = laravel.map_or_else(Vec::new, |laravel| laravel.property_names(class));
        let is_hidden = |name: &str| {
            let found = self.index.property(class, name);
            found.is_some_and(|found| self.is_hidden(class, &found, from))
        };
        // 見えない宣言と同じ名前の `@property`。メンバーの一覧には、宣言の方だけがある。
        let documented = |name: &str| {
            let found = self.index.documented_property(class, name)?;
            is_hidden(name).then(|| match found.r#type.bind(object, object) {
                open if open.has_placeholders() => Type::Missing,
                known => known,
            })
        };
        if laravel.is_some_and(|laravel| laravel.reads_by_name(class)) {
            let members = self.index.members(class).into_iter();
            let members = members.filter(|member| {
                member.kind == MemberKind::Property
                    && member.visibility != Visibility::Public
                    && documented(member.name).is_some()
            });
            names.extend(members.map(|member| member.name.to_string()));
        }
        let mut seen = HashSet::new();
        names.retain(|name| {
            wanted(name)
                && (self.index.property(class, name).is_none() || is_hidden(name))
                && seen.insert(name.clone())
        });
        let properties = names.into_iter().filter_map(|name| {
            let property = self.property(class, &name, object);
            let property = match documented(&name).filter(Type::is_defined) {
                Some(r#type) => Property {
                    symbol: None,
                    model: None,
                    r#type,
                },
                None => property?,
            };
            Some((name, property))
        });
        properties.collect()
    }

    /// 文字列に `role` として書ける、クラス `class` のメンバーの名前と型。
    pub(crate) fn offered(&self, role: Role, class: &str) -> Vec<(String, Type)> {
        let laravel = self.laravel.as_ref();
        laravel.map_or_else(Vec::new, |laravel| laravel.offered(role, class))
    }

    /// 文字列に書いた、モデル `class` の列 `name` を読んだものと、それを書いた `@property`。その名前の列が
    /// なければ `None`。
    ///
    /// 列の名前なので、同じ名前の宣言されたプロパティは見ない。
    pub(crate) fn written_column(
        &self,
        class: &str,
        name: &str,
    ) -> Option<(Property, Option<Symbol>)> {
        let column = self.laravel.as_ref()?.written_column(class, name)?;
        let documented = self.index.documented_property(class, name);
        let documented = documented.map(|found| Symbol::Property {
            class: found.owner.name.clone(),
            name: found.member.name.clone(),
        });
        Some((column, documented))
    }

    /// メンバーをほかの値に渡すクラス `class` の、渡す先のクラス。先が決まらなければ `Some(None)`。
    pub(crate) fn wrapped(&self, class: &str) -> Option<Option<Arc<str>>> {
        self.laravel.as_ref()?.wrapped(class)
    }

    /// `called` の、テンプレートの使い方。使わなければ `None`。
    pub(crate) fn renders(&self, called: &Symbol) -> Option<Renders> {
        self.laravel.as_ref()?.renders(called)
    }

    /// `object` の宣言のないメソッド `name` が、`with` と同じように渡す変数（`withPost` の `post`）。
    pub(crate) fn given_by_name(&self, object: &Type, name: &str) -> Option<Arc<str>> {
        self.laravel.as_ref()?;
        laravel::given_by_name(object, name)
    }

    /// Blade のディレクティブ `name`（`@` を含む）の、テンプレートの使い方。
    pub(crate) fn included(&self, name: &[u8]) -> Option<Renders> {
        self.laravel.as_ref()?;
        laravel::included(name)
    }

    /// `called` の引数に書く、設定やビューの名前。
    pub(crate) fn keys(&self, called: &Symbol) -> Option<Keys> {
        self.laravel.as_ref()?.keys(called)
    }

    /// Blade のディレクティブ `name`（`@` を含む）の引数に書く、ビューなどの名前。
    pub(crate) fn directive_keys(&self, name: &[u8]) -> Option<Keys> {
        self.laravel.as_ref()?;
        laravel::directive_keys(name)
    }

    /// Blade のディレクティブ `name`（`@` を含む）が、テンプレートの受け取る変数として書いたもの。
    pub(crate) fn declared(&self, name: &[u8], arguments: &[Type]) -> Option<Declared> {
        self.laravel.as_ref()?;
        laravel::declared(name, arguments)
    }

    /// `<x-name>` の属性が変数になるテンプレート。
    pub(crate) fn component(&self, name: &str) -> Vec<String> {
        let laravel = self.laravel.as_ref();
        laravel.map_or_else(Vec::new, |laravel| laravel.component(name))
    }

    /// `<x-…>` の属性 `name` で渡す変数。
    pub(crate) fn attribute_variable(&self, name: &str) -> Option<Arc<str>> {
        self.laravel.as_ref()?;
        laravel::attribute_variable(name)
    }

    /// `<x-slot:name>`（`is_inline`）か `<x-slot name="name">` で渡す変数。
    pub(crate) fn slot_variable(&self, name: &str, is_inline: bool) -> Option<Arc<str>> {
        self.laravel.as_ref()?;
        laravel::slot_variable(name, is_inline)
    }

    /// どのテンプレートでも使える変数。
    pub(crate) fn shared(&self) -> Vec<(&'static str, Type)> {
        let laravel = self.laravel.as_ref();
        laravel.map_or_else(Vec::new, Laravel::shared)
    }

    /// クラス `class` の `public` のプロパティが、使うテンプレートの変数になるか。
    pub(crate) fn exposes_properties(&self, class: &str) -> bool {
        let laravel = self.laravel.as_ref();
        laravel.is_some_and(|laravel| laravel.exposes_properties(class))
    }

    /// クラス `class` の使うテンプレートで、`$this` が使えるか。
    pub(crate) fn exposes_itself(&self, class: &str) -> bool {
        let laravel = self.laravel.as_ref();
        laravel.is_some_and(|laravel| laravel.exposes_itself(class))
    }

    /// Blade の `directive` のブロックの中だけで使える変数。
    pub(crate) fn given(&self, directive: &[u8]) -> Option<(&'static str, Type)> {
        self.laravel.as_ref()?;
        laravel::given(directive)
    }

    /// Blade の `directive` が、`arguments` を受け取って値を入れる変数。
    pub(crate) fn injected(
        &self,
        directive: &[u8],
        arguments: &[Type],
    ) -> Option<(Arc<str>, Type)> {
        let laravel = self.laravel.as_ref()?;
        laravel.injected(directive, arguments)
    }

    /// 型の書かれていないプロパティ `name` の値。
    pub(crate) fn value(&self, class: &str, name: &str) -> Option<Type> {
        self.laravel.as_ref()?.value(class, name)
    }

    /// `role` の名前が、`symbol` を指しうるか。
    pub(crate) fn fits(&self, role: Role, symbol: &Symbol) -> bool {
        match symbol {
            Symbol::Property { .. } => matches!(role, Role::Key | Role::Field),
            Symbol::Method { class, name } => {
                let laravel = self.laravel.as_ref();
                laravel.is_some_and(|laravel| laravel.fits(role, class, name))
            }
            _ => false,
        }
    }

    /// 引数の値で決まる、呼び出しの型。
    pub(crate) fn returned(&self, called: Option<&Symbol>, arguments: &[Type]) -> Option<Type> {
        let called = called?;
        let laravel = self.laravel.as_ref();
        laravel
            .and_then(|laravel| laravel.returned(called, arguments))
            .or_else(|| self.doctrine.as_ref()?.returned(called, arguments))
            .or_else(|| self.symfony.as_ref()?.returned(called, arguments))
    }

    /// 呼び出しの引数の文字列に書かれたもの。`receiver` は呼ぶ相手、`from` は呼び出しを書いたクラス。
    pub(crate) fn names_in(
        &self,
        call: &Call,
        called: Option<&Symbol>,
        receiver: &Type,
        from: Option<&str>,
        names: &NameScope,
    ) -> Names {
        let laravel = self.laravel.as_ref();
        let mut written = laravel.map_or_else(Names::default, |laravel| {
            laravel.names_in(call, called, receiver, from, names)
        });
        if let Some(doctrine) = &self.doctrine {
            doctrine.names_in(call, receiver, &mut written);
        }
        if let Some(symfony) = &self.symfony {
            symfony.names_in(call, called, receiver, names, &mut written.found);
            symfony.fields_in(call, called, from, &mut written);
        }
        written
    }

    /// クラス `class` の属性と、決まったメンバーの中の文字列に書かれたもの。
    pub(crate) fn names_in_class(
        &self,
        class: &str,
        attributes: &[AttributeList],
        members: &[ClassLikeMember],
        names: &NameScope,
    ) -> Names {
        let mut written = Names::default();
        if let Some(laravel) = &self.laravel {
            laravel.names_in_class(class, attributes, members, names, &mut written);
        }
        if let Some(doctrine) = &self.doctrine {
            doctrine.names_in_class(class, attributes, members, names, &mut written.found);
        }
        if let Some(symfony) = &self.symfony {
            symfony.names_in_class(class, attributes, members, names, &mut written.found);
        }
        phpunit::names_in_class(self.index, class, members, names, &mut written.found);
        written
    }
}

/// 宣言とは違う綴りで `symbol` を使うときの名前。
pub(crate) fn other_names(index: &Index, symbol: &Symbol) -> Vec<String> {
    Laravel::of(index).map_or_else(Vec::new, |laravel| laravel.other_names(symbol))
}
