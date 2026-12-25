//! コードアクションの提案。直した後のソース全体を比べる。
//!
//! 足したメソッドを PHP が受け入れることは、`tests/fixtures/check_actions.php` で確かめる。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use mago_allocator::LocalArena;
use php_taso_lsp::actions::{Action, Kind, Title, find};
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::locale::Locale;
use php_taso_lsp::parse::{Syntax, TextRange, parse};
use php_taso_lsp::stubs;

static PHP: LazyLock<Index> = LazyLock::new(|| Index::with_php(stubs::summary()));

/// 最初のファイルの `|` の位置（2 つあれば、その間）への提案と、印を除いたソース。
fn ask(files: &[(&str, &str)], everywhere: bool) -> (Vec<Action>, String) {
    let (path, marked) = files[0];
    let source = marked.replace('|', "");
    let first = marked.find('|').expect("位置の印がない");
    let last = marked.rfind('|').unwrap();
    let range = TextRange::at(first, last.saturating_sub(first + 1));
    let mut files: Vec<(PathBuf, String)> = files
        .iter()
        .map(|(path, source)| (path.into(), (*source).to_owned()))
        .collect();
    files[0].1.clone_from(&source);
    let mut index = PHP.clone();
    for (path, source) in &files {
        let arena = LocalArena::new();
        let program = Syntax::of(path).parse(&arena, source.as_bytes());
        index.set(path.clone(), summarize(program));
    }
    let read = |path: &Path| {
        let mut files = files.iter();
        let (_, source) = files.find(|(known, _)| known == path)?;
        Some(source.clone().into_bytes())
    };
    let path = Path::new(path);
    let found = find(&index, path, &source, range, &read, &|_| true, everywhere);
    (found, source)
}

fn apply(source: &str, action: &Action) -> String {
    let mut text = source.to_owned();
    let ends = action.edits.windows(2);
    assert!(
        ends.into_iter()
            .all(|pair| pair[0].range.end <= pair[1].range.start),
        "編集が重なっているか、順に並んでいない: {:?}",
        action.edits
    );
    for edit in action.edits.iter().rev() {
        text.replace_range(
            edit.range.start as usize..edit.range.end as usize,
            &edit.text,
        );
    }
    let arena = LocalArena::new();
    assert!(!parse(&arena, text.as_bytes()).has_errors(), "{text}");
    text
}

#[track_caller]
fn titles(files: &[(&str, &str)], expected: &[&str]) {
    let (found, _) = ask(files, false);
    let found = found
        .iter()
        .map(|action| action.title.text(Locale::Japanese));
    let found: Vec<String> = found.collect();
    assert_eq!(found, expected);
}

/// 種類 `kind` の、ただ 1 つの提案を当てたもの。
#[track_caller]
fn check(files: &[(&str, &str)], kind: Kind, expected: &str) {
    let (found, source) = ask(files, kind == Kind::OrganizeImports);
    let found: Vec<&Action> = found.iter().filter(|action| action.kind == kind).collect();
    let [action] = found[..] else {
        panic!("提案が 1 つでない: {found:?}");
    };
    assert_eq!(apply(&source, action), expected);
}

/// `declared` の宣言を足す相手 `class` に、`expected` のメソッドが足される。
#[track_caller]
fn implements(declared: &str, class: &str, expected: &str) {
    let files = [("a.php", class), ("b.php", declared)];
    check(&files, Kind::Implement, expected);
}

/// メソッドの提案がない。
#[track_caller]
fn implements_nothing(declared: &str, class: &str) {
    let (found, _) = ask(&[("a.php", class), ("b.php", declared)], false);
    let found: Vec<&Action> = found
        .iter()
        .filter(|action| action.kind == Kind::Implement)
        .collect();
    assert!(found.is_empty(), "{found:?}");
}

const LIBRARY: &str = "<?php
namespace Lib { class Post {} interface Shape {} trait Helps {} abstract class Base {}
    function slug() {} const LIMIT = 1; class Oops extends \\Exception {} }
namespace App\\Models { class Post {} }
";

#[test]
fn titles_are_written_in_both_languages() {
    let statement = || "use A\\B".to_owned();
    for (title, english, japanese) in [
        (
            Title::Import(statement()),
            "Add `use A\\B`",
            "`use A\\B` を追加",
        ),
        (
            Title::RemoveImport(statement()),
            "Remove unused `use A\\B`",
            "使っていない `use A\\B` を削除",
        ),
        (
            Title::RemoveUnusedImports,
            "Remove all unused `use` statements",
            "使っていない `use` をすべて削除",
        ),
        (
            Title::ImplementMethod("area".into()),
            "Implement method `area`",
            "未実装のメソッド `area` を追加",
        ),
        (
            Title::ImplementMethods(2),
            "Implement 2 missing methods",
            "未実装のメソッドを追加（2 個）",
        ),
    ] {
        assert_eq!(title.text(Locale::English), english);
        assert_eq!(title.text(Locale::Japanese), japanese);
    }
}

#[test]
fn missing_names_are_imported_one_by_one() {
    let files = |source: &'static str| [("a.php", source), ("b.php", LIBRARY)];
    // 名前空間の近いものを先に出す。
    titles(
        &files("<?php\nnamespace App;\nnew Po|st();\n"),
        &["`use App\\Models\\Post` を追加", "`use Lib\\Post` を追加"],
    );
    check(
        &files(
            "<?php\nnamespace App;\n\nuse A\\A;\nuse Z\\Z;\n\ntry { new A(new Z); } catch (|Oops) {}\n",
        ),
        Kind::Import,
        "<?php\nnamespace App;\n\nuse A\\A;\nuse Lib\\Oops;\nuse Z\\Z;\n\ntry { new A(new Z); } catch (Oops) {}\n",
    );
}

#[test]
fn functions_and_constants_are_imported() {
    let files = |source: &'static str| [("a.php", source), ("b.php", LIBRARY)];
    check(
        &files("<?php\n\nnamespace App;\n\necho |slug();\n"),
        Kind::Import,
        "<?php\n\nnamespace App;\n\nuse function Lib\\slug;\n\necho slug();\n",
    );
    check(
        &files("<?php\r\n\r\nuse A\\B;\r\n\r\necho LIMIT|, B::class;\r\n"),
        Kind::Import,
        "<?php\r\n\r\nuse A\\B;\r\nuse const Lib\\LIMIT;\r\n\r\necho LIMIT, B::class;\r\n",
    );
    // 定数は、大文字と小文字を区別する。
    titles(&files("<?php echo limi|t;"), &[]);
}

#[test]
fn only_names_that_fit_the_place_are_offered() {
    let files = |source: &'static str| [("a.php", source), ("b.php", LIBRARY)];
    for (source, expected) in [
        ("<?php new Sha|pe();", None),
        ("<?php new Ba|se();", None),
        ("<?php class A implements Sha|pe {}", Some("Shape")),
        ("<?php class A implements Ba|se {}", None),
        ("<?php class A extends Ba|se {}", Some("Base")),
        ("<?php class A { use Hel|ps; }", Some("Helps")),
        ("<?php try {} catch (Oo|ps) {}", Some("Oops")),
        ("<?php try {} catch (Sha|pe) {}", None),
        ("<?php function f(?Sha|pe $a) {}", Some("Shape")),
        (
            "<?php /** @param Sha|pe $a */ function f($a) {}",
            Some("Shape"),
        ),
        ("<?php /** Like a Sha|pe. */ function f($a) {}", None),
        (
            "<?php /** @template Shape\n * @param Sha|pe $a */ function f($a) {}",
            None,
        ),
    ] {
        let title = expected.map(|name| format!("`use Lib\\{name}` を追加"));
        let expected: Vec<&str> = title.as_deref().into_iter().collect();
        titles(&files(source), &expected);
    }
}

#[test]
fn names_that_cannot_be_fixed_by_an_import_are_left() {
    let files = |source: &'static str| [("a.php", source), ("b.php", LIBRARY)];
    for source in [
        // 見つかる名前。
        "<?php use Lib\\Shape; function f(Sha|pe $a) {}",
        "<?php namespace Lib; function f(Sha|pe $a) {}",
        "<?php namespace App; echo str|len('a'), PHP_EOL;",
        // 名前空間を書いた名前。
        "<?php new \\Oo|ps();",
        "<?php new B\\Oo|ps();",
        // 同じ名前で、別の（ない）ものを取り込んでいる。
        "<?php use Gone\\Oops; new Oo|ps();",
        // 名前でない所。
        "<?php $a = 'Oo|ps';",
        "<?php $a->Oo|ps;",
        "<?php namespace Oo|ps;",
        "<?php class A {}  |  ",
    ] {
        titles(&files(source), &[]);
    }
    titles(
        &[("a.blade.php", "{{ new Oo|ps() }}"), ("b.php", LIBRARY)],
        &[],
    );
}

#[test]
fn unused_imports_are_removed_without_sorting() {
    let source = "<?php

namespace App;

use Z\\Used;
use B\\Gone|;
use A\\{One, Two, Three};
use function C\\gone;
use A\\Documented;

/** @see Documented */
new Used(new Two);
";
    let files = [("a.php", source)];
    titles(
        &files,
        &[
            "使っていない `use B\\Gone` を削除",
            "使っていない `use` をすべて削除",
        ],
    );
    check(
        &files,
        Kind::RemoveImport,
        &source.replace("use B\\Gone|;\n", ""),
    );
    let all = source
        .replace("use B\\Gone|;\n", "")
        .replace("{One, Two, Three}", "{Two}")
        .replace("use function C\\gone;\n", "");
    check(&files, Kind::OrganizeImports, &all);
}

#[test]
fn removing_the_last_import_leaves_one_blank_line() {
    check(
        &[(
            "a.php",
            "<?php\n\nnamespace App;\n\nuse A|\\B;\nuse A\\C;\n\nclass D {}\n",
        )],
        Kind::OrganizeImports,
        "<?php\n\nnamespace App;\n\nclass D {}\n",
    );
    check(
        &[("a.php", "<?php use A|\\B; // why\necho 1;\n")],
        Kind::RemoveImport,
        "<?php  // why\necho 1;\n",
    );
    check(
        &[(
            "a.php",
            "<?php\nuse A\\{\n    One, // x\n    Tw|o, // y\n};\nnew One;\n",
        )],
        Kind::RemoveImport,
        "<?php\nuse A\\{\n    One, // y\n};\nnew One;\n",
    );
}

#[test]
fn imports_are_not_removed_when_it_is_uncertain() {
    for source in [
        "<?php use A|\\B; class {",
        "<?php use A|\\B; new B;",
        "<?php use A|\\B; /** B */ $a = 1;",
        "<?php use A|\\B; // @var B $a\n$a = 1;",
        "<?php use A\\B; $a| = 1;",
    ] {
        titles(&[("a.php", source)], &[]);
    }
    titles(&[("a.blade.php", "@use('A|\\B') {{ 1 }}")], &[]);
}

#[test]
fn methods_keep_their_signature() {
    implements(
        "<?php
namespace Lib\\Contracts;

use Lib\\Models\\{Post, Suit as Kind};
use Other\\Post as Imported;

const LOCAL = 2;

interface Store extends Reads
{
    const SIZE = 10;
    /** @param list<Post> $posts */
    public static function &make(array $posts, ?Post &$post, int|string|null $id = null, self ...$others): static;
    public function all(#[\\SensitiveParameter] Kind $kind = Kind::Hearts, int $size = self::SIZE * LOCAL, int $most = PHP_INT_MAX, array $options = ['a' => [1, 'b']], \\DateTimeInterface $at = new \\DateTime('now')): self;
    function untyped($a, Imported $b);
}
interface Reads { public function read(): iterable; }
",
        "<?php

namespace App;

use Lib\\Contracts\\Store;
use Other\\Post;

class Disk| implements Store
{
    private Post $post;

    public function read(): iterable
    {
        return [];
    }
}
",
        "<?php

namespace App;

use DateTime;
use DateTimeInterface;
use Lib\\Contracts\\Store;
use Lib\\Models\\Post as LibPost;
use Lib\\Models\\Suit;
use Other\\Post;

class Disk implements Store
{
    private Post $post;

    public function read(): iterable
    {
        return [];
    }

    public static function &make(array $posts, ?LibPost &$post, int|string|null $id = null, Store ...$others): static
    {
    }

    public function all(Suit $kind = Suit::Hearts, int $size = Store::SIZE * \\Lib\\Contracts\\LOCAL, int $most = PHP_INT_MAX, array $options = ['a' => [1, 'b']], DateTimeInterface $at = new DateTime('now')): Store
    {
    }

    public function untyped($a, Post $b)
    {
    }
}
",
    );
}

#[test]
fn methods_follow_the_style_of_the_file() {
    let declared = "<?php interface I { function a(); function b(): void; }";
    implements(
        declared,
        "<?php\nclass A| implements I {}\n",
        "<?php\nclass A implements I {\n    public function a()\n    {\n    }\n\n    public function b(): void\n    {\n    }\n}\n",
    );
    implements(
        declared,
        "<?php\r\nif (true) {\r\n\tclass A| implements I {\r\n\t\tfunction a() {\r\n\t\t}\r\n\t}\r\n}\r\n",
        "<?php\r\nif (true) {\r\n\tclass A implements I {\r\n\t\tfunction a() {\r\n\t\t}\r\n\r\n\t\tpublic function b(): void {\r\n\t\t}\r\n\t}\r\n}\r\n",
    );
    implements(
        "<?php interface I { function b(); }",
        "<?php\nfunction f() {\n  return new class| implements I {\n    use T; // last\n  };\n}\ntrait T {}\n",
        "<?php\nfunction f() {\n  return new class implements I {\n    use T; // last\n\n    public function b()\n    {\n    }\n  };\n}\ntrait T {}\n",
    );
    implements(
        "<?php interface I { function b(); }",
        "<?php\nenum E: int| implements I\n{\n    case One = 1;\n}\n",
        "<?php\nenum E: int implements I\n{\n    case One = 1;\n\n    public function b()\n    {\n    }\n}\n",
    );
}

#[test]
fn abstract_methods_of_classes_and_traits_are_added() {
    implements(
        "<?php
        abstract class P implements I { use T; public function done() {} abstract protected static function p(self $a): self; }
        interface I { function done(); function i(); }
        trait T { abstract function done(); }",
        "<?php\nclass A| extends P\n{\n}\n",
        "<?php\nclass A extends P\n{\n    protected static function p(P $a): P\n    {\n    }\n\n    public function i()\n    {\n    }\n}\n",
    );
}

#[test]
fn abstract_methods_of_a_used_trait_keep_self_and_visibility() {
    implements(
        "<?php trait T { abstract private function t(self $a, $b = self::X): static; const X = 1; }",
        "<?php\nclass A|\n{\n    use T;\n}\n",
        "<?php\nclass A\n{\n    use T;\n\n    private function t(self $a, $b = self::X): static\n    {\n    }\n}\n",
    );
}

#[test]
fn standard_interfaces_are_implemented() {
    implements(
        "<?php",
        "<?php\nnamespace App;\n\nclass A| implements \\ArrayAccess, \\Countable\n{\n}\n",
        "<?php\nnamespace App;\n\nclass A implements \\ArrayAccess, \\Countable\n{\n    public function offsetExists(mixed $offset): bool\n    {\n    }\n\n    public function offsetGet(mixed $offset): mixed\n    {\n    }\n\n    public function offsetSet(mixed $offset, mixed $value): void\n    {\n    }\n\n    public function offsetUnset(mixed $offset): void\n    {\n    }\n\n    public function count(): int\n    {\n    }\n}\n",
    );
}

#[test]
fn the_declaration_that_satisfies_all_others_is_used() {
    let class = "<?php\nclass A| implements I, J\n{\n}\n";
    let expected = |signature: &str| {
        format!("<?php\nclass A implements I, J\n{{\n    {signature}\n    {{\n    }}\n}}\n")
    };
    implements(
        "<?php interface I { function a(int $a); } interface J { function a($b, $c = 1): int; }",
        class,
        &expected("public function a($b, $c = 1): int"),
    );
    // 親子なら、下のものがもとの宣言を満たす。
    implements(
        "<?php interface I { function a(): iterable; } interface J extends I { function a(): array; }",
        class,
        &expected("public function a(): array"),
    );
    // どちらも、もう片方を満たすとは言えない。
    implements_nothing(
        "<?php interface I { function a(int $a); } interface J { function a(string $a); }",
        class,
    );
}

#[test]
fn methods_are_not_added_when_it_is_uncertain() {
    for (declared, class) in [
        (
            "<?php interface I { function a(); }",
            "<?php class A| implements I { function A() {} }",
        ),
        (
            "<?php interface I { function a(); }",
            "<?php abstract class A| implements I {}",
        ),
        (
            "<?php interface I { function a(); }",
            "<?php interface A| extends I {}",
        ),
        (
            "<?php interface I { function a(); }",
            "<?php class A| implements I, Gone {}",
        ),
        (
            "<?php interface I { function a(); }",
            "<?php class A| extends Gone implements I {}",
        ),
        (
            "<?php interface I { function a(); }",
            "<?php class A| implements I { function b( }",
        ),
        (
            "<?php interface I { function a(); }",
            "<?php class A implements I { public $a|; }",
        ),
        (
            "<?php interface I { function a(); }",
            "<?php class A| { abstract function b(); }",
        ),
        // 書いた場所で値の決まる既定値と、読めない定数。
        (
            "<?php interface I { function a($a = __CLASS__); }",
            "<?php class A| implements I {}",
        ),
        (
            "<?php interface I { function a($a = GONE); }",
            "<?php namespace N; class A| implements \\I {}",
        ),
        (
            "<?php abstract class I { private const X = 1; abstract function a($a = self::X); }",
            "<?php class A| extends I {}",
        ),
        (
            "<?php trait T { abstract function a(); }",
            "<?php class A| { use T { a as b; } function a() {} }",
        ),
        // PHP が実装を加えるか、実装できないもの。
        ("<?php", "<?php enum A|: int { case One = 1; }"),
        ("<?php", "<?php class A| implements Throwable {}"),
        ("<?php", "<?php class A| extends Exception {}"),
        ("<?php", "<?php class A| implements Traversable {}"),
        (
            "<?php interface I extends Traversable { function a(); }",
            "<?php class A| implements I {}",
        ),
    ] {
        implements_nothing(declared, class);
    }
}
