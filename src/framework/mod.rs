//! フレームワークの決まりで、宣言だけからは分からないもの。
//!
//! 推論と参照の検索は、[`Framework`] だけに尋ねる。規則は、索引と、要約するときに集めた [`facts`] だけを
//! 読み、推論は使わない。規則のあるフレームワークが索引になければ、何もしない。

pub(crate) mod facts;
mod laravel;
mod symfony;

use std::collections::HashSet;
use std::sync::Arc;

use mago_syntax::cst::{AttributeList, Call, ClassLikeMember};

use crate::index::{Class, Found, Function, Index};
use crate::infer::Symbol;
use crate::names::NameScope;
use crate::parse::TextRange;
use crate::types::Type;
use laravel::Laravel;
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
    pub r#type: Type,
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
            laravel.method_names((class, object), through_instance, from)
        });
        let mut seen = HashSet::new();
        names.retain(|name| wanted(name) && seen.insert(name.to_lowercase()));
        let methods = names.into_iter().filter_map(|name| {
            let found = self.index.method(class, &name);
            let is_documented = found.is_some();
            let method = self.method((class, &name), object, from, found)?;
            // `@method` のとおりにしか分からないなら、書かれているもの。
            (method.found.is_declared || !is_documented).then_some((name, method))
        });
        methods.collect()
    }

    /// `object` のクラス `class` の、どこにも書かれていないプロパティ。名前と、[`Self::property`] の答え。
    pub(crate) fn properties(
        &self,
        (class, object): (&str, &Type),
        wanted: &dyn Fn(&str) -> bool,
    ) -> Vec<(String, Property)> {
        let laravel = self.laravel.as_ref();
        let mut names = laravel.map_or_else(Vec::new, |laravel| laravel.property_names(class));
        let mut seen = HashSet::new();
        names.retain(|name| {
            wanted(name) && self.index.property(class, name).is_none() && seen.insert(name.clone())
        });
        let properties = names.into_iter().filter_map(|name| {
            let property = self.property(class, &name, object)?;
            Some((name, property))
        });
        properties.collect()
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

    /// 呼び出しの引数の文字列に書かれた、メンバーの名前とその場所。`receiver` は呼ぶ相手。
    pub(crate) fn names_in(
        &self,
        call: &Call,
        called: Option<&Symbol>,
        receiver: &Type,
        names: &NameScope,
    ) -> Vec<(TextRange, Symbol)> {
        let laravel = self.laravel.as_ref();
        let mut found = laravel.map_or_else(Vec::new, |laravel| {
            laravel.names_in(call, called, receiver, names)
        });
        if let Some(doctrine) = &self.doctrine {
            doctrine.names_in(call, receiver, &mut found);
        }
        if let Some(symfony) = &self.symfony {
            symfony.names_in(call, called, receiver, names, &mut found);
        }
        found
    }

    /// クラス `class` の属性と、決まったメソッドの中の文字列に書かれた、メンバーの名前とその場所。
    pub(crate) fn names_in_class(
        &self,
        class: &str,
        attributes: &[AttributeList],
        members: &[ClassLikeMember],
        names: &NameScope,
    ) -> Vec<(TextRange, Symbol)> {
        let mut found = Vec::new();
        if let Some(doctrine) = &self.doctrine {
            doctrine.names_in_class(class, attributes, members, names, &mut found);
        }
        if let Some(symfony) = &self.symfony {
            symfony.names_in_class(class, attributes, members, names, &mut found);
        }
        found
    }
}

/// 宣言とは違う綴りで `symbol` を使うときの名前。
pub(crate) fn other_names(index: &Index, symbol: &Symbol) -> Vec<String> {
    Laravel::of(index).map_or_else(Vec::new, |laravel| laravel.other_names(symbol))
}
