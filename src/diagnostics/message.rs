//! 誤りの中身と、利用者に見せる文。

use super::Kind;
use crate::infer::Symbol;
use crate::locale::{Locale, localized};
use crate::types::Type;

/// 誤りの中身。
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// 記号の書き忘れ。
    MissingToken(&'static str),
    /// 書けない所に書いたもの。
    UnexpectedToken(String),
    UnexpectedCharacter,
    /// 記号を書く前に、ファイルが終わった。
    EndedBefore(&'static str),
    Ended,
    UnclosedString,
    UndefinedClass(String),
    UndefinedFunction(String),
    UndefinedConstant(String),
    UndefinedMethod {
        class: String,
        name: String,
    },
    /// `name` に `$` は付けない。
    UndefinedProperty {
        class: String,
        name: String,
    },
    UndefinedClassConstant {
        class: String,
        name: String,
    },
    /// `$` の付いた名前。
    UndefinedVariable(String),
    /// `argument` に `$` は付けない。
    MissingArgument {
        called: Symbol,
        argument: String,
    },
    UnknownArgument {
        called: Symbol,
        argument: String,
    },
    ArgumentType {
        called: Symbol,
        parameter: String,
        accepted: Type,
        given: Type,
    },
    ReturnType {
        accepted: Type,
        given: Type,
    },
    UndefinedView(String),
    /// ファイルの中での名前。
    UnusedImport(String),
}

impl Message {
    #[must_use]
    pub fn kind(&self) -> Kind {
        match self {
            Self::MissingToken(_)
            | Self::UnexpectedToken(_)
            | Self::UnexpectedCharacter
            | Self::EndedBefore(_)
            | Self::Ended
            | Self::UnclosedString => Kind::Syntax,
            Self::UndefinedClass(_) => Kind::UndefinedClass,
            Self::UndefinedFunction(_) => Kind::UndefinedFunction,
            Self::UndefinedConstant(_) => Kind::UndefinedConstant,
            Self::UndefinedMethod { .. } => Kind::UndefinedMethod,
            Self::UndefinedProperty { .. } => Kind::UndefinedProperty,
            Self::UndefinedClassConstant { .. } => Kind::UndefinedClassConstant,
            Self::UndefinedVariable(_) => Kind::UndefinedVariable,
            Self::MissingArgument { .. } => Kind::MissingArgument,
            Self::UnknownArgument { .. } => Kind::UnknownArgument,
            Self::ArgumentType { .. } => Kind::ArgumentType,
            Self::ReturnType { .. } => Kind::ReturnType,
            Self::UndefinedView(_) => Kind::UndefinedView,
            Self::UnusedImport(_) => Kind::UnusedImport,
        }
    }

    #[must_use]
    pub fn text(&self, locale: Locale) -> String {
        match self {
            Self::MissingToken(token) => {
                localized!(locale, "Expected `{token}`", "`{token}` がありません")
            }
            Self::UnexpectedToken(written) => localized!(
                locale,
                "Unexpected `{written}`",
                "ここに `{written}` は書けません"
            ),
            Self::UnexpectedCharacter => {
                localized!(locale, "Unexpected character", "ここにこの文字は書けません")
            }
            Self::EndedBefore(token) => localized!(
                locale,
                "Unexpected end of file, expected `{token}`",
                "`{token}` がないまま、ファイルが終わっています"
            ),
            Self::Ended => localized!(
                locale,
                "Unexpected end of file",
                "書きかけのまま、ファイルが終わっています"
            ),
            Self::UnclosedString => {
                localized!(locale, "Unterminated string", "文字列が閉じられていません")
            }
            Self::UndefinedClass(name) => localized!(
                locale,
                "Class `{name}` not found",
                "クラス `{name}` が見つかりません"
            ),
            Self::UndefinedFunction(name) => localized!(
                locale,
                "Function `{name}` not found",
                "関数 `{name}` が見つかりません"
            ),
            Self::UndefinedConstant(name) => localized!(
                locale,
                "Constant `{name}` not found",
                "定数 `{name}` が見つかりません"
            ),
            Self::UndefinedMethod { class, name } => localized!(
                locale,
                "Method `{name}` does not exist on `{class}`",
                "`{class}` にメソッド `{name}` はありません"
            ),
            Self::UndefinedProperty { class, name } => localized!(
                locale,
                "Property `${name}` does not exist on `{class}`",
                "`{class}` にプロパティ `${name}` はありません"
            ),
            Self::UndefinedClassConstant { class, name } => localized!(
                locale,
                "Constant `{name}` does not exist on `{class}`",
                "`{class}` に定数 `{name}` はありません"
            ),
            Self::UndefinedVariable(name) => localized!(
                locale,
                "Variable `{name}` is never assigned a value",
                "変数 `{name}` に値を入れている所がありません"
            ),
            Self::MissingArgument { called, argument } => localized!(
                locale,
                "Missing argument `${argument}` in call to `{called}`",
                "`{called}` に渡す引数 `${argument}` がありません"
            ),
            Self::UnknownArgument { called, argument } => localized!(
                locale,
                "`{called}` has no parameter `${argument}`",
                "`{called}` に引数 `${argument}` はありません"
            ),
            Self::ArgumentType {
                called,
                parameter,
                accepted,
                given,
            } => localized!(
                locale,
                "Parameter `${parameter}` of `{called}` expects `{accepted}`, but `{given}` is given",
                "`{called}` の引数 `${parameter}` は `{accepted}` なので、`{given}` は渡せません"
            ),
            Self::ReturnType { accepted, given } => localized!(
                locale,
                "The return type is `{accepted}`, but `{given}` is returned",
                "戻り値の型は `{accepted}` なので、`{given}` は返せません"
            ),
            Self::UndefinedView(name) => localized!(
                locale,
                "View `{name}` not found",
                "ビュー `{name}` がありません"
            ),
            Self::UnusedImport(alias) => localized!(
                locale,
                "`{alias}` is not used",
                "`{alias}` は使われていません"
            ),
        }
    }
}
