//! フレームワークの決まりで、宣言だけからは分からないもの。
//!
//! 推論と参照の検索は、[`Framework`] だけに尋ねる。規則は、索引と、要約するときに集めた [`facts`] だけを
//! 読み、推論は使わない。規則のあるフレームワークが索引になければ、何もしない。

pub(crate) mod facts;
mod laravel;

use std::sync::Arc;

use mago_syntax::cst::Call;

use crate::index::{Class, Found, Function, Index};
use crate::infer::Symbol;
use crate::names::NameScope;
use crate::parse::TextRange;
use crate::types::Type;
use laravel::Laravel;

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
}

impl<'a> Framework<'a> {
    pub(crate) fn of(index: &'a Index) -> Self {
        Self {
            index,
            laravel: Laravel::of(index),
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
        match &self.laravel {
            Some(laravel) => laravel.method((class, name), object, from, found),
            None => found.map(|found| Method::declared(found, object)),
        }
    }

    /// `object` のクラス `class` の、実際の宣言のないプロパティ。
    pub(crate) fn property(&self, class: &str, name: &str, object: &Type) -> Option<Property> {
        self.laravel.as_ref()?.property(class, name, object)
    }

    /// 引数の値で決まる、呼び出しの型。
    pub(crate) fn returned(&self, called: Option<&Symbol>, arguments: &[Type]) -> Option<Type> {
        self.laravel.as_ref()?.returned(called?, arguments)
    }

    /// 呼び出しの引数の文字列に書かれた、メソッドの名前とその場所。`receiver` は呼ぶ相手。
    pub(crate) fn names_in(
        &self,
        call: &Call,
        called: Option<&Symbol>,
        receiver: &Type,
        names: &NameScope,
    ) -> Vec<(TextRange, Symbol)> {
        self.laravel.as_ref().map_or_else(Vec::new, |laravel| {
            laravel.names_in(call, called, receiver, names)
        })
    }
}

/// 宣言とは違う綴りで `symbol` を使うときの名前。
pub(crate) fn other_names(index: &Index, symbol: &Symbol) -> Vec<String> {
    Laravel::of(index).map_or_else(Vec::new, |laravel| laravel.other_names(symbol))
}
