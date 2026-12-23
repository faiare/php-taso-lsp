//! docblock の構文。タグと型を読むだけで、名前の指すものは知らない。
//!
//! 読めない型は [`TypeSyntax::Unsupported`] として残し、読めた所までを型とみなさない。

mod lexer;
mod mention;
mod parser;

use std::ops::Range;

use serde::{Deserialize, Serialize};

pub(crate) use mention::{Mention, mentions};
pub(crate) use parser::is_callable;
pub use parser::tags;

/// [`tags`] などが返した `part` の、`docblock` の先頭からの位置。
pub(crate) fn offset_of(docblock: &str, part: &str) -> usize {
    part.as_ptr().addr() - docblock.as_ptr().addr()
}

/// タグ 1 つ。
#[derive(Debug, PartialEq)]
pub struct Tag<'a> {
    /// `@` から、読めた所まで（後ろの説明は含まない）。
    pub range: Range<usize>,
    /// `@phpstan-return` のように、静的解析のために詳しく書いたものか。同じ宣言の `@return` より優先する。
    pub is_specific: bool,
    pub kind: TagKind<'a>,
}

#[derive(Debug, PartialEq)]
pub enum TagKind<'a> {
    Param(Typed<'a>),
    Var(Typed<'a>),
    /// `@global`。
    Global(Typed<'a>),
    Return(Option<TypeSyntax<'a>>),
    /// `@property`・`@property-read`・`@property-write`。
    Property {
        r#type: Option<TypeSyntax<'a>>,
        name: Option<Name<'a>>,
    },
    Method {
        returned: Option<TypeSyntax<'a>>,
        name: Option<Name<'a>>,
        parameters: Vec<Typed<'a>>,
        /// `static` と書いてあるか。`static foo()` は、戻り値の型かもしれない。
        is_static: bool,
    },
    Mixin(Option<TypeSyntax<'a>>),
    Template {
        name: Option<&'a str>,
        bound: Option<TypeSyntax<'a>>,
    },
    Extends(Option<TypeSyntax<'a>>),
    Implements(Vec<TypeSyntax<'a>>),
    Use(Option<TypeSyntax<'a>>),
    /// `@phpstan-type`。
    TypeAlias {
        name: Option<&'a str>,
        r#type: Option<TypeSyntax<'a>>,
    },
    /// `@phpstan-import-type`。`class` の別名 `imported` を、`name` で使う。
    ImportType {
        imported: Option<&'a str>,
        class: Option<&'a str>,
        name: Option<&'a str>,
    },
    /// `@phpstan-assert`・`-if-true`・`-if-false`。
    Assert {
        when: AssertWhen,
        /// `!`。その型ではない。
        negated: bool,
        /// `=`。成り立たないときのことは、何も言わない。
        equality: bool,
        r#type: Option<TypeSyntax<'a>>,
        /// 引数・`this`・`this->プロパティ`。
        name: Option<&'a str>,
    },
    Throws(Option<TypeSyntax<'a>>),
    Deprecated,
    Unknown,
}

/// `@phpstan-assert` の成り立つとき。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssertWhen {
    /// 例外を投げずに戻ったとき。
    Returned,
    /// 真を返したとき。
    True,
    /// 偽を返したとき。
    False,
}

/// 型と変数の組。変数の名前に `$` は付けない。
#[derive(Debug, PartialEq)]
pub struct Typed<'a> {
    pub r#type: Option<TypeSyntax<'a>>,
    pub name: Option<&'a str>,
}

/// docblock が宣言するメンバーの名前（`$` は付けない）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Name<'a> {
    pub text: &'a str,
    /// docblock の先頭からの位置。
    pub start: usize,
}

#[derive(Debug, PartialEq)]
pub enum TypeSyntax<'a> {
    /// クラスか、`int` や `non-empty-string` などの決まった名前。
    Name(&'a str),
    This,
    /// 引用符を含む。
    String(&'a str),
    Integer(&'a str),
    Float(&'a str),
    Nullable(Box<Self>),
    Parenthesized(Box<Self>),
    /// `Foo[]`。
    List(Box<Self>),
    Generic {
        name: &'a str,
        arguments: Vec<Self>,
    },
    /// `array{...}`。`sealed` は、末尾に `...` がないこと。
    Shape {
        name: &'a str,
        items: Vec<ShapeItem<'a>>,
        sealed: bool,
    },
    Callable {
        name: &'a str,
        parameters: Vec<Self>,
        returned: Option<Box<Self>>,
    },
    /// `Foo::BAR`・`Foo::BAR_*`。
    Constant {
        class: &'a str,
        constant: &'a str,
    },
    Conditional(Box<Conditional<'a>>),
    Union(Vec<Self>),
    Intersection(Vec<Self>),
    /// 書きかけか、知らない書き方。
    Unsupported,
}

#[derive(Debug, PartialEq)]
pub struct ShapeItem<'a> {
    /// 書かれたとおりのキー（引用符を含む）。
    pub key: Option<&'a str>,
    pub value: TypeSyntax<'a>,
}

/// `$subject is Foo ? Bar : Baz`。
#[derive(Debug, PartialEq)]
pub struct Conditional<'a> {
    pub subject: &'a str,
    /// `is not`。
    pub negated: bool,
    pub is: Option<TypeSyntax<'a>>,
    pub branches: Option<(TypeSyntax<'a>, TypeSyntax<'a>)>,
}
