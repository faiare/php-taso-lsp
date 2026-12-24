//! Blade のテンプレート。
//!
//! 索引はサンプルのアプリ（`fixtures/laravel`）のもので、Laravel のソースは本物。そこに、試すテンプレートを
//! 1 つずつ足す。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use mago_allocator::LocalArena;
use php_taso_lsp::completion::{Completion, complete, signature};
use php_taso_lsp::folders::Folders;
use php_taso_lsp::index::Index;
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{Syntax, TextRange};
use php_taso_lsp::project::{index_directory, summarize_source};
use php_taso_lsp::references::{Location, Project, find};
use php_taso_lsp::rename::moved;
use php_taso_lsp::rename::rename;
use php_taso_lsp::types::Type;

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

fn template() -> PathBuf {
    root().join("resources/views/tried.blade.php")
}

/// サンプルのアプリに、テンプレートを足した索引。
fn index(source: &str) -> Index {
    let mut index = SAMPLE.clone();
    let summary = summarize_source(
        &LocalArena::new(),
        source.as_bytes(),
        Syntax::of(&template()),
    );
    index.set(template(), summary.unwrap());
    index
}

#[derive(Default)]
struct Shown {
    types: Vec<String>,
    symbols: Vec<(TextRange, String)>,
}

impl Observer for Shown {
    fn call(&mut self, _: TextRange, name: &str, arguments: &[Type]) {
        if name == "show" {
            self.types.extend(arguments.iter().map(ToString::to_string));
        }
    }

    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        let shown = symbol.map_or_else(|| "?".to_owned(), ToString::to_string);
        self.symbols.push((range, shown));
    }
}

fn tried(source: &str) -> Shown {
    let arena = LocalArena::new();
    let program = Syntax::of(&template()).parse(&arena, source.as_bytes());
    let mut shown = Shown::default();
    analyze(program, &index(source), &mut shown);
    shown
}

/// `show(...)` に渡した値の型。
#[track_caller]
fn types(source: &str, expected: &[&str]) {
    assert_eq!(tried(source).types, expected, "{source}");
}

/// ほかのファイル `others` があるとき、テンプレート `source` の `show(...)` に渡した値の型。
#[track_caller]
fn given(others: &[(&str, &str)], source: &str, expected: &[&str]) {
    let mut index = index(source);
    for (path, other) in others {
        let path = root().join(path);
        let arena = LocalArena::new();
        let summary = summarize_source(&arena, other.as_bytes(), Syntax::of(&path));
        index.set(path, summary.unwrap());
    }
    let arena = LocalArena::new();
    let program = Syntax::of(&template()).parse(&arena, source.as_bytes());
    let mut shown = Shown::default();
    analyze(program, &index, &mut shown);
    assert_eq!(shown.types, expected, "{others:?}");
}

/// テンプレートに値を渡す、コントローラーのメソッドの中身。
fn controller(body: &str) -> String {
    format!(
        "<?php\nnamespace App\\Http\\Controllers;\nuse App\\Models\\{{Post, User}};\n\
         use Illuminate\\Support\\Facades\\{{Route, View}};\n\
         class Tried {{ function show(Post $post, User $user, array $data, string $name) {{ {body} }} }}"
    )
}

/// 印 `‹名前›` を除いたソースと、名前の範囲。
fn unmarked(marked: &str) -> (String, Vec<TextRange>) {
    let names = marked.match_indices('‹').map(|(at, _)| {
        let length = marked[at..].find('›').unwrap() - '‹'.len_utf8();
        TextRange::at(marked[..at].replace(['‹', '›'], "").len(), length)
    });
    (marked.replace(['‹', '›'], ""), names.collect())
}

/// 印の指すもの。
#[track_caller]
fn points(marked: &str, expected: &[&str]) {
    let (source, names) = unmarked(marked);
    let shown = tried(&source);
    let found: Vec<_> = names
        .iter()
        .map(|name| {
            let mut symbols = shown.symbols.iter().filter(|(range, _)| range == name);
            symbols.next_back().map_or("-", |(_, symbol)| symbol)
        })
        .collect();
    assert_eq!(found, expected, "{marked}");
}

fn read(source: &str) -> impl Fn(&Path) -> Option<Vec<u8>> + Sync {
    let source = source.as_bytes().to_vec();
    move |path| {
        if path == template() {
            Some(source.clone())
        } else {
            std::fs::read(path).ok()
        }
    }
}

/// `edits` を当てたテンプレート。
fn apply(source: &str, mut edits: Vec<(Location, String)>) -> String {
    edits.retain(|(place, _)| place.path == template());
    edits.sort();
    let mut source = source.to_owned();
    for (place, text) in edits.iter().rev() {
        source.replace_range(place.range.start as usize..place.range.end as usize, text);
    }
    source
}

/// `<>` の位置の候補と、`<>` を除いたソース。
fn completed(marked: &str) -> (String, Completion) {
    let at = marked.find("<>").unwrap();
    let source = marked.replacen("<>", "", 1);
    let found = complete(&index(&source), Syntax::of(&template()), &source, at);
    (source, found)
}

#[track_caller]
fn offers(marked: &str, wanted: &[&str]) {
    let (_, found) = completed(marked);
    for label in wanted {
        let is_offered = found.items.iter().any(|item| item.label == *label);
        assert!(is_offered, "{label} がない: {marked}");
    }
}

#[test]
fn variables_have_types_in_every_block() {
    types(
        r"@php $post = App\Models\Post::first(); @endphp
        <p>{{ show($post) }}</p>
        @if($post) {{ show($post) }} @else {{ show($post) }} @endif
        @foreach($post->comments as $number => $comment)
            <li>{!! show($number, $comment) !!}</li>
        @endforeach
        @unless($post) {{ show($post) }} @endunless",
        &[
            r"?App\Models\Post",
            r"App\Models\Post",
            "null",
            "int",
            r"App\Models\Comment",
            "null",
        ],
    );
    types(
        r"<?php /** @var \App\Models\Post $post */ ?> {{ show($post) }}
        @php /** @var array<string, App\Models\User> $users */ @endphp
        <x-list :users='show($users)' :a='$post' />
        @forelse($users as $user) {{ show($user) }} @empty {{ show($users) }} @endforelse",
        &[
            r"App\Models\Post",
            r"array<string,App\Models\User>",
            r"App\Models\User",
            r"array<string,App\Models\User>",
        ],
    );
}

#[test]
fn directives_set_variables_only_inside() {
    types(
        r"@php $message = 1; $loop = 2; $value = 3 @endphp
        @error('a') {{ show($message) }} @else {{ show($message) }} @enderror {{ show($message) }}
        @foreach([1] as $a) {{ show($loop) }} @endforeach {{ show($loop) }}
        @session('a') {{ show($value) }} @endsession {{ show($value) }}",
        &["string", "1", "1", "stdClass", "2", "mixed", "3"],
    );
    types(
        r"@inject('report', 'App\Services\PostReport') {{ show($report) }}
        @inject('desk', App\Services\DraftDesk::class) {{ show($desk) }}
        @inject('nothing', 'none') {{ show($nothing) }}",
        &[
            r"App\Services\PostReport",
            r"App\Services\DraftDesk",
            "<missing>",
        ],
    );
}

#[test]
fn names_point_to_their_declarations() {
    points(
        r"@use('App\Models\‹Post›') @use('App\Models\User', 'Author')
        {{ ‹Post›::first()->‹author› }} @if(‹Author›::first()?->‹posts›()) @endif
        <x-a :b='Post::first()->‹comments›' ::c='Post::first()->‹comments›' />
        <p :d='Post::first()->‹comments›'>‹Post›</p>
        @can('view', ‹Post›::class) @endcan @include('a', ['b' => ‹Post›::class])",
        &[
            r"App\Models\Post",
            r"App\Models\Post",
            r"App\Models\Post::author",
            r"App\Models\User",
            r"App\Models\User::posts",
            r"App\Models\Post::comments",
            "-",
            "-",
            "-",
            r"App\Models\Post",
            r"App\Models\Post",
        ],
    );
}

/// `@auth` と `@env(…)` は、同じ名前の関数の呼び出しではない。
#[test]
fn directives_are_not_functions() {
    points(
        "@‹auth› @endauth @‹env›('local') @endenv @‹class›(['a']) {{ ‹auth›() }}",
        &["-", "-", "-", "auth"],
    );
}

#[test]
fn references_and_renames_include_templates() {
    let (source, names) = unmarked(
        r"@use('App\Models\‹Post›')
        {{ \App\Models\‹Post›::first()->author }} <p>Post</p>
        @foreach(‹Post›::all() as $post) {{ $post->author }} {{ $post->title }} @endforeach",
    );
    let index = index(&source);
    let read = read(&source);
    let root = root();
    let project = Project {
        index: &index,
        folders: &Folders::new([&root]),
        read: &read,
        cancelled: &AtomicBool::new(false),
    };
    let here = |places: &[Location]| -> Vec<TextRange> {
        let places = places.iter().filter(|place| place.path == template());
        places.map(|place| place.range).collect()
    };
    let class = Symbol::Class(r"App\Models\Post".into());
    let declared = root.join("app/Models/Post.php");
    let found = find(&project, &declared, &class).unwrap();
    assert_eq!(here(&found.references), names);

    let renamed = rename(&project, &declared, &class, "Entry").unwrap();
    assert_eq!(here(&renamed.edits), names);

    let author = Symbol::Method {
        class: r"App\Models\Post".into(),
        name: "author".into(),
    };
    let renamed = rename(&project, &declared, &author, "writer").unwrap();
    let edits = renamed.edits.into_iter();
    let written = apply(
        &source,
        edits.map(|place| (place, "writer".into())).collect(),
    );
    assert_eq!(written, source.replace("->author", "->writer"));

    let moves = [(declared, root.join("app/Models/Blog/Post.php"))];
    let result = moved(&project, &moves).unwrap();
    let edits = result.edits.into_iter().collect();
    assert_eq!(
        apply(&source, edits),
        source
            .replace(r"use('App\Models\Post", r"use('App\Models\Blog\Post")
            .replace(r"\App\Models\Post::", r"\App\Models\Blog\Post::"),
    );
}

#[test]
fn members_and_variables_are_offered() {
    let post = r"@php $post = App\Models\Post::findOrFail(1); @endphp";
    for marked in [
        "{{ $post-><> }}",
        "{{ $post-><>",
        "{{ $post-><>\n<p>{{ $post }}</p>",
        "{!! $post-><> !!}",
        "@if($post-><>) @endif",
        "@if($post-><>\n<p></p>",
        "@if(true) <x-a :b=\"$post-><>\" /> @endif",
        "@foreach($post-><> as $a) @endforeach",
        "@can('view', $post-><>",
        "@php $post-><> @endphp",
        "@php\n $post-><>",
        "<?= $post-><> ?>",
        "@include('a', ['b' => $post-><>])",
    ] {
        offers(&format!("{post} {marked}"), &["comments", "publish"]);
    }
    let list = r"@foreach(App\Models\Post::all() as $post)";
    offers(
        &format!("{list} {{{{ $post-><> }}}} @endforeach"),
        &["comments"],
    );
    offers(
        &format!("{list} {{{{ $<> }}}} @endforeach"),
        &["$post", "$loop"],
    );
    offers("{{ PostRep<> }}", &["PostReport"]);
    offers("{{ App\\Models\\Post::fir<> }}", &["first"]);
}

#[test]
fn nothing_is_offered_outside_of_php() {
    for marked in [
        "<p>str<></p>",
        "@{{ str<> }}",
        "{{-- str<> --}}",
        "<div :a=\"str<>\">",
        "@verbatim {{ str<> }} @endverbatim",
        "{{ 'str<>' }}",
    ] {
        assert!(completed(marked).1.items.is_empty(), "{marked}");
    }
}

/// `use` 文を足す場所がなければ、完全な名前を書く。
#[test]
fn classes_are_written_without_adding_uses() {
    for (marked, expected) in [
        ("{{ PostRep<> }}", r"\App\Services\PostReport"),
        (
            r"@use('App\Models\User') {{ PostRep<> }}",
            r"\App\Services\PostReport",
        ),
        (
            r"<?php $a = 1; ?> {{ PostRep<> }}",
            r"\App\Services\PostReport",
        ),
        (
            r"@use('App\Services\PostReport') {{ PostRep<> }}",
            "PostReport",
        ),
    ] {
        let (_, found) = completed(marked);
        let mut items = found.items.iter();
        let item = items.find(|item| item.label == "PostReport").unwrap();
        assert_eq!(item.text, expected, "{marked}");
        assert_eq!(item.import, None, "{marked}");
    }
}

#[test]
fn calls_have_signatures() {
    for source in [
        r"{{ App\Models\Post::query()->where(",
        r"@if(App\Models\Post::query()->where('a', ",
        r"@if(App\Models\Post::query()->where()) @endif",
    ] {
        let at = source.find("where(").unwrap() + "where(".len();
        let found = signature(&index(source), Syntax::of(&template()), source, at).expect(source);
        assert_eq!(
            found.symbol.to_string(),
            r"Illuminate\Database\Eloquent\Builder::where"
        );
    }
}

#[test]
fn templates_know_the_variables_given_to_them() {
    let post = "App\\Models\\Post";
    for body in [
        "return view('tried', ['post' => $post]);",
        "return view('tried', compact('post'));",
        "return view('tried', data: ['post' => $post]);",
        "return view(data: compact('post'), view: 'tried');",
        "return view('tried')->with('post', $post);",
        "return view('tried', ['a' => 1])->with('b', 2)->with(['post' => $post]);",
        "return view('tried')->withPost($post);",
        "return view('tried')->withTitle('a')->with('b', 1)->withPost($post);",
        "return view()->make('tried', ['post' => $post]);",
        "return View::make('tried', ['post' => $post]);",
        "return app(\\Illuminate\\Contracts\\View\\Factory::class)->make('tried', ['post' => $post]);",
        "return response()->view('tried', ['post' => $post]);",
        "Route::view('/tried', 'tried', ['post' => $post]);",
        "$data = ['post' => $post]; return view('tried', $data);",
        "$data = []; $data['post'] = $post; return view('tried', $data);",
    ] {
        let other = controller(body);
        given(
            &[("app/Http/Controllers/Tried.php", &other)],
            "{{ show($post) }}",
            &[post],
        );
    }
    let route = "<?php use App\\Models\\Post; use Illuminate\\Support\\Facades\\Route;\n\
                 Route::get('/', fn () => view('tried', ['post' => Post::first(), 'title' => 'a']));";
    given(
        &[("routes/tried.php", route)],
        "{{ show($post, $title) }}",
        &["?App\\Models\\Post", "string"],
    );
}

#[test]
fn variables_have_no_type_unless_every_place_is_known() {
    let path = "app/Http/Controllers/Tried.php";
    for (body, expected) in [
        // 何か所かで違うものを渡す。
        (
            "view('tried', ['post' => $post]); view('tried', ['post' => $user]);",
            "App\\Models\\Post|App\\Models\\User",
        ),
        (
            "view('tried', ['post' => $post]); view('tried', ['post' => $unknown]);",
            "<missing>",
        ),
        // 何を渡すか分からない所がある。
        (
            "view('tried', ['post' => $post]); view('tried', $data);",
            "<missing>",
        ),
        (
            "view('tried', ['post' => $post]); view('tried')->with($name, $user);",
            "<missing>",
        ),
        // 別のビュー。
        ("view('tried2', ['post' => $post]);", "<missing>"),
        ("view($name, ['post' => $post]);", "<missing>"),
        // ビューを使わない、同じ名前のメソッド。
        ("$post->view('tried', ['post' => $post]);", "<missing>"),
    ] {
        given(
            &[(path, &controller(body))],
            "{{ show($post) }}",
            &[expected],
        );
    }
    // テンプレートで入れ直せば、その型になる。
    let other = controller("view('tried', ['post' => $post]);");
    given(
        &[(path, &other)],
        "@php($post = 1) {{ show($post) }}",
        &["1"],
    );
}

#[test]
fn included_templates_receive_the_variables_of_their_users() {
    let other = controller("view('posts.page', ['post' => $post, 'title' => 'a']);");
    let page = "resources/views/posts/page.blade.php";
    let controller = ("app/Http/Controllers/Tried.php", &*other);
    for (template, expected) in [
        ("@include('tried')", ["App\\Models\\Post", "string"]),
        ("@extends('tried')", ["App\\Models\\Post", "string"]),
        (
            "@includeIf('tried', ['title' => 1])",
            ["App\\Models\\Post", "int"],
        ),
        (
            "@includeWhen($title, 'tried')",
            ["App\\Models\\Post", "string"],
        ),
        (
            "@includeIsolated('tried', ['post' => $title])",
            ["string", "<missing>"],
        ),
        ("@each('tried', [1, 2], 'post')", ["int", "<missing>"]),
        (
            "@foreach([1] as $post) @include('tried') @endforeach",
            ["int", "string"],
        ),
    ] {
        given(
            &[controller, (page, template)],
            "{{ show($post, $title) }}",
            &expected,
        );
    }
    // 使う側の変数が分からなければ、使われる側でも分からない。
    given(
        &[
            (page, "@include('tried')"),
            ("routes/tried.php", "<?php view('tried', ['post' => 1]);"),
        ],
        "{{ show($post) }}",
        &["<missing>"],
    );
}

#[test]
fn templates_using_themselves_are_read_once() {
    let page = "resources/views/posts/page.blade.php";
    let other = controller("view('tried', ['post' => $post, 'title' => 'a']);");
    given(
        &[
            ("app/Http/Controllers/Tried.php", &other),
            (page, "@include('tried')"),
        ],
        "@include('tried') @include('posts.page') {{ show($post, $title) }}",
        &["App\\Models\\Post", "string"],
    );
}

#[test]
fn classes_expose_their_public_properties_to_their_templates() {
    let component = "<?php namespace App\\View\\Components;\n\
        class Tried extends \\Illuminate\\View\\Component {\n\
        public function __construct(public \\App\\Models\\Post $post, protected int $hidden) {}\n\
        public function render() { return view('tried', ['title' => 'a']); } }";
    given(
        &[("app/View/Components/Tried.php", component)],
        "{{ show($post, $title, $hidden) }}",
        &["App\\Models\\Post", "string", "<missing>"],
    );
    let pdf = "<?php namespace Barryvdh\\DomPDF;\n\
        class PDF { public function loadView(string $view, array $data = []): self {} }\n\
        (new PDF)->loadView('tried', ['post' => new \\App\\Models\\Post]);";
    given(
        &[("vendor/pdf.php", pdf)],
        "{{ show($post) }}",
        &["App\\Models\\Post"],
    );
    let mail = "<?php namespace App\\Mail;\nuse Illuminate\\Mail\\Mailables\\Content;\n\
        class Tried extends \\Illuminate\\Mail\\Mailable {\n\
        public function __construct(public \\App\\Models\\Post $post) {}\n\
        public function content(): Content {\n\
        return new Content(markdown: 'tried', with: ['title' => 'a']); } }";
    given(
        &[("app/Mail/Tried.php", mail)],
        "{{ show($post, $title) }}",
        &["App\\Models\\Post", "string"],
    );
}

#[test]
fn every_template_has_shared_variables() {
    types(
        "{{ show($errors, $app, $__env) }}",
        &[
            "Illuminate\\Support\\ViewErrorBag",
            "Illuminate\\Foundation\\Application",
            "Illuminate\\View\\Factory",
        ],
    );
    offers("{{ $err<> }}", &["$errors"]);
}

#[test]
fn declared_properties_are_variables_of_any_type() {
    let source = "@props(['type' => 'info', 'message']) {{ show($type, $message) }}";
    types(source, &["<missing>", "<missing>"]);
    offers(
        "@props(['type' => 'info', 'message']) {{ $<> }}",
        &["$type", "$message"],
    );
}

/// コントローラーの変数を使うテンプレート `page` があるとき、`components/card.blade.php` に書いた `source` の
/// `show(...)` に渡した値の型。
#[track_caller]
fn card(page: &str, source: &str, expected: &[&str]) {
    let controller = controller("view('page', ['post' => $post, 'title' => 'a']);");
    let path = "resources/views/components/card.blade.php";
    let files = [
        ("app/Http/Controllers/Tried.php", &*controller),
        ("resources/views/page.blade.php", page),
        (path, source),
    ];
    let mut index = SAMPLE.clone();
    for (path, source) in files {
        let path = root().join(path);
        let arena = LocalArena::new();
        let summary = summarize_source(&arena, source.as_bytes(), Syntax::of(&path));
        index.set(path, summary.unwrap());
    }
    let arena = LocalArena::new();
    let program = Syntax::of(&root().join(path)).parse(&arena, source.as_bytes());
    let mut shown = Shown::default();
    analyze(program, &index, &mut shown);
    assert_eq!(shown.types, expected, "{page} {source}");
}

#[test]
fn components_receive_the_types_of_their_attributes() {
    let post = "App\\Models\\Post";
    let slot = "Illuminate\\View\\ComponentSlot";
    let show = "{{ show($post) }}";
    for page in [
        "<x-card :post=\"$post\" />",
        "<x-card :$post></x-card>",
        "<x-card title='a' :post='$post' @class(['a' => $title]) @click=\"b\">a</x-card>",
        "@if($title) <x-card\n  {{-- a > b --}}\n  :post=\"$post\"\n> @endif",
        "@foreach([$post] as $a) <x-card :post=\"$a\" /> @endforeach",
    ] {
        card(page, show, &[post]);
    }
    card(
        "<x-card user-name=\"{{ $title }}\" is_new b=c d=\"\" ::e=\"f\" />",
        "{{ show($userName, $is_new, $isNew, $b, $d, $e) }}",
        &[
            "string",
            "<missing>",
            "bool",
            "string",
            "string",
            "<missing>",
        ],
    );
    // 渡す値の違う所がある。
    let twice = "<x-card :post=\"$post\" /> <x-card :post=\"$title\" />";
    card(twice, show, &["App\\Models\\Post|string"]);
    // 何を渡すか分からない所がある。
    for page in [
        "<x-card :post=\"$post\" /> <x-card {{ $attributes }} />",
        "<x-card :post=\"$post\" /> <x-card {{ $attributes->merge(['a' => 1]) }} />",
        "<x-card :post=\"$post\" @if($title) :title=\"$title\" @endif />",
        "<x-card :post=\"$unknown\" />",
        "<x-card :post=\"$post\" /> <x-card :attributes=\"$title\" />",
        "<x-other :post=\"$post\" />",
    ] {
        card(page, show, &["<missing>"]);
    }
    // `<x-slot>` は、囲んでいるコンポーネントのもの。
    for page in [
        "<x-card><x-slot:foot-note class=\"a\">a</x-slot></x-card>",
        "<x-card><x-slot name=\"footNote\">a</x-slot></x-card>",
        "<x-card><x-icon /><x-other :a=\"$title\">b</x-other><x-slot:footNote>a</x-slot></x-card>",
        "<x-card><x-other @if($title) a @endif /><x-slot:footNote>a</x-slot></x-card>",
    ] {
        card(page, "{{ show($footNote) }}", &[slot]);
    }
    card(
        "<x-card><x-slot name=\"foot_note\">a</x-slot><x-slot name=\"a-b\">a</x-slot></x-card>",
        "{{ show($foot_note, $footNote, $aB) }}",
        &[slot, "<missing>", "<missing>"],
    );
    let other = "<x-card :post=\"$post\"><x-other><x-slot:post>a</x-slot></x-other></x-card>";
    card(other, show, &[post]);
    let named = "<x-card :post=\"$post\"><x-slot :name=\"$title\">a</x-slot></x-card>";
    card(named, show, &["<missing>"]);
}

#[test]
fn declared_properties_are_also_of_the_type_of_their_defaults() {
    let page = "<x-card :post=\"$post\" title=\"a\" /> <x-card :post=\"$post\" />";
    card(
        page,
        "@props(['post', 'title' => null, 'size' => 1]) {{ show($post, $title, $size) }}",
        &["App\\Models\\Post", "?string", "<missing>"],
    );
    // 書いていない属性は、変数でなくなる。名前の形を変えたものは残る。
    let page =
        "<x-card :post=\"$post\" user_name=\"a\" size=\"b\"><x-slot:foot>a</x-slot></x-card>";
    card(
        page,
        "{{ show($post) }} @props(['size']) {{ show($post, $size, $userName, $user_name, $foot) }}",
        &[
            "App\\Models\\Post",
            "<missing>",
            "string",
            "string",
            "<missing>",
            "Illuminate\\View\\ComponentSlot",
        ],
    );
    card(
        page,
        "@props(['user_name' => null]) {{ show($user_name) }}",
        &["?string"],
    );
    // 名前の分からないものがあれば、消えるとは限らない。
    card(
        page,
        "@props([$a]) {{ show($post) }}",
        &["App\\Models\\Post"],
    );
    // 属性のほかから渡したものは残る。
    card(
        "<x-card :post=\"$post\" /> @include('components.card', ['post' => 1])",
        "@props(['size']) {{ show($post) }}",
        &["int"],
    );
    card(
        page,
        "@aware(['post' => 1]) {{ show($post) }}",
        &["<missing>"],
    );
}

#[test]
fn components_with_classes_receive_only_their_properties() {
    let class = "<?php namespace App\\View\\Components;\n\
        class Tried extends \\Illuminate\\View\\Component {\n\
        public function __construct(public string $title) {}\n\
        public function render() { return view('components.tried'); } }";
    let mut index = SAMPLE.clone();
    let template = "resources/views/components/tried.blade.php";
    let source = "{{ show($title, $size) }}";
    for (path, source) in [
        ("app/View/Components/Tried.php", class),
        (
            "resources/views/page.blade.php",
            "<x-tried :title=\"1\" :size=\"2\" />",
        ),
        (template, source),
    ] {
        let path = root().join(path);
        let arena = LocalArena::new();
        let summary = summarize_source(&arena, source.as_bytes(), Syntax::of(&path));
        index.set(path, summary.unwrap());
    }
    let arena = LocalArena::new();
    let program = Syntax::of(&root().join(template)).parse(&arena, source.as_bytes());
    let mut shown = Shown::default();
    analyze(program, &index, &mut shown);
    assert_eq!(shown.types, ["string", "<missing>"]);
}

#[test]
fn directives_are_offered_in_text() {
    offers("<p>@for<></p>", &["for", "foreach", "forelse"]);
    offers("@<>", &["if", "endif", "includeWhen"]);
    let nothing = |marked: &str| {
        let offset = marked.find("<>").unwrap();
        let source = marked.replacen("<>", "", 1);
        let found = complete(&index(&source), Syntax::of(&template()), &source, offset);
        assert_eq!(found.items, [], "{marked}");
    };
    nothing("a@for<>");
    nothing("@@for<>");
    nothing("<x-a fo<> />");
    nothing("<x-slot fo<> />");
}

#[test]
fn renaming_variables_keeps_the_names_of_attributes() {
    let source = "@php($post = 1) {{ $post }} <x-a :$post :b=\"$post\" />";
    let index = index(source);
    let read = read(source);
    let root = root();
    let project = Project {
        index: &index,
        folders: &Folders::new([&root]),
        read: &read,
        cancelled: &AtomicBool::new(false),
    };
    let at = |nth: usize| {
        let start = source.match_indices("$post").nth(nth).unwrap().0 + 1;
        TextRange {
            start: u32::try_from(start).unwrap(),
            end: u32::try_from(start + 4).unwrap(),
        }
    };
    let renamed = rename(&project, &template(), &Symbol::Variable(at(0)), "entry").unwrap();
    let ranges = |places: Vec<Location>| -> Vec<TextRange> {
        places.into_iter().map(|place| place.range).collect()
    };
    assert_eq!(ranges(renamed.edits), [at(0), at(1), at(3)]);
    assert_eq!(ranges(renamed.maybe), [at(2)]);
}
