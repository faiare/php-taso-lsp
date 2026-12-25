//! 推論の結果の受け取り方。

use std::fmt;
use std::sync::Arc;

use mago_syntax::cst::Argument;

use crate::index::{MemberKind, Parameter};
use crate::names::text;
use crate::parse::TextRange;
use crate::types::Type;

/// 名前の指すもの。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Symbol {
    /// 完全な名前（先頭の `\` は付けない）。
    Class(Arc<str>),
    Function(Arc<str>),
    /// `class` は宣言しているクラスかトレイト。
    Method {
        class: Arc<str>,
        name: Arc<str>,
    },
    /// `name` に `$` は付けない。
    Property {
        class: Arc<str>,
        name: Arc<str>,
    },
    Constant {
        class: Arc<str>,
        name: Arc<str>,
    },
    /// クラスの外の定数。
    GlobalConstant(Arc<str>),
    /// 同じファイルの中で、最初に値を入れた場所。
    Variable(TextRange),
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Class(name) | Self::Function(name) | Self::GlobalConstant(name) => {
                f.write_str(name)
            }
            Self::Method { class, name } | Self::Constant { class, name } => {
                write!(f, "{class}::{name}")
            }
            Self::Property { class, name } => write!(f, "{class}::${name}"),
            Self::Variable(range) => write!(f, "@{}", range.start),
        }
    }
}

/// 文字列に書かれたメンバーの名前の、使われ方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// モデルの関係。
    Relation,
    /// 表の列。同じ名前のアクセサーのことがある。
    Column,
    /// 値から読む、プロパティ・関係・アクセサー。
    Key,
    /// フォームや検索の条件にする、プロパティ。
    Field,
    /// ポリシーのメソッド。
    Ability,
    /// コントローラーのメソッド。
    Action,
}

/// 文字列に書かれたメンバーの名前のうち、指すものが決まらないもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub role: Role,
    /// 持ち主のクラス。分からなければ `None`。
    pub class: Option<Arc<str>>,
}

/// 文字列に書かれる、PHP の宣言でないものの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    View,
    /// テンプレートの `<x-…>`。
    Component,
    Config,
    Route,
    Translation,
    /// 環境変数。
    Env,
}

/// 書かれた名前で探して、宣言がどこにも見つからなかったもの。
#[derive(Clone, Copy, Debug)]
pub enum Absent<'a> {
    /// 完全な名前。`use` に書いただけのものは含まない。
    Class(&'a str),
    /// 完全な名前の候補。先のものから探す。
    Function(&'a [String]),
    /// クラスの外の定数。候補は `Function` と同じ。
    Constant(&'a [String]),
    /// `object` の型は分かっている。合併型では、一部のクラスにはあることもある。
    Member {
        object: &'a Type,
        kind: MemberKind,
        /// `$` は付けない。
        name: &'a str,
    },
}

/// 呼び出しと、それを受け取る宣言。
#[derive(Clone, Copy)]
pub struct Received<'a> {
    /// 呼んだ名前。`new` では、クラスを書いた所。
    pub range: TextRange,
    pub arguments: &'a [Argument<'a>],
    /// `arguments` のそれぞれの型。
    pub types: &'a [Type],
    /// 関数かメソッド。
    pub called: &'a Symbol,
    /// 呼び出しに書く引数。
    pub parameters: &'a [Parameter],
    /// 子クラスのものが代わりに呼ばれることはない。
    pub is_exact: bool,
}

impl<'a> Received<'a> {
    /// 引数のそれぞれと、受け取る宣言。展開（`...$list`）からは、位置が分からないので含まない。
    pub fn pairs(
        &self,
    ) -> impl Iterator<Item = (&'a Argument<'a>, Option<&'a Parameter>)> + use<'a> {
        let parameters = self.parameters;
        let variadic = parameters.last().filter(|last| last.variadic);
        let arguments = self.arguments.iter().enumerate();
        arguments.map_while(move |(at, argument)| {
            let parameter = match argument {
                Argument::Positional(argument) if argument.ellipsis.is_some() => return None,
                Argument::Positional(_) => parameters.get(at),
                Argument::Named(argument) => {
                    let name = text(argument.name.value);
                    parameters.iter().find(|p| *p.name == *name)
                }
            };
            Some((argument, parameter.or(variadic)))
        })
    }
}

/// テンプレートに渡すもの。
#[derive(Default)]
pub struct Passed {
    pub variables: Vec<(Arc<str>, Type)>,
    /// `<x-…>` に書いたとおりの名前の属性。変数にしたものは、[`Self::variables`] にも入れる。
    pub attributes: Vec<(Arc<str>, Type)>,
    /// ほかの変数も渡すことがある。
    pub is_open: bool,
}

/// 評価しながら分かったことを受け取る。知らせる順は、評価した順。
///
/// 使うものだけを実装する。
pub trait Observer {
    /// 式の型。代入される変数は、代入した後の型。
    fn expression(&mut self, _range: TextRange, _type: &Type) {}

    /// 名前の指すもの。指すものが分からなければ `None`。
    fn reference(&mut self, _range: TextRange, _symbol: Option<&Symbol>) {}

    /// `@method` か `@property` だけにあるメンバーの名前。`symbol` は、それを書いたクラスのもの。
    ///
    /// 実際にどこで宣言しているかは分からないので、[`Self::reference`] の `symbol` は `None`。
    fn documented(&mut self, _range: TextRange, _symbol: &Symbol) {}

    /// フレームワークがメンバーの名前として読むが、指すものが決まらない文字列。
    fn mention(&mut self, _range: TextRange, _mention: &Mention) {}

    /// クラス `class` のメンバーの名前を、`role` として書く文字列。書きかけのことも、ない名前のこともある。
    fn member_name(&mut self, _range: TextRange, _role: Role, _class: &Arc<str>) {}

    /// 宣言のない、モデル `model` の列の名前と、その値の型。
    fn column(&mut self, _range: TextRange, _model: &Arc<str>, _type: &Type) {}

    /// 名前の宣言が見つからない。[`Self::reference`] の `None` のうち、何を探したかが分かるもの。
    fn absent(&mut self, _range: TextRange, _absent: Absent) {}

    /// 関数・メソッド・クロージャの中身から分かる、戻り値の型。値を返さなければ `void`。
    fn returned(&mut self, _body: TextRange, _type: &Type) {}

    /// 型宣言のある関数・メソッド・クロージャの `return`。`value` は返す式の範囲、`declared` は PHP が確かめる型。
    fn returning(&mut self, _value: TextRange, _type: &Type, _declared: &Type) {}

    /// 変数の名前の場所で、その変数を読むか入れる前に見える変数。`visible` は、名前（`$` は付けない）と型を、
    /// 後に宣言したものから順に作る。名前の分からない変数は含まない。
    fn scope(&mut self, _variable: TextRange, _visible: &dyn Fn() -> Vec<(String, Type)>) {}

    /// 引数を受け取る宣言が、1 つに決まる呼び出し。
    fn received(&mut self, _received: Received) {}

    /// テンプレート `view` に、`passed` を渡して使う。
    fn rendered(&mut self, _view: &str, _passed: &Passed) {}

    /// `kind` の名前として読まれる文字列。`is_required` なら、なければ必ず例外になる。
    fn key(&mut self, _range: TextRange, _kind: KeyKind, _name: &str, _is_required: bool) {}

    /// 関数の呼び出し。`name` は書かれたとおりの名前（先頭の `\` は除く）。
    fn call(&mut self, _range: TextRange, _name: &str, _arguments: &[Type]) {}
}
