//! 文字列に書かれた、ビュー・設定・ルート・翻訳・環境変数の名前。
//!
//! 索引はサンプルのアプリ（`fixtures/laravel`）のもので、Laravel のソースは本物。そこに、試すファイルを足す。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use mago_allocator::LocalArena;
use php_taso_lsp::completion::complete;
use php_taso_lsp::diagnostics::{Kind, diagnose};
use php_taso_lsp::index::Index;
use php_taso_lsp::infer::{KeyKind, analyze};
use php_taso_lsp::keys::{App, Sought};
use php_taso_lsp::parse::Syntax;
use php_taso_lsp::project::{index_directory, summarize_source};

static SAMPLE: LazyLock<Index> = LazyLock::new(|| {
    assert!(
        root().join("vendor/autoload.php").exists(),
        "先に composer install --working-dir=tests/fixtures/laravel を実行する"
    );
    index_directory(&root()).unwrap()
});

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel")
}

const FILES: [(&str, &str); 13] = [
    (
        "config/shop.php",
        "<?php return ['name' => env('SHOP_NAME'), 'tax' => ['rate' => 10]];",
    ),
    ("resources/views/home.blade.php", ""),
    ("resources/views/posts/show.blade.php", ""),
    ("resources/views/old.php", ""),
    ("resources/views/vendor/mail/html/button.blade.php", ""),
    ("resources/views/components/card/index.blade.php", ""),
    ("resources/views/components/forms/input.blade.php", ""),
    (
        "app/View/Components/Forms/TextArea.php",
        "<?php namespace App\\View\\Components\\Forms; class TextArea {}",
    ),
    (
        "routes/web.php",
        "<?php use Illuminate\\Support\\Facades\\Route;\n\
         Route::get('/', fn () => 1)->name('home');\n\
         Route::name('admin.')->group(fn () => Route::resource('posts', 'A')->only(['index']));",
    ),
    (
        "lang/ja/shop.php",
        "<?php return ['cart' => ['empty' => '空']];",
    ),
    (
        "lang/en/shop.php",
        "<?php return ['cart' => ['empty' => 'Empty']];",
    ),
    (".env", "SHOP_NAME=secret\n"),
    (".env.example", "SHOP_NAME=\nSHOP_KEY=\n"),
];

struct Tried {
    index: Index,
    files: HashMap<PathBuf, String>,
    path: PathBuf,
}

impl Tried {
    fn new(path: &str, source: &str, others: &[(&str, &str)]) -> Self {
        let mut index = SAMPLE.clone();
        let mut files = HashMap::new();
        for (path, source) in FILES.iter().chain(others).chain([&(path, source)]) {
            let path = root().join(path);
            if path.extension().is_some_and(|kind| kind == "php") {
                let arena = LocalArena::new();
                let summary = summarize_source(&arena, source.as_bytes(), Syntax::of(&path));
                index.set(path.clone(), summary.unwrap());
            }
            files.insert(path, (*source).to_owned());
        }
        Self {
            index,
            files,
            path: root().join(path),
        }
    }

    fn read(&self, path: &Path) -> Option<Vec<u8>> {
        let source = self
            .files
            .get(path)
            .map(|source| source.clone().into_bytes());
        source.or_else(|| fs::read(path).ok())
    }
}

/// `source` の `‹名前›` の行き先。ファイルと、そこに書かれたもの。
fn targets(path: &str, marked: &str) -> Vec<(String, String)> {
    let offset = marked.find('‹').unwrap();
    let source = marked.replace(['‹', '›'], "");
    let tried = Tried::new(path, &source, &[]);
    let arena = LocalArena::new();
    let program = Syntax::of(&tried.path).parse(&arena, source.as_bytes());
    let offset = u32::try_from(offset + 1).unwrap();
    let mut sought = Sought {
        offset,
        found: None,
    };
    analyze(program, &tried.index, &mut sought);
    let Some(written) = sought.found else {
        return Vec::new();
    };
    let read = |path: &Path| tried.read(path);
    let app = App::of(&tried.path, &tried.index, &read).unwrap();
    let found = app.find(written.kind, &written.name).into_iter();
    let found = found.map(|key| {
        let source = String::from_utf8(tried.read(&key.path).unwrap()).unwrap();
        let text = &source[key.range.start as usize..key.range.end as usize];
        let path = key.path.strip_prefix(root()).unwrap();
        (path.to_str().unwrap().to_owned(), text.to_owned())
    });
    found.collect()
}

#[track_caller]
fn leads(path: &str, marked: &str, expected: &[(&str, &str)]) {
    let found = targets(path, marked);
    let found: Vec<_> = found
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    assert_eq!(found, expected, "{marked}");
}

/// PHP のファイルに書いた式 `marked` の名前の行き先。
#[track_caller]
fn php(marked: &str, expected: &[(&str, &str)]) {
    let source = format!(
        "<?php namespace App; use Illuminate\\Support\\Facades\\{{Config, Lang, Redirect, Request, Route, URL, View}};\n\
         {marked};"
    );
    leads("app/tried.php", &source, expected);
}

#[test]
fn views_lead_to_their_templates() {
    let show = [("resources/views/posts/show.blade.php", "")];
    for marked in [
        "view('‹posts.show›')",
        "view('‹posts/show›', ['a' => 1])",
        "View::make('‹posts.show›')",
        "View::first(['a', '‹posts.show›'])",
        "view()->exists('‹posts.show›')",
        "response()->view('‹posts.show›')",
        "Route::view('/a', '‹posts.show›')",
        "new \\Illuminate\\Mail\\Mailables\\Content(markdown: '‹posts.show›')",
    ] {
        php(marked, &show);
    }
    php("view('‹old›')", &[("resources/views/old.php", "")]);
    php(
        "view('‹mail::html.button›')",
        &[("resources/views/vendor/mail/html/button.blade.php", "")],
    );
    php(
        "view('‹vendor.mail.html.button›')",
        &[("resources/views/vendor/mail/html/button.blade.php", "")],
    );
    php("view('‹gone›')", &[]);
    php("Route::view('‹posts.show›', 'home')", &[]);
    php("$a->view('‹posts.show›')", &[]);
    for marked in [
        "@include('‹posts.show›')",
        "@extends('‹posts.show›', ['a' => 1])",
        "@includeWhen($a, '‹posts.show›')",
        "@includeFirst(['a', '‹posts.show›'])",
        "{{ view('‹posts.show›') }}",
    ] {
        leads("resources/views/tried.blade.php", marked, &show);
    }
}

#[test]
fn components_lead_to_their_class_or_template() {
    let template = "resources/views/tried.blade.php";
    leads(
        template,
        "<x-‹forms.text-area› name=\"a\" />",
        &[("app/View/Components/Forms/TextArea.php", "TextArea")],
    );
    leads(
        template,
        "<div><x-‹forms.input› :value=\"$a\"></x-forms.input></div>",
        &[("resources/views/components/forms/input.blade.php", "")],
    );
    leads(
        template,
        "<x-‹card›>a</x-card>",
        &[("resources/views/components/card/index.blade.php", "")],
    );
    leads(template, "<x-‹gone› />", &[]);
}

#[test]
fn settings_lead_to_their_keys() {
    let rate = [("config/shop.php", "rate")];
    for marked in [
        "config('‹shop.tax.rate›')",
        "config('‹shop.tax.rate›', 1)",
        "Config::get('‹shop.tax.rate›')",
        "Config::integer('‹shop.tax.rate›')",
        "config()->get('‹shop.tax.rate›')",
        "Config::getMany(['a', '‹shop.tax.rate›'])",
    ] {
        php(marked, &rate);
    }
    php("config('‹shop›')", &[("config/shop.php", "")]);
    php("config('‹shop.gone›')", &[]);
    // アプリで書いていなければ、フレームワークの既定のもの。
    php(
        "config('‹app.timezone›')",
        &[("vendor/laravel/framework/config/app.php", "timezone")],
    );
    leads(
        "app/tried.php",
        "<?php class A { function __construct(\
         #[\\Illuminate\\Container\\Attributes\\Config('‹shop.name›')] string $a) {} }",
        &[("config/shop.php", "name")],
    );
}

#[test]
fn routes_lead_to_where_they_are_named() {
    for marked in [
        "route('‹home›')",
        "to_route('‹home›')",
        "redirect()->route('‹home›')",
        "Redirect::route('‹home›')",
        "URL::signedRoute('‹home›')",
        "Route::is('a', '‹home›')",
        "Request::routeIs('‹home›')",
        "request()->routeIs('‹home›')",
    ] {
        php(marked, &[("routes/web.php", "home")]);
    }
    php(
        "route('‹admin.posts.index›')",
        &[("routes/web.php", "posts")],
    );
    php("route('‹admin.posts.show›')", &[]);
}

#[test]
fn routes_in_other_files_have_the_prefix_of_their_group() {
    let use_route = "use Illuminate\\Support\\Facades\\Route;";
    let back = format!("<?php {use_route} Route::get('/', 'a')->name('dashboard');");
    let names = |loader: &str| {
        let loader = format!("<?php {use_route} {loader}");
        let others = [("routes/back.php", &*back), ("routes/more.php", &*loader)];
        let tried = Tried::new("app/tried.php", "<?php", &others);
        let read = |path: &Path| tried.read(path);
        let app = App::of(&tried.path, &tried.index, &read).unwrap();
        let found = app.starting_with(KeyKind::Route, "").into_iter();
        let found = found.filter(|key| key.name.ends_with("dashboard"));
        found.map(|key| key.name).collect::<Vec<_>>()
    };
    let load = "Route::name('back.')->group(base_path('routes/back.php'));";
    assert_eq!(names(load), ["back.dashboard"]);
    let twice = "Route::name('a.')->group(base_path('routes/back.php'));
        Route::name('b.')->group(fn () => require __DIR__.'/back.php');";
    assert_eq!(names(twice), ["a.dashboard", "b.dashboard"]);
    // 前置きが分からない。
    let unknown = "Route::name($a)->group(base_path('routes/back.php'));";
    assert_eq!(names(unknown), [""; 0]);
    assert_eq!(names("Route::name('a.')->group($file);"), [""; 0]);
    assert_eq!(names(""), ["dashboard"]);
}

#[test]
fn translations_lead_to_every_language() {
    let empty = [("lang/en/shop.php", "empty"), ("lang/ja/shop.php", "empty")];
    for marked in [
        "__('‹shop.cart.empty›')",
        "trans('‹shop.cart.empty›')",
        "trans_choice('‹shop.cart.empty›', 1)",
        "Lang::get('‹shop.cart.empty›')",
    ] {
        php(marked, &empty);
    }
    leads(
        "resources/views/tried.blade.php",
        "@lang('‹shop.cart.empty›')",
        &empty,
    );
    php(
        "__('‹auth.failed›')",
        &[(
            "vendor/laravel/framework/src/Illuminate/Translation/lang/en/auth.php",
            "failed",
        )],
    );
}

#[test]
fn environment_variables_lead_to_their_lines() {
    php("env('‹SHOP_NAME›')", &[(".env", "SHOP_NAME")]);
    php("env('‹SHOP_KEY›', 1)", &[(".env.example", "SHOP_KEY")]);
}

/// `<>` の位置に書く名前の種類と、打ちかけの文字と、候補。
fn offered(path: &str, marked: &str) -> Option<(KeyKind, String, Vec<String>)> {
    let offset = marked.find("<>").unwrap();
    let source = marked.replacen("<>", "", 1);
    let tried = Tried::new(path, &source, &[]);
    let found = complete(&tried.index, Syntax::of(&tried.path), &source, offset);
    assert_eq!(found.items, [], "{marked}");
    let kind = found.key?;
    let prefix = &source[found.range.start as usize..found.range.end as usize];
    let read = |path: &Path| tried.read(path);
    let app = App::of(&tried.path, &tried.index, &read).unwrap();
    let names = app.starting_with(kind, prefix.trim_start_matches("x-"));
    let names = names.into_iter().map(|key| key.name).collect();
    Some((kind, prefix.to_owned(), names))
}

#[track_caller]
fn offers(path: &str, marked: &str, prefix: &str, wanted: &[&str], unwanted: &[&str]) {
    let (_, written, names) = offered(path, marked).expect(marked);
    assert_eq!(written, prefix, "{marked}");
    for name in wanted {
        assert!(
            names.iter().any(|n| n == name),
            "{marked}: {name} {names:?}"
        );
    }
    for name in unwanted {
        assert!(names.iter().all(|n| n != name), "{marked}: {name}");
    }
}

#[test]
fn names_are_offered_inside_of_strings() {
    let php = "app/tried.php";
    let template = "resources/views/tried.blade.php";
    offers(php, "<?php view('<>');", "", &["home", "posts.show"], &[]);
    offers(php, "<?php view('po<>');", "po", &["posts.show"], &["home"]);
    offers(php, "<?php view('<>", "", &["home"], &[]);
    offers(
        php,
        "<?php view(\"ho<>\", ['a' => 1]);",
        "ho",
        &["home"],
        &[],
    );
    offers(
        php,
        "<?php $a = config('shop.t<>');\n$b = 'c';",
        "shop.t",
        &["shop.tax", "shop.tax.rate"],
        &["shop.name"],
    );
    offers(
        php,
        "<?php config('sh<>');",
        "sh",
        &["shop", "shop.name"],
        &["app"],
    );
    offers(
        php,
        "<?php route('<>');",
        "",
        &["home", "admin.posts.index"],
        &[],
    );
    offers(
        php,
        "<?php env('SHOP<>');",
        "SHOP",
        &["SHOP_NAME", "SHOP_KEY"],
        &[],
    );
    offers(
        php,
        "<?php __('shop.<>');",
        "shop.",
        &["shop.cart.empty"],
        &[],
    );
    offers(template, "@include('po<>')", "po", &["posts.show"], &[]);
    offers(
        template,
        "<a href=\"{{ route('h<>') }}\">",
        "h",
        &["home"],
        &[],
    );
    offers(
        template,
        "<x-<> />",
        "x-",
        &["card", "forms.input", "forms.text-area"],
        &[],
    );
    offers(
        template,
        "<div><x-fo<>\n</div>",
        "x-fo",
        &["forms.input"],
        &["card"],
    );
}

#[test]
fn nothing_is_offered_in_other_strings() {
    for source in [
        "<?php $a = '<>';",
        "<?php strlen('a<>');",
        "<?php view('home', ['<>' => 1]);",
        "<?php $a = \"a $b <>\";",
    ] {
        assert_eq!(offered("app/tried.php", source), None, "{source}");
    }
}

#[track_caller]
fn missing(others: &[(&str, &str)], source: &str, expected: &[&str]) {
    let source = format!("<?php\nuse Illuminate\\Support\\Facades\\View;\n{source} View::class;");
    let tried = Tried::new("app/tried.php", &source, others);
    let arena = LocalArena::new();
    let program = Syntax::Php.parse(&arena, source.as_bytes());
    let read = |path: &Path| tried.read(path);
    let found = diagnose(program, &tried.path, &tried.index, &read, &|| true);
    let found: Vec<_> = found
        .iter()
        .map(|found| {
            assert_eq!(
                found.message.kind(),
                Kind::UndefinedView,
                "{source}: {found:?}"
            );
            &source[found.range.start as usize..found.range.end as usize]
        })
        .collect();
    assert_eq!(found, expected, "{source}");
}

#[test]
fn views_that_do_not_exist_are_reported() {
    missing(
        &[],
        "view('gone'); view('home'); View::make('posts.gone');",
        &["gone", "posts.gone"],
    );
    // 別の書き方のもの、なくてもよいもの、パッケージのもの。
    missing(
        &[],
        "view('posts/show'); view('old'); view('mail::gone'); view('');",
        &[],
    );
    missing(
        &[],
        "View::exists('gone'); View::first(['gone', 'home']);",
        &[],
    );
    missing(&[], "if (View::exists('gone')) { view('gone'); }", &[]);
    // 設定やコードで、ほかの場所からも探す。
    for other in [
        ("app/Themes.php", "<?php View::addLocation('themes');"),
        (
            "app/Themes.php",
            "<?php View::addExtension('twig', 'twig');",
        ),
        (
            "app/Themes.php",
            "<?php config(['view.paths' => ['themes']]);",
        ),
        (
            "config/view.php",
            "<?php return ['paths' => [base_path('themes')]];",
        ),
    ] {
        missing(&[other], "view('gone');", &[]);
    }
    // 読むだけ。
    let reads = ("app/Themes.php", "<?php $paths = config('view.paths')[0];");
    missing(&[reads], "view('gone');", &["gone"]);
    let default = "<?php return ['paths' => [\n    resource_path('views'),\n], 'compiled' => 'a'];";
    missing(&[("config/view.php", default)], "view('gone');", &["gone"]);
}
