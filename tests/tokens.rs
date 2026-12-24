//! 意味による色分け。

use std::path::{Path, PathBuf};

use mago_allocator::LocalArena;
use php_taso_lsp::index::Index;
use php_taso_lsp::parse::Syntax;
use php_taso_lsp::project::{index_directory, summarize_source};
use php_taso_lsp::stubs;
use php_taso_lsp::tokens::{Modifiers, tokens};

const MODIFIERS: [(Modifiers, &str); 7] = [
    (Modifiers::DECLARATION, "declaration"),
    (Modifiers::READONLY, "readonly"),
    (Modifiers::STATIC, "static"),
    (Modifiers::DEPRECATED, "deprecated"),
    (Modifiers::ABSTRACT, "abstract"),
    (Modifiers::DOCUMENTATION, "documentation"),
    (Modifiers::DEFAULT_LIBRARY, "library"),
];

/// `index` に `source` を足したときの、`path` の名前と、その種類と修飾。
fn shown_in(mut index: Index, path: &Path, source: &str) -> Vec<String> {
    let syntax = Syntax::of(path);
    let summary = summarize_source(&LocalArena::new(), source.as_bytes(), syntax).unwrap();
    index.set(path.into(), summary);
    let arena = LocalArena::new();
    let found = tokens(syntax.parse(&arena, source.as_bytes()), &index);
    let ends = found.iter().map(|token| token.range.end);
    assert!(
        found
            .iter()
            .skip(1)
            .zip(ends)
            .all(|(token, end)| end <= token.range.start),
        "重なっている"
    );
    let shown = found.iter().map(|token| {
        let written = &source[token.range.start as usize..token.range.end as usize];
        let modifiers = MODIFIERS
            .iter()
            .filter(|(modifier, _)| token.modifiers.contains(*modifier));
        let modifiers: String = modifiers.map(|(_, name)| format!(" {name}")).collect();
        format!("{written} {:?}{modifiers}", token.kind)
    });
    shown.collect()
}

fn shown(source: &str) -> Vec<String> {
    let index = Index::with_php(stubs::summary());
    shown_in(index, Path::new("/a.php"), &format!("<?php\n{source}"))
}

#[track_caller]
fn check(source: &str, expected: &[&str]) {
    assert_eq!(shown(source), expected, "{source}");
}

fn laravel() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel");
    assert!(
        root.join("vendor/autoload.php").exists(),
        "先に composer install --working-dir=tests/fixtures/laravel を実行する"
    );
    root
}

#[test]
fn declarations_and_imports_have_kinds() {
    check(
        "namespace App\\Models;
use Countable;
use Gone\\Bar as Baz;
use App\\{Models\\User, Other};
use function strlen;
abstract class User implements Countable { const A = 1; abstract function f(int $x); static function g() {} }
interface I {}
trait T {}
enum Suit: string { case H = 'h'; const D = self::H; }
const X = 1; X;",
        &[
            "App\\Models Namespace",
            "Countable Interface library",
            // `Bar` は見つからないので、名前空間だけ。
            "Gone Namespace",
            "App Namespace",
            "Models Namespace",
            "User Class abstract",
            "strlen Function library",
            "User Class declaration abstract",
            "Countable Interface library",
            "A Property declaration readonly static",
            "f Method declaration abstract",
            "$x Parameter declaration",
            "g Method declaration static",
            "I Interface declaration",
            "T Class declaration",
            "Suit Enum declaration",
            "H EnumMember declaration",
            "D Property declaration readonly static",
            "H EnumMember",
            "X Variable declaration readonly",
            "X Variable readonly",
        ],
    );
}

/// 指すものの分からない名前は除く。変数とキーワードは、書き方だけで分かる。
#[test]
fn only_known_members_are_named() {
    check(
        "class A { public $b; function f() { $this->b; self::class; } }
$a = new A; $a->b; $a->gone; $a->gone(); A::GONE; Gone::x(); gone(name: true); $a::$c; $x->b;",
        &[
            "A Class declaration",
            "$b Property declaration",
            "f Method declaration",
            "b Property",
            "$a Variable declaration",
            "A Class",
            "$a Variable",
            "b Property",
            "$a Variable",
            "$a Variable",
            "A Class",
            "name Parameter",
            "$a Variable",
            "$x Variable",
        ],
    );
}

#[test]
fn enum_cases_differ_from_constants() {
    check(
        "enum S { case A; const B = self::A; } S::A->name; S::B; S::cases();",
        &[
            "S Enum declaration",
            "A EnumMember declaration",
            "B Property declaration readonly static",
            "A EnumMember",
            "S Enum",
            "A EnumMember",
            "name Property readonly library",
            "S Enum",
            "B Property readonly static",
            "S Enum",
            "cases Method static library",
        ],
    );
}

/// 引数は、中で値を入れ直しても、クロージャとアロー関数に渡しても引数。
#[test]
fn parameters_differ_from_variables() {
    check(
        "function f($a, $b) { $a = 1; $c = 1; function ($d) use ($a, $c) { $a; $b; $d; }; fn ($e) => $a . $e . $c; \"$a {$b->c} ${a}\"; }",
        &[
            "f Function declaration",
            "$a Parameter declaration",
            "$b Parameter declaration",
            "$a Parameter",
            "$c Variable declaration",
            "$d Parameter declaration",
            "$a Parameter",
            "$c Variable",
            "$a Parameter",
            // `use` に書いていないので、外側の引数ではない。
            "$b Variable",
            "$d Parameter",
            "$e Parameter declaration",
            "$a Parameter",
            "$e Parameter",
            "$c Variable",
            "$a Parameter",
            "$b Parameter",
            "a Parameter",
        ],
    );
}

#[test]
fn deprecated_and_readonly_declarations_are_marked_where_they_are_used() {
    check(
        "/** @deprecated */ function f() {}
readonly class A {
    /** Not deprecated. */ public int $a;
    function __construct(public int $b) {}
    #[\\Deprecated] function old() {}
    /** @deprecated */ const C = 1;
}
/** @deprecated Use A. */ interface I { #[Deprecated] const D = 1; }
enum E { /** @deprecated */ case Old; }
class P { public readonly int $r; /** @deprecated */ public $s; }
f(); $a = new A(1); $a->a; $a->b; $a->old(); A::C; I::D; E::Old; $p = new P; $p->r; $p->s;",
        &[
            "f Function declaration deprecated",
            "A Class declaration",
            "$a Property declaration readonly",
            "__construct Method declaration",
            // 使う側の `$a->b` では、`readonly` のプロパティ。
            "$b Parameter declaration",
            "Deprecated Class library",
            "old Method declaration deprecated",
            "C Property declaration readonly static deprecated",
            "I Interface declaration deprecated",
            "Deprecated Class library",
            "D Property declaration readonly static deprecated",
            "E Enum declaration",
            "Old EnumMember declaration deprecated",
            "P Class declaration",
            "$r Property declaration readonly",
            "$s Property declaration deprecated",
            "f Function deprecated",
            "$a Variable declaration",
            "A Class",
            "$a Variable",
            "a Property readonly",
            "$a Variable",
            "b Property readonly",
            "$a Variable",
            "old Method deprecated",
            "A Class",
            "C Property readonly static deprecated",
            "I Interface deprecated",
            "D Property readonly static deprecated",
            "E Enum",
            "Old EnumMember deprecated",
            "$p Variable declaration",
            "P Class",
            "$p Variable",
            "r Property readonly",
            "$p Variable",
            "s Property deprecated",
        ],
    );
}

/// 名前空間の中の `Deprecated` は、別のクラス。
#[test]
fn another_attribute_named_deprecated_marks_nothing() {
    check(
        "namespace App; #[Deprecated] function f() {} #[\\Deprecated] function g() {}",
        &[
            "App Namespace",
            "f Function declaration",
            "Deprecated Class library",
            "g Function declaration deprecated",
        ],
    );
}

/// 中身のないメソッドは、`abstract` と書けないインターフェースのものも抽象。
#[test]
fn methods_without_a_body_are_abstract() {
    check(
        "interface I { function f(); }
abstract class A implements I { abstract static function g(); function h() { $this->f(); $this->h(); self::g(); } }",
        &[
            "I Interface declaration",
            "f Method declaration abstract",
            "A Class declaration abstract",
            "I Interface",
            "g Method declaration static abstract",
            "h Method declaration",
            "f Method abstract",
            "h Method",
            "g Method static abstract",
        ],
    );
}

/// 標準の関数の非推奨は、埋め込んだデータから分かる。
#[test]
fn deprecated_functions_of_php_are_marked() {
    check(
        "utf8_encode('a'); strlen('a');",
        &[
            "utf8_encode Function deprecated library",
            "strlen Function library",
        ],
    );
}

/// 文章は、エディターの色分けに任せる。
#[test]
fn docblocks_name_types_and_their_parameters() {
    check(
        "/**
 * An A of T.
 * @template T of \\App\\B
 * @phpstan-type Alias int
 * @method static A make(int $x)
 */
class A { /** @param T $a The A. @return Alias */ function f($a) {} } A::make();
namespace App; class B {}",
        &[
            "T TypeParameter documentation",
            "App Namespace documentation",
            "B Class documentation",
            "A Class documentation",
            "A Class declaration",
            "T TypeParameter documentation",
            "f Method declaration",
            "$a Parameter declaration",
            "A Class",
            "make Method static",
            "App Namespace",
            "B Class declaration",
        ],
    );
}

#[test]
fn members_of_anonymous_classes_and_traits_have_kinds() {
    check(
        "new class (1) extends A { public static $p; function m() {} }; class A {} new \\A; new namespace\\A;
trait T { function foo() {} } class U { use T { foo as bar; } } (new U)->bar();",
        &[
            "A Class",
            "$p Property declaration static",
            "m Method declaration",
            "A Class declaration",
            "A Class",
            "A Class",
            "T Class declaration",
            "foo Method declaration",
            "U Class declaration",
            "T Class",
            "foo Method",
            "U Class",
            "bar Method",
        ],
    );
}

/// 属性の名前と、ディレクティブと、地の文は HTML のもの。
#[test]
fn templates_have_the_names_of_their_php() {
    let root = laravel();
    let source = "@php\n/** @var \\App\\Models\\Post $post */\n@endphp
@foreach($posts as $post)
<x-gone :post=\"$post\" :$post title=\"a {{ $post->id }}\">{{ route('a') }}</x-gone>
@endforeach\n{{ \\App\\Models\\Post::query()->find(1)?->author }}\n";
    let index = index_directory(&root).unwrap();
    let path = root.join("resources/views/tried.blade.php");
    assert_eq!(
        shown_in(index, &path, source),
        [
            "App\\Models Namespace documentation",
            "Post Class documentation",
            "$posts Variable",
            "$post Variable declaration",
            "$post Variable",
            "$post Variable",
            "$post Variable",
            "route Function",
            "App\\Models Namespace",
            "Post Class",
            "query Method static",
            "find Method",
            "author Method",
        ]
    );
}
