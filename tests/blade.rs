//! Blade のテンプレート。
//!
//! 索引はサンプルのアプリ（`fixtures/laravel`）のもので、Laravel のソースは本物。そこに、試すテンプレートを
//! 1 つずつ足す。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use mago_allocator::LocalArena;
use php_taso_lsp::completion::{Completion, complete, signature};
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
    let summary = summarize_source(&LocalArena::new(), source.as_bytes(), Syntax::Blade);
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
    let program = Syntax::Blade.parse(&arena, source.as_bytes());
    let mut shown = Shown::default();
    analyze(program, &index(source), &mut shown);
    shown
}

/// `show(...)` に渡した値の型。
#[track_caller]
fn types(source: &str, expected: &[&str]) {
    assert_eq!(tried(source).types, expected, "{source}");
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
    let found = complete(&index(&source), Syntax::Blade, &source, at);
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
        root: &root,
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
        "@fore<>",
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
        let found = signature(&index(source), Syntax::Blade, source, at).expect(source);
        assert_eq!(
            found.symbol.to_string(),
            r"Illuminate\Database\Eloquent\Builder::where"
        );
    }
}
