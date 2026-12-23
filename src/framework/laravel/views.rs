//! ビューに渡す変数。

use std::sync::Arc;

use mago_syntax::cst::{Call, ClassLikeMemberSelector, Expression, Literal, LiteralString};

use super::{Laravel, lower_first, strip_word};
use crate::framework::{Rendered, Renders};
use crate::infer::Symbol;
use crate::names::text;
use crate::types::{ArrayKey, Type};

/// ビューの名前を受け取るメソッドと、その名前の位置。渡す値は、その次。
const RENDERS: [(&str, &str, usize); 10] = [
    ("Illuminate\\Contracts\\View\\Factory", "make", 0),
    ("Illuminate\\View\\Factory", "make", 0),
    ("Illuminate\\Contracts\\Routing\\ResponseFactory", "view", 0),
    ("Illuminate\\Routing\\ResponseFactory", "view", 0),
    ("Illuminate\\Routing\\Router", "view", 1),
    (MAILABLE, "view", 0),
    (MAILABLE, "markdown", 0),
    (MAIL_MESSAGE, "view", 0),
    (MAIL_MESSAGE, "markdown", 0),
    ("Barryvdh\\DomPDF\\PDF", "loadView", 0),
];
/// `with` で、選んだビューに値を足すクラス。
const EXTENDABLE: [&str; 4] = [
    "Illuminate\\Contracts\\View\\View",
    "Illuminate\\View\\View",
    MAILABLE,
    MAIL_MESSAGE,
];
/// `public` のプロパティを、使うビューの変数にするクラス。
const EXPOSING: [&str; 3] = ["Illuminate\\View\\Component", MAILABLE, LIVEWIRE];

const CONTENT: &str = "Illuminate\\Mail\\Mailables\\Content";
const LIVEWIRE: &str = "Livewire\\Component";
const MAILABLE: &str = "Illuminate\\Mail\\Mailable";
const MAIL_MESSAGE: &str = "Illuminate\\Notifications\\Messages\\MailMessage";

/// どのビューでも使える変数。`$attributes` と `$slot` は、コンポーネントのものだけ。
const SHARED: [(&str, &str); 5] = [
    ("__env", "Illuminate\\View\\Factory"),
    ("app", super::APPLICATION),
    ("attributes", "Illuminate\\View\\ComponentAttributeBag"),
    ("errors", "Illuminate\\Support\\ViewErrorBag"),
    ("slot", "Illuminate\\View\\ComponentSlot"),
];

impl Laravel<'_> {
    pub(in crate::framework) fn shared(&self) -> Vec<(&'static str, Type)> {
        let shared = SHARED.into_iter();
        shared.map(|(name, t)| (name, Type::class(t))).collect()
    }

    pub(in crate::framework) fn renders(&self, called: &Symbol) -> Option<Renders> {
        match called {
            Symbol::Function(name) if **name == *"view" => Some(Renders::At(0)),
            Symbol::Method { class, name } => match &**name {
                "with" if EXTENDABLE.contains(&&**class) => Some(Renders::With),
                "__construct" if **class == *CONTENT => Some(Renders::Content),
                name => {
                    let mut renders = RENDERS.iter();
                    let found = renders.find(|(c, method, _)| **class == **c && name == *method);
                    found.map(|(_, _, position)| Renders::At(*position))
                }
            },
            _ => None,
        }
    }

    /// クラス `class` の `public` のプロパティが、使うビューの変数になるか。
    pub(in crate::framework) fn exposes_properties(&self, class: &str) -> bool {
        let mut parents = EXPOSING.iter();
        parents.any(|parent| self.index.is_subclass(class, parent))
    }

    /// クラス `class` の使うビューで、`$this` が使えるか。
    pub(in crate::framework) fn exposes_itself(&self, class: &str) -> bool {
        self.index.is_subclass(class, LIVEWIRE)
    }
}

/// ビューの `withPost($post)` の `post`。
pub(in crate::framework) fn given_by_name(object: &Type, name: &str) -> Option<Arc<str>> {
    let class = object.class_name()?;
    let is_view = EXTENDABLE[..2].contains(&&**class);
    let variable = strip_word(name, "with").filter(|_| is_view)?;
    Some(lower_first(variable).into())
}

/// Blade のディレクティブ `name`（`@` を含む）の、テンプレートの使い方。
pub(in crate::framework) fn included(name: &[u8]) -> Option<Renders> {
    match &*name.to_ascii_lowercase() {
        b"@include" | b"@includeif" | b"@extends" => Some(Renders::Inheriting(0)),
        b"@includewhen" | b"@includeunless" => Some(Renders::Inheriting(1)),
        b"@includeisolated" | b"@component" => Some(Renders::At(0)),
        b"@each" => Some(Renders::Each),
        _ => None,
    }
}

/// `@props(['type' => 'info', 'message'])` の `type` と `message`。渡す値は、既定値と違う型のことがある。
pub(in crate::framework) fn declared(name: &[u8], arguments: &[Type]) -> Vec<Arc<str>> {
    let is_declaration = [&b"@props"[..], b"@aware"].contains(&name);
    let [Type::ArrayLiteral(entries), ..] = arguments else {
        return Vec::new();
    };
    let names = entries.iter().filter_map(|entry| match entry {
        (ArrayKey::String(name), _) | (ArrayKey::Int(_), Type::StringLiteral(name)) => {
            Some(name.clone())
        }
        _ => None,
    });
    names.filter(|_| is_declaration).collect()
}

impl Renders {
    /// 使うビュー。`object` はメソッドを呼んだもの、`arguments` は、宣言の順に並べた引数の型。
    pub(crate) fn rendered(
        self,
        object: Option<&Expression>,
        arguments: &[Option<&Type>],
    ) -> Vec<Rendered> {
        let get = |position: usize| arguments.get(position).copied().flatten();
        let at = |position, values, inherits| {
            let Some(Type::StringLiteral(view)) = get(position) else {
                return None;
            };
            Some(Rendered::new(view.clone(), get(values), inherits))
        };
        match self {
            Self::At(position) => at(position, position + 1, false).into_iter().collect(),
            Self::Inheriting(position) => at(position, position + 1, true).into_iter().collect(),
            // 4 つの書き方のどれでも選べて、値はどれにも渡る。
            Self::Content => (0..4).filter_map(|view| at(view, 4, false)).collect(),
            Self::With => {
                let Some(view) = object.and_then(chosen) else {
                    return Vec::new();
                };
                vec![match (get(0), get(1)) {
                    (Some(Type::StringLiteral(name)), value) => Rendered {
                        view,
                        given: vec![(name.clone(), value.cloned().unwrap_or(Type::Null))],
                        is_open: false,
                        inherits: false,
                    },
                    (values, _) => Rendered::new(view, values, false),
                }]
            }
            Self::Each => {
                let (Some(Type::StringLiteral(view)), Some(list), Some(Type::StringLiteral(name))) =
                    (get(0), get(1), get(2))
                else {
                    return Vec::new();
                };
                vec![Rendered {
                    view: view.clone(),
                    given: vec![(name.clone(), list.value_type())],
                    is_open: false,
                    inherits: false,
                }]
            }
        }
    }
}

impl Rendered {
    fn new(view: Arc<str>, values: Option<&Type>, inherits: bool) -> Self {
        let mut rendered = Self {
            view,
            given: Vec::new(),
            is_open: false,
            inherits,
        };
        match values {
            None => {}
            Some(Type::ArrayLiteral(values)) => {
                for (key, value) in values.iter() {
                    if let ArrayKey::String(name) = key {
                        rendered.given.push((name.clone(), value.clone()));
                    }
                }
            }
            Some(_) => rendered.is_open = true,
        }
        rendered
    }
}

/// `view('a')->with(…)->with(…)` の `a`。
fn chosen(mut object: &Expression) -> Option<Arc<str>> {
    loop {
        let list = match object {
            Expression::Call(Call::Method(call)) => match &call.method {
                ClassLikeMemberSelector::Identifier(name)
                    if [&b"make"[..], b"view", b"markdown"].contains(&name.value) =>
                {
                    &call.argument_list
                }
                _ => {
                    object = call.object;
                    continue;
                }
            },
            Expression::Call(call) => call.get_argument_list(),
            _ => return None,
        };
        return match list.arguments.iter().next()?.value() {
            Expression::Literal(Literal::String(LiteralString {
                value: Some(name), ..
            })) => Some(text(name).into()),
            _ => None,
        };
    }
}
