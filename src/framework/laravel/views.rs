//! ビューに渡す変数。

use std::sync::Arc;

use mago_syntax::cst::{Call, ClassLikeMemberSelector, Expression, Literal, LiteralString};

use super::{Laravel, lower_first, strip_word};
use crate::framework::views::component_views;
use crate::framework::{Declared, Rendered, Renders};
use crate::index::{Class, Index};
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

/// クラスのコンポーネントの名前空間。
pub(crate) const COMPONENTS: &str = "App\\View\\Components\\";
/// `<x-slot>` で渡す中身。
pub(crate) const SLOT: &str = "Illuminate\\View\\ComponentSlot";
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
    ("slot", SLOT),
];

/// `<x-name>` のクラス。
pub(crate) fn component_class<'a>(index: &'a Index, name: &str) -> Option<&'a Class> {
    let pieces: Vec<_> = name.split('.').map(studly).collect();
    let class = format!("{COMPONENTS}{}", pieces.join("\\"));
    let inner = format!("{class}\\{}", pieces.last()?);
    index.class(&class).or_else(|| index.class(&inner))
}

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

    /// `<x-name>` の属性が変数になるビュー。クラスがあれば、属性はコンストラクターに渡るので、ない。
    pub(in crate::framework) fn component(&self, name: &str) -> Vec<String> {
        if name.contains("::") || component_class(self.index, name).is_some() {
            return Vec::new();
        }
        component_views(name).into()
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

/// `<x-…>` の属性 `name` で渡す変数。
pub(in crate::framework) fn attribute_variable(name: &str) -> Option<Arc<str>> {
    variable(lower_first(&studly(name)))
}

/// `<x-slot:name>` か `<x-slot name="name">` で渡す変数。`-` を読み替えるのは、`is_inline`（前者）だけ。
pub(in crate::framework) fn slot_variable(name: &str, is_inline: bool) -> Option<Arc<str>> {
    if is_inline && name.contains('-') {
        attribute_variable(name)
    } else {
        variable(name.to_owned())
    }
}

/// `name` が、変数の名前に使えるなら返す。
fn variable(name: String) -> Option<Arc<str>> {
    let is_letter = |letter: char| letter.is_alphanumeric() || letter == '_';
    let starts = name.starts_with(|first: char| is_letter(first) && !first.is_ascii_digit());
    (starts && name.chars().all(is_letter)).then(|| name.into())
}

fn studly(name: &str) -> String {
    let words = name.split(['-', '_']).filter(|word| !word.is_empty());
    let words = words.map(|word| {
        let (first, rest) = word.split_at(word.chars().next().map_or(0, char::len_utf8));
        first.to_uppercase() + rest
    });
    words.collect()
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

/// `@props(['type' => 'info', 'message'])` か `@aware([…])`。
pub(in crate::framework) fn declared(name: &[u8], arguments: &[Type]) -> Option<Declared> {
    // `@aware` の値は、外側のどのコンポーネントから来るか分からない。
    let is_aware = name == b"@aware";
    if !is_aware && name != b"@props" {
        return None;
    }
    let [Type::ArrayLiteral(entries), ..] = arguments else {
        return None;
    };
    let mut declared = Declared {
        variables: Vec::new(),
        is_complete: !is_aware,
    };
    for entry in entries.iter() {
        let (name, default) = match entry {
            (ArrayKey::String(name), default) => (name, Some(default.generalize())),
            (ArrayKey::Int(_), Type::StringLiteral(name)) => (name, None),
            _ => {
                declared.is_complete = false;
                continue;
            }
        };
        let default = if is_aware {
            Some(Type::Missing)
        } else {
            default
        };
        declared.variables.push((name.clone(), default));
    }
    Some(declared)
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
