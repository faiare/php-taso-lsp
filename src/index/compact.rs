//! 要約を小さくする。要約はずっと持ち続け、索引のメモリのほとんどを占める。

use super::{
    Assert, Class, ClassDocs, ClassKind, Constant, ConstantValue, FileSummary, Function,
    FunctionDocs, Parameter, Property, Template, TraitAlias, Visibility, Words,
};
use crate::compact::{already_compact, compact};
use crate::docblock::AssertWhen;
use crate::framework::facts::{ClassFacts, FileFacts};
use crate::parse::TextRange;

compact! {
    FileSummary { classes, functions, words, constants, framework }
    Class {
        name, kind, range, parents, interfaces, traits, excluded, aliases, backing, methods,
        properties, constants, documented, r#abstract, r#final, deprecated,
        attribute, framework,
    }
    ClassDocs { templates, aliases, ancestors, mixins, methods, properties }
    Template { name, bound }
    TraitAlias { r#trait, method, alias, visibility }
    Function {
        name, range, parameters, returned, enforced, documented, private, protected, r#static,
        r#abstract, deprecated,
    }
    FunctionDocs { templates, returns, declared, asserts }
    Assert { target, when, r#type, exact, negated, equality }
    Parameter {
        name, r#type, documented, declared, default, enforced, by_reference, variadic,
    }
    Property {
        name, range, r#type, declared, enforced, private, protected, r#static, readonly,
        deprecated, hooked,
    }
    Constant { name, range, r#type, private, protected, deprecated, value, conditional }
}

already_compact!(
    AssertWhen,
    ClassKind,
    TextRange,
    Visibility,
    Words,
    // 式は書かれた所ごとに違い、`use` の表は宣言の間でもう共有している。
    ConstantValue,
    // 持つファイルが少なく、全部で 1 MB に満たない。
    ClassFacts,
    FileFacts,
);
