// Ported from Laravel LSP (MIT, Laravel): app/Lsp/Features/{Views,Configs,Routes,Translations,Env}/*DocumentMapper.php @ 1bca8dd8

//! 文字列に書かれた、ビュー・設定・ルート・翻訳・環境変数の名前。

use super::Laravel;
use crate::infer::{KeyKind, Symbol};

/// 名前を受け取る引数。
#[derive(Clone, Copy)]
pub(crate) struct Keys {
    pub kind: KeyKind,
    /// 最初の引数の位置。
    pub from: usize,
    pub count: usize,
    /// 名前がなければ、必ず例外になる。
    pub is_required: bool,
}

const fn keys(kind: KeyKind, from: usize) -> Keys {
    Keys {
        kind,
        from,
        count: 1,
        is_required: false,
    }
}

const fn required(kind: KeyKind, from: usize) -> Keys {
    Keys {
        is_required: true,
        ..keys(kind, from)
    }
}

const fn all(kind: KeyKind) -> Keys {
    Keys {
        count: usize::MAX,
        ..keys(kind, 0)
    }
}

const FUNCTIONS: [(&str, Keys); 8] = [
    ("__", keys(KeyKind::Translation, 0)),
    ("config", keys(KeyKind::Config, 0)),
    ("env", keys(KeyKind::Env, 0)),
    ("route", keys(KeyKind::Route, 0)),
    ("to_route", keys(KeyKind::Route, 0)),
    ("trans", keys(KeyKind::Translation, 0)),
    ("trans_choice", keys(KeyKind::Translation, 0)),
    ("view", required(KeyKind::View, 0)),
];

/// クラスと、そのメソッドと、名前を受け取る引数。
const METHODS: [(&[&str], &[&str], Keys); 16] = [
    (
        &["Illuminate\\Container\\Attributes\\Config"],
        &["__construct"],
        keys(KeyKind::Config, 0),
    ),
    (
        &[
            "Illuminate\\Config\\Repository",
            "Illuminate\\Contracts\\Config\\Repository",
        ],
        &[
            "array", "boolean", "float", "get", "getMany", "has", "integer", "prepend", "push",
            "set", "string",
        ],
        keys(KeyKind::Config, 0),
    ),
    (
        &["Illuminate\\Support\\Env"],
        &["get"],
        keys(KeyKind::Env, 0),
    ),
    (
        &[
            "Illuminate\\Contracts\\Routing\\UrlGenerator",
            "Illuminate\\Routing\\Redirector",
            "Illuminate\\Routing\\UrlGenerator",
        ],
        &["route", "signedRoute", "temporarySignedRoute"],
        keys(KeyKind::Route, 0),
    ),
    (
        &[
            "Illuminate\\Contracts\\Routing\\ResponseFactory",
            "Illuminate\\Routing\\ResponseFactory",
        ],
        &["redirectToRoute"],
        keys(KeyKind::Route, 0),
    ),
    (
        &["Illuminate\\Routing\\Router"],
        &["currentRouteNamed", "has", "is"],
        all(KeyKind::Route),
    ),
    (
        &["Illuminate\\Http\\Request"],
        &["routeIs"],
        all(KeyKind::Route),
    ),
    (
        &[
            "Illuminate\\Contracts\\Translation\\Translator",
            "Illuminate\\Translation\\Translator",
        ],
        &["choice", "get", "has", "hasForLocale", "string"],
        keys(KeyKind::Translation, 0),
    ),
    (
        &[
            "Illuminate\\Contracts\\View\\Factory",
            "Illuminate\\View\\Factory",
        ],
        &["exists", "first", "renderEach"],
        keys(KeyKind::View, 0),
    ),
    (
        &[
            "Illuminate\\Contracts\\View\\Factory",
            "Illuminate\\View\\Factory",
        ],
        &["renderUnless", "renderWhen"],
        keys(KeyKind::View, 1),
    ),
    (
        &[
            "Illuminate\\Contracts\\View\\Factory",
            "Illuminate\\View\\Factory",
        ],
        &["make"],
        required(KeyKind::View, 0),
    ),
    (
        &[
            "Illuminate\\Contracts\\Routing\\ResponseFactory",
            "Illuminate\\Routing\\ResponseFactory",
        ],
        &["view"],
        required(KeyKind::View, 0),
    ),
    (
        &["Illuminate\\Routing\\Router"],
        &["view"],
        required(KeyKind::View, 1),
    ),
    (
        &[
            "Illuminate\\Mail\\Mailable",
            "Illuminate\\Notifications\\Messages\\MailMessage",
        ],
        &["markdown", "text", "view"],
        keys(KeyKind::View, 0),
    ),
    (
        &["Illuminate\\Mail\\Mailables\\Content"],
        &["__construct"],
        Keys {
            count: 4,
            ..keys(KeyKind::View, 0)
        },
    ),
    (
        &["Barryvdh\\DomPDF\\PDF"],
        &["loadView"],
        keys(KeyKind::View, 0),
    ),
];

const DIRECTIVES: [(&[u8], Keys); 13] = [
    (b"@choice", keys(KeyKind::Translation, 0)),
    (b"@component", keys(KeyKind::View, 0)),
    (b"@componentfirst", keys(KeyKind::View, 0)),
    (b"@each", keys(KeyKind::View, 0)),
    (b"@extends", keys(KeyKind::View, 0)),
    (b"@extendsfirst", keys(KeyKind::View, 0)),
    (b"@include", keys(KeyKind::View, 0)),
    (b"@includefirst", keys(KeyKind::View, 0)),
    (b"@includeif", keys(KeyKind::View, 0)),
    (b"@includeisolated", keys(KeyKind::View, 0)),
    (b"@includeunless", keys(KeyKind::View, 1)),
    (b"@includewhen", keys(KeyKind::View, 1)),
    (b"@lang", keys(KeyKind::Translation, 0)),
];

impl Laravel<'_> {
    pub(in crate::framework) fn keys(&self, called: &Symbol) -> Option<Keys> {
        match called {
            Symbol::Function(name) => {
                let found = FUNCTIONS.iter().find(|(function, _)| **name == **function);
                found.map(|(_, keys)| *keys)
            }
            Symbol::Method { class, name } => {
                let mut methods = METHODS.iter();
                let found = methods.find(|(classes, methods, _)| {
                    methods.contains(&&**name) && classes.contains(&&**class)
                });
                found.map(|(_, _, keys)| *keys)
            }
            _ => None,
        }
    }
}

/// Blade のディレクティブ `name`（`@` を含む）が受け取る名前。
pub(in crate::framework) fn directive_keys(name: &[u8]) -> Option<Keys> {
    let name = name.to_ascii_lowercase();
    let found = DIRECTIVES
        .iter()
        .find(|(directive, _)| *name == **directive);
    found.map(|(_, keys)| *keys)
}
