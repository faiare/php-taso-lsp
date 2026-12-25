// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/ClassMover/Tests/Adapter/TolerantParser/TolerantClassReplacerTest.php @ 8244fb37

//! ファイルを移すときの書き換えのテスト。場面の一部は、上流のテストから移した。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use mago_allocator::LocalArena;
use php_taso_lsp::folders::Folders;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::{index_directory, php_files};
use php_taso_lsp::references::Project;
use php_taso_lsp::rename::{Kept, Moved, moved};
use rayon::prelude::*;

use crate::annotations::SAMPLES;
use crate::marked::Marked;

const COMPOSER: &str = r#"{
    "autoload": {"psr-4": {"App\\": "app/", "Lib\\": "lib/"}},
    "autoload-dev": {"psr-4": {"Tests\\": "tests/"}}
}"#;

fn root(path: &str) -> PathBuf {
    Path::new("/p").join(path)
}

/// 編集を後ろから当てる。重なっていれば失敗する。
fn apply(sources: &mut BTreeMap<PathBuf, String>, edits: &Moved) {
    let mut next: Option<(&Path, u32)> = None;
    for (place, text) in edits.edits.iter().rev() {
        if let Some((path, start)) = next
            && path == place.path
        {
            assert!(place.range.end <= start, "重なった編集: {place:?} {text}");
        }
        next = Some((&place.path, place.range.start));
        let source = sources.get_mut(&place.path).unwrap();
        source.replace_range(place.range.start as usize..place.range.end as usize, text);
    }
}

struct Outcome {
    /// 編集を当てたソース。移す前のパスで持つ。
    sources: BTreeMap<PathBuf, String>,
    moved: Moved,
}

impl Outcome {
    #[track_caller]
    fn is(&self, path: &str, expected: &str) -> &Self {
        assert_eq!(self.sources[&root(path)], expected, "{path}");
        self
    }

    fn kept(&self) -> Vec<(&str, &Kept)> {
        let kept = self.moved.kept.iter();
        kept.map(|(path, kept)| {
            let path = path.strip_prefix("/p").unwrap();
            (path.to_str().unwrap(), kept)
        })
        .collect()
    }

    /// 変えなかった場所の、行の内容。
    fn maybe(&self, files: &[(&str, &str)]) -> Vec<String> {
        let shown = self.moved.maybe.iter().map(|place| {
            let (_, source) = files.iter().find(|(p, _)| root(p) == place.path).unwrap();
            let at = place.range.start as usize;
            let start = source[..at].rfind('\n').map_or(0, |at| at + 1);
            source[start..].lines().next().unwrap().trim().to_owned()
        });
        shown.collect()
    }
}

fn move_files(moves: &[(&str, &str)], files: &[(&str, &str)]) -> Outcome {
    move_files_of(COMPOSER, moves, files)
}

fn move_files_of(composer: &str, moves: &[(&str, &str)], files: &[(&str, &str)]) -> Outcome {
    let mut sources = BTreeMap::new();
    for (path, source) in files {
        sources.insert(root(path), (*source).to_owned());
    }
    let marked = Marked::of(sources);
    let moves: Vec<_> = moves.iter().map(|(a, b)| (root(a), root(b))).collect();
    let moved = marked
        .project(|project| {
            let read = |path: &Path| {
                if path == root("composer.json") {
                    return Some(composer.as_bytes().to_vec());
                }
                (project.read)(path)
            };
            let project = Project {
                read: &read,
                ..*project
            };
            moved(&project, &moves)
        })
        .unwrap();
    let mut sources = marked.sources;
    apply(&mut sources, &moved);
    Outcome { sources, moved }
}

/// `app/Foo.php` を移して、知らせることがないこと。
#[track_caller]
fn check(to: &str, files: &[(&str, &str, &str)]) {
    let sources: Vec<(&str, &str)> = files.iter().map(|(path, a, _)| (*path, *a)).collect();
    let outcome = move_files(&[("app/Foo.php", to)], &sources);
    for (path, _, expected) in files {
        outcome.is(path, expected);
    }
    assert_eq!(outcome.kept(), []);
    assert_eq!(outcome.maybe(&sources), [""; 0]);
}

const FOO: &str = "<?php\n\nnamespace App;\n\nclass Foo\n{\n}\n";

#[test]
fn a_moved_class_is_followed_however_it_is_written() {
    check(
        "app/Models/Foo.php",
        &[
            (
                "app/Foo.php",
                "<?php\n\nnamespace App;\n\nclass Foo\n{\n    public function build(): Foo { return new self(); }\n}\n",
                "<?php\n\nnamespace App\\Models;\n\nclass Foo\n{\n    public function build(): Foo { return new self(); }\n}\n",
            ),
            (
                "app/Same.php",
                "<?php\n\nnamespace App;\n\n/** @see Foo */\nclass Same extends Foo {}\n",
                "<?php\n\nnamespace App;\n\nuse App\\Models\\Foo;\n\n/** @see Foo */\nclass Same extends Foo {}\n",
            ),
            (
                "app/Models/Bar.php",
                "<?php\n\nnamespace App\\Models;\n\nuse App\\Foo;\nuse Countable;\n\n/** @var Foo|\\App\\Foo */\nclass Bar extends Foo {}\n",
                "<?php\n\nnamespace App\\Models;\n\nuse Countable;\n\n/** @var Foo|\\App\\Models\\Foo */\nclass Bar extends Foo {}\n",
            ),
            (
                "routes.php",
                "<?php\n\nuse App\\Foo;\nuse App\\Foo as F;\nuse App;\n\nnew Foo; new F; new App\\Foo; new \\App\\Foo; \\app\\foo::class;\n",
                "<?php\n\nuse App\\Models\\Foo;\nuse App\\Models\\Foo as F;\nuse App\\Models;\n\nnew Foo; new F; new Models\\Foo; new \\App\\Models\\Foo; \\App\\Models\\Foo::class;\n",
            ),
        ],
    );
}

#[test]
fn a_renamed_class_keeps_its_place() {
    check(
        "app/Bar.php",
        &[
            (
                "app/Foo.php",
                FOO,
                "<?php\n\nnamespace App;\n\nclass Bar\n{\n}\n",
            ),
            (
                "app/Same.php",
                "<?php\nnamespace App;\n\n/** @return Foo[] */\nfunction f(?Foo $a) { return namespace\\Foo::class; }\n",
                "<?php\nnamespace App;\n\n/** @return Bar[] */\nfunction f(?Bar $a) { return namespace\\Bar::class; }\n",
            ),
            (
                "a.php",
                "<?php\nuse App\\Foo;\nuse App\\Foo as Baz;\nnew Foo; new Baz;\n",
                "<?php\nuse App\\Bar;\nuse App\\Bar as Baz;\nnew Bar; new Baz;\n",
            ),
        ],
    );
}

#[test]
fn neighbours_are_imported_where_the_file_goes() {
    let near = "<?php\nnamespace App;\nclass Near {}\n";
    let there = "<?php\nnamespace App\\Models;\nclass There {}\n";
    let helper = "<?php\nnamespace App;\nfunction helper() {}\nconst LIMIT = 1;\n";
    check(
        "app/Models/Foo.php",
        &[
            ("app/Near.php", near, near),
            ("app/Models/There.php", there, there),
            ("app/helper.php", helper, helper),
            (
                "app/Foo.php",
                "<?php\n\nnamespace App;\n\nuse App\\Models\\There;\nuse Countable;\n\n/** @property Near $a */\nclass Foo extends Near implements Countable\n{\n    /** @return There<Near> The value */\n    function f(There $a) { return helper(strlen('')) + LIMIT + PHP_INT_MAX + Models\\There::X; }\n}\n",
                "<?php\n\nnamespace App\\Models;\n\nuse App\\Near;\nuse Countable;\nuse const App\\LIMIT;\nuse function App\\helper;\n\n/** @property Near $a */\nclass Foo extends Near implements Countable\n{\n    /** @return There<Near> The value */\n    function f(There $a) { return helper(strlen('')) + LIMIT + PHP_INT_MAX + There::X; }\n}\n",
            ),
        ],
    );
}

#[test]
fn grouped_imports_are_split_only_when_needed() {
    let two = "<?php\nnamespace App\\Two;\nclass A {}\nclass B {}\n";
    check(
        "app/Two/Foo.php",
        &[
            (
                "app/Foo.php",
                "<?php\nnamespace App;\nclass Foo {}\n",
                "<?php\nnamespace App\\Two;\nclass Foo {}\n",
            ),
            ("app/Two/A.php", two, two),
            (
                "a.php",
                "<?php\nuse App\\{Foo, Two\\A};\nnew Foo; new A;\n",
                "<?php\nuse App\\{Two\\Foo, Two\\A};\nnew Foo; new A;\n",
            ),
            (
                "b.php",
                "<?php\nuse App\\{Foo as Baz};\nnew Baz;\n",
                "<?php\nuse App\\Two\\{Foo as Baz};\nnew Baz;\n",
            ),
            (
                "c.php",
                "<?php\nuse App\\Two\\A, App\\Foo;\nuse App\\Two\\B;\nnew Foo;\n",
                "<?php\nuse App\\Two\\A, App\\Two\\Foo;\nuse App\\Two\\B;\nnew Foo;\n",
            ),
        ],
    );
    let files = [
        ("app/Foo.php", FOO),
        ("app/A.php", "<?php\nnamespace App;\nclass A {}\n"),
        ("app/B.php", "<?php\nnamespace App;\nclass B {}\n"),
        (
            "a.php",
            "<?php\nuse App\\{A, B, Foo};\nuse App\\{Foo as F, B as C};\nuse App\\{A as D, Foo as G, B as E};\n",
        ),
    ];
    move_files(&[("app/Foo.php", "lib/Foo.php")], &files).is(
        "a.php",
        "<?php\nuse App\\{A, B};\nuse App\\{B as C};\nuse App\\{A as D, B as E};\nuse Lib\\Foo;\nuse Lib\\Foo as F;\nuse Lib\\Foo as G;\n",
    );
}

/// 短い名前が重なるときは、前の名前を別名として残すか、完全な名前で書く。
#[test]
fn names_that_collide_are_told_apart() {
    let other = "<?php\nnamespace Lib;\nclass Bar {}\nclass Near {}\n";
    let near = "<?php\nnamespace App;\nclass Near {}\n";
    check(
        "app/Two/Bar.php",
        &[
            ("lib/Bar.php", other, other),
            ("app/Near.php", near, near),
            (
                "app/Foo.php",
                "<?php\nnamespace App;\nuse Lib\\Bar;\nclass Foo extends Bar { function f(Near $a): Foo {} }\n",
                "<?php\nnamespace App\\Two;\nuse App\\Near;\nclass Bar extends \\Lib\\Bar { function f(Near $a): Bar {} }\n",
            ),
            (
                "a.php",
                "<?php\nuse App\\Foo;\nuse Lib\\Bar;\nnew Foo; new Bar;\n",
                "<?php\nuse App\\Two\\Bar as Foo;\nuse Lib\\Bar;\nnew Foo; new Bar;\n",
            ),
            (
                "app/Same.php",
                "<?php\nnamespace App;\nuse Lib\\Bar;\nnew Foo; new Bar;\n",
                "<?php\nnamespace App;\nuse App\\Two\\Bar as Foo;\nuse Lib\\Bar;\nnew Foo; new Bar;\n",
            ),
        ],
    );
    // 移した先の名前空間の関数に、標準の関数が隠れる。
    let shadow = "<?php\nnamespace Lib;\nfunction strlen($a) {}\n";
    check(
        "lib/Foo.php",
        &[
            ("lib/functions.php", shadow, shadow),
            (
                "app/Foo.php",
                "<?php\nnamespace App;\nclass Foo { function f() { strlen(''); trim(''); } }\n",
                "<?php\nnamespace Lib;\nclass Foo { function f() { \\strlen(''); trim(''); } }\n",
            ),
        ],
    );
}

#[test]
fn files_moved_together_follow_each_other() {
    let files = [
        (
            "app/Old/A.php",
            "<?php\nnamespace App\\Old;\nuse App\\Old\\Sub\\C;\nclass A extends B { function f(C $c, Sub\\C $d, \\App\\Old\\B $e) {} }\n",
        ),
        ("app/Old/B.php", "<?php\nnamespace App\\Old;\nclass B {}\n"),
        (
            "app/Old/Sub/C.php",
            "<?php\nnamespace App\\Old\\Sub;\nuse App\\Old\\{A, B};\nclass C { function f(A $a, B $b) {} }\n",
        ),
        (
            "a.php",
            "<?php\nuse App\\Old;\nnew Old\\A; new Old\\Sub\\C;\n",
        ),
    ];
    let outcome = move_files(&[("app/Old", "app/New")], &files);
    outcome
        .is(
            "app/Old/A.php",
            "<?php\nnamespace App\\New;\nuse App\\New\\Sub\\C;\nclass A extends B { function f(C $c, Sub\\C $d, \\App\\New\\B $e) {} }\n",
        )
        .is("app/Old/B.php", "<?php\nnamespace App\\New;\nclass B {}\n")
        .is(
            "app/Old/Sub/C.php",
            "<?php\nnamespace App\\New\\Sub;\nuse App\\New\\{A, B};\nclass C { function f(A $a, B $b) {} }\n",
        )
        .is("a.php", "<?php\nuse App\\New;\nnew New\\A; new New\\Sub\\C;\n");
    assert_eq!(outcome.kept(), []);

    // 別々の所へ移す。中のファイルを別に移すなら、そちらに従う。
    let outcome = move_files(
        &[("app/Old", "lib"), ("app/Old/B.php", "app/B.php")],
        &files,
    );
    outcome
        .is(
            "app/Old/A.php",
            "<?php\nnamespace Lib;\nuse App\\B;\nuse Lib\\Sub\\C;\nclass A extends B { function f(C $c, Sub\\C $d, \\App\\B $e) {} }\n",
        )
        .is("app/Old/B.php", "<?php\nnamespace App;\nclass B {}\n")
        .is(
            "app/Old/Sub/C.php",
            "<?php\nnamespace Lib\\Sub;\nuse App\\B;\nuse Lib\\A;\nclass C { function f(A $a, B $b) {} }\n",
        )
        .is("a.php", "<?php\nnew Lib\\A; new Lib\\Sub\\C;\n");
}

/// 2 つの名前を入れ替える。
#[test]
fn names_can_be_swapped() {
    let files = [
        (
            "app/A.php",
            "<?php\nnamespace App;\nclass A { const X = B::class; }\n",
        ),
        ("app/B.php", "<?php\nnamespace App;\nclass B {}\n"),
        ("a.php", "<?php\nuse App\\A;\nuse App\\B;\nnew A; new B;\n"),
    ];
    let moves = [("app/A.php", "app/B.php"), ("app/B.php", "app/A.php")];
    let outcome = move_files(&moves, &files);
    outcome
        .is(
            "app/A.php",
            "<?php\nnamespace App;\nclass B { const X = A::class; }\n",
        )
        .is("app/B.php", "<?php\nnamespace App;\nclass A {}\n")
        .is("a.php", "<?php\nuse App\\B;\nuse App\\A;\nnew B; new A;\n");
    assert_eq!(outcome.kept(), []);
}

#[test]
fn a_class_without_a_namespace_gets_one() {
    let class = "<?php\n\nclass Foo extends Near\n{\n    /** @return Exception */\n    function f() { return new Exception(strlen('')); }\n}\n";
    let files = [
        ("old/Foo.php", class),
        ("old/Near.php", "<?php class Near {}"),
        ("a.php", "<?php\n\nnew Foo;\nnew \\Foo;\n"),
        (
            "b.php",
            "<?php\n\nnamespace B;\n\nuse Foo;\n\nnew Foo;\n'Foo';\n",
        ),
    ];
    let outcome = move_files(&[("old/Foo.php", "app/Foo.php")], &files);
    outcome
        .is(
            "old/Foo.php",
            "<?php\n\nnamespace App;\n\nuse Exception;\nuse Near;\n\nclass Foo extends Near\n{\n    /** @return Exception */\n    function f() { return new Exception(strlen('')); }\n}\n",
        )
        .is("a.php", "<?php\n\nuse App\\Foo;\n\nnew Foo;\nnew \\App\\Foo;\n")
        .is("b.php", "<?php\n\nnamespace B;\n\nuse App\\Foo;\n\nnew Foo;\n'Foo';\n");
    assert_eq!(outcome.maybe(&files), ["'Foo';"]);

    let files = [("old/Foo.php", "<html><?php class Foo {}")];
    let outcome = move_files(&[("old/Foo.php", "app/Foo.php")], &files);
    assert_eq!(outcome.kept(), [("old/Foo.php", &Kept::NoPlace)]);
}

#[test]
fn every_declaration_in_the_namespace_moves() {
    let files = [
        (
            "app/Foo.php",
            "<?php\nnamespace App {\n    class Foo {}\n    class Extra {}\n    function run() {}\n    const X = 1;\n    define('App\\Y', 1);\n}\nnamespace Other {\n    class Rest extends \\App\\Extra {}\n}\n",
        ),
        (
            "app/Same.php",
            "<?php\nnamespace App;\nnew Extra; run(); X; \\App\\Y; new \\Other\\Rest;\n",
        ),
        (
            "a.php",
            "<?php\nuse App\\Extra;\nuse function App\\run;\nuse const App\\X;\nnew Extra; run(); X;\n",
        ),
    ];
    let outcome = move_files(&[("app/Foo.php", "lib/Foo.php")], &files);
    outcome
        .is(
            "app/Foo.php",
            "<?php\nnamespace Lib {\n    class Foo {}\n    class Extra {}\n    function run() {}\n    const X = 1;\n    define('App\\Y', 1);\n}\nnamespace Other {\n    class Rest extends \\Lib\\Extra {}\n}\n",
        )
        .is(
            "app/Same.php",
            "<?php\nnamespace App;\n\nuse Lib\\Extra;\nuse const Lib\\X;\nuse function Lib\\run;\n\nnew Extra; run(); X; \\App\\Y; new \\Other\\Rest;\n",
        )
        .is(
            "a.php",
            "<?php\nuse Lib\\Extra;\nuse function Lib\\run;\nuse const Lib\\X;\nnew Extra; run(); X;\n",
        );
    assert_eq!(outcome.kept(), []);
}

/// 前置きが空なら、名前空間のないクラスにもなる。
#[test]
fn a_namespace_can_be_added_and_removed() {
    let composer = r#"{"autoload": {"psr-4": {"": "src/"}}}"#;
    let files = [
        (
            "src/A/Foo.php",
            "<?php\n\nnamespace A;\n\nuse Countable;\n\nclass Foo extends Near implements Countable {}\n",
        ),
        (
            "src/A/Bar.php",
            "<?php\nnamespace A {\n    class Bar extends Near {}\n}\n",
        ),
        ("src/A/Near.php", "<?php\nnamespace A;\nclass Near {}\n"),
        (
            "src/Baz.php",
            "<?php\nnamespace {\n    class Baz extends ArrayObject {}\n}\n",
        ),
        (
            "a.php",
            "<?php\nnamespace A;\nnew Foo; new Bar; new \\Baz;\n",
        ),
    ];
    let moves = [
        ("src/A/Foo.php", "src/Foo.php"),
        ("src/A/Bar.php", "src/Bar.php"),
        ("src/Baz.php", "src/A/Baz.php"),
    ];
    let outcome = move_files_of(composer, &moves, &files);
    outcome
        .is(
            "src/A/Foo.php",
            "<?php\n\nuse A\\Near;\n\nclass Foo extends Near implements Countable {}\n",
        )
        .is(
            "src/A/Bar.php",
            "<?php\nnamespace {\n\nuse A\\Near;\n\n    class Bar extends Near {}\n}\n",
        )
        .is(
            "src/Baz.php",
            "<?php\nnamespace A {\n\nuse ArrayObject;\n\n    class Baz extends ArrayObject {}\n}\n",
        )
        .is(
            "a.php",
            "<?php\nnamespace A;\n\nuse Bar;\nuse Foo;\n\nnew Foo; new Bar; new \\A\\Baz;\n",
        );
    assert_eq!(outcome.kept(), []);
}

/// 確かに決まらないものは、変えずに知らせる。
#[test]
fn uncertain_moves_are_reported() {
    let lone = |source: &str, from: &str, to: &str| {
        let user = "<?php\nnew \\App\\Foo; new \\Foo;\n";
        let files = [(from, source), ("a.php", user)];
        let outcome = move_files(&[(from, to)], &files);
        assert_eq!(outcome.moved.edits, []);
        assert!(outcome.moved.kept.len() <= 1);
        outcome.moved.kept.first().map(|(_, kept)| kept.clone())
    };
    let kept = |to: &str| lone(FOO, "app/Foo.php", to);
    assert_eq!(kept("scripts/Foo.php"), Some(Kept::NotAutoloaded));
    assert_eq!(kept("app/Foo.txt"), Some(Kept::NotAutoloaded));
    let invalid = |name: &str| Some(Kept::InvalidName(name.to_owned()));
    assert_eq!(kept("app/foo-bar.php"), invalid("App\\foo-bar"));
    assert_eq!(kept("app/my-dir/Foo.php"), invalid("App\\my-dir\\Foo"));
    assert_eq!(kept("app/List.php"), invalid("App\\List"));

    let several = "<?php\nnamespace App;\nclass A {}\nclass B {}\n";
    assert_eq!(
        lone(several, "app/Foo.php", "lib/Foo.php"),
        Some(Kept::Mismatched)
    );
    let elsewhere = "<?php\nnamespace Legacy;\nclass Foo {}\n";
    assert_eq!(
        lone(elsewhere, "app/Foo.php", "lib/Foo.php"),
        Some(Kept::Mismatched)
    );
    assert_eq!(
        lone(FOO, "vendor/v/Foo.php", "app/X/Foo.php"),
        Some(Kept::Outside)
    );
    // 場所によらないものは、知らせることもない。
    assert_eq!(lone("<?php\nreturn [];\n", "app/a.php", "lib/b.php"), None);
    assert_eq!(lone("<?php\nclass A {}\n", "old/x.php", "old/y.php"), None);
    // クラスの名前が、もう移した先に合っている。
    assert_eq!(lone(FOO, "old/Foo.php", "app/Foo.php"), None);

    let outcome = move_files(&[("app/Gone.php", "lib/Gone.php"), ("a.txt", "b.txt")], &[]);
    assert_eq!(outcome.kept(), [("app/Gone.php", &Kept::NotIndexed)]);
}

#[test]
fn names_in_use_are_not_taken() {
    let files = [
        ("app/Foo.php", FOO),
        ("lib/Foo.php", "<?php\nnamespace Lib;\nclass Foo {}\n"),
        ("tests/Foo.php", "<?php\nnamespace Tests;\nclass Foo {}\n"),
        (
            "a.php",
            "<?php\nnew \\App\\Foo; new \\Lib\\Foo; new \\Tests\\Foo;\n",
        ),
    ];
    let conflict = |name: &str| Kept::Conflict(name.to_owned());
    let outcome = move_files(&[("app/Foo.php", "lib/Foo.php")], &files);
    assert_eq!(outcome.kept(), [("app/Foo.php", &conflict("Lib\\Foo"))]);
    assert_eq!(outcome.moved.edits, []);
    // `Lib\Foo` を移せないので、空くはずだった名前にも移せない。
    let moves = [
        ("app/Foo.php", "lib/Foo.php"),
        ("lib/Foo.php", "tests/Foo.php"),
    ];
    let outcome = move_files(&moves, &files);
    assert_eq!(
        outcome.kept(),
        [
            ("app/Foo.php", &conflict("Lib\\Foo")),
            ("lib/Foo.php", &conflict("Tests\\Foo")),
        ]
    );
    assert_eq!(outcome.moved.edits, []);
}

#[test]
fn what_is_left_is_reported() {
    let files = [
        (
            "app/Foo.php",
            "<?php\nnamespace App;\nclass Foo extends Lost\n{\n    /** @param Unknown $a */\n    function f($a) {}\n}\n",
        ),
        (
            "helper.php",
            "<?php\nnamespace App {\n    class Foo {}\n    new Foo;\n}\n",
        ),
        (
            "a.php",
            "<?php\n// App\\Foo\n$a = 'App\\Foo';\n$b = 'App\\\\Foo@run';\n/** Uses Foo and\n * \\App\\Foo here */\n",
        ),
    ];
    let outcome = move_files(&[("app/Foo.php", "lib/Foo.php")], &files);
    outcome.is(
        "helper.php",
        "<?php\nnamespace App {\n    class Foo {}\n    new \\Lib\\Foo;\n}\n",
    );
    assert_eq!(
        outcome.maybe(&files),
        [
            "$a = 'App\\Foo';",
            "$b = 'App\\\\Foo@run';",
            "* \\App\\Foo here */",
            "class Foo extends Lost",
            "class Foo {}",
        ]
    );
}

#[test]
fn line_endings_and_opening_statements_are_kept() {
    check(
        "lib/Foo.php",
        &[
            (
                "app/Foo.php",
                "<?php\r\n\r\ndeclare(strict_types=1);\r\n\r\nnamespace App;\r\n\r\nclass Foo {}\r\n",
                "<?php\r\n\r\ndeclare(strict_types=1);\r\n\r\nnamespace Lib;\r\n\r\nclass Foo {}\r\n",
            ),
            (
                "app/Same.php",
                "<?php\r\n\r\nnamespace App;\r\n\r\nnew Foo;\r\n",
                "<?php\r\n\r\nnamespace App;\r\n\r\nuse Lib\\Foo;\r\n\r\nnew Foo;\r\n",
            ),
            (
                "lib/Other.php",
                "<?php\r\n\r\nnamespace Lib;\r\n\r\nuse App\\Foo;\r\n\r\nnew Foo;\r\n",
                "<?php\r\n\r\nnamespace Lib;\r\n\r\nnew Foo;\r\n",
            ),
        ],
    );
}

/// 上流の `TolerantClassReplacerTest` の場面。
#[test]
fn upstream_scenes() {
    let hello = "<?php\n\nnamespace App;\n\nuse App\\Foobar\\Warble;\nuse App\\Foobar\\Barfoo;\nuse App\\Barfoo as ZedZed;\n\nclass Hello\n{\n    public function something(): void\n    {\n        $foo = new Warble();\n        $bar = new Demo();\n        //this should not be found as it is de-referenced\n        ZedZed::something();\n        assert(Barfoo::class === 'Foo');\n        Barfoo::foobar();\n    }\n}\n";
    let warble = "<?php\nnamespace App\\Foobar;\nclass Warble {}\n";
    let files = [("app/Hello.php", hello), ("app/Foobar/Warble.php", warble)];
    // 移したクラスの短い名前が、使う側のクラスと重なる（上流は、壊れたコードにする）。
    let outcome = move_files(&[("app/Foobar/Warble.php", "lib/Hello.php")], &files);
    outcome.is(
        "app/Hello.php",
        &hello.replace("use App\\Foobar\\Warble;", "use Lib\\Hello as Warble;"),
    );
    let outcome = move_files(&[("app/Hello.php", "app/Definee.php")], &files);
    outcome.is(
        "app/Hello.php",
        &hello.replace("class Hello", "class Definee"),
    );
    let outcome = move_files(&[("app/Hello.php", "app/Definee/Foobar.php")], &files);
    outcome.is(
        "app/Hello.php",
        &hello
            .replace("namespace App;", "namespace App\\Definee;")
            .replace("class Hello", "class Foobar"),
    );

    let files = [
        (
            "old/Example.php",
            "<?php\n\nclass Example\n{\n    public function build()\n    {\n        return new self();\n    }\n}\n",
        ),
        (
            "a.php",
            "<?php\n\nclass ClassOne\n{\n    public function build(): Example\n    {\n    }\n}\n",
        ),
        (
            "b.php",
            "<?php\n\nuse Example as BadExample;\n\nclass Example2 extends BadExample\n{\n}\n",
        ),
        (
            "c.php",
            "<?php\nenum Goodbye\n{\n    case Foo;\n}\nfunction f(\\Example $test) {}\n",
        ),
    ];
    let outcome = move_files(&[("old/Example.php", "lib/Example.php")], &files);
    outcome
        .is("old/Example.php", "<?php\n\nnamespace Lib;\n\nclass Example\n{\n    public function build()\n    {\n        return new self();\n    }\n}\n")
        .is("a.php", "<?php\n\nuse Lib\\Example;\n\nclass ClassOne\n{\n    public function build(): Example\n    {\n    }\n}\n")
        .is("b.php", "<?php\n\nuse Lib\\Example as BadExample;\n\nclass Example2 extends BadExample\n{\n}\n")
        .is("c.php", "<?php\nenum Goodbye\n{\n    case Foo;\n}\nfunction f(\\Lib\\Example $test) {}\n");
}

/// 1 つのファイルの名前が指すもの。書かれた順。`use` の中と、変数は除く。
struct Names<'a> {
    uses: &'a [TextRange],
    found: Vec<(TextRange, String)>,
}

impl Observer for Names<'_> {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        let inside = |around: &TextRange| around.start <= range.start && range.end <= around.end;
        if !matches!(symbol, Some(Symbol::Variable(_))) && !self.uses.iter().any(inside) {
            let shown = symbol.map_or("?".to_owned(), |symbol| format!("{symbol:?}"));
            self.found.push((range, shown));
        }
    }

    fn expression(&mut self, range: TextRange, r#type: &php_taso_lsp::types::Type) {
        self.found.push((range, format!("{type}")));
    }
}

/// ファイルの中のすべての名前と式の、指すものと型。宣言の型（docblock を含む）も加える。
fn meanings(index: &Index, path: &Path, source: &str) -> Vec<String> {
    use mago_syntax::cst::{Node, Program};
    fn uses(node: Node, found: &mut Vec<TextRange>) {
        match node {
            Node::Use(r#use) => found.push(TextRange::of(r#use)),
            node => node.visit_children(|child| uses(child, found)),
        }
    }
    let arena = LocalArena::new();
    let program: &Program = parse(&arena, source.as_bytes());
    assert!(program.errors.is_empty(), "{}: {source}", path.display());
    let mut ranges = Vec::new();
    uses(Node::Program(program), &mut ranges);
    let mut names = Names {
        uses: &ranges,
        found: Vec::new(),
    };
    analyze(program, index, &mut names);
    names.found.sort();
    let mut shown: Vec<String> = names.found.into_iter().map(|(_, name)| name).collect();
    let summary = summarize(program);
    for class in &summary.classes {
        shown.push(format!(
            "{} {:?} {:?} {:?} {:?}",
            class.name, class.parents, class.interfaces, class.traits, class.documented
        ));
        for method in &class.methods {
            let types = method.parameters.iter().map(|p| (&p.r#type, &p.declared));
            let types: Vec<_> = types.collect();
            shown.push(format!(
                "{} {types:?} {:?} {:?}",
                method.name, method.returned, method.documented
            ));
        }
        for property in &class.properties {
            shown.push(format!(
                "{} {:?} {:?}",
                property.name, property.r#type, property.declared
            ));
        }
    }
    // 位置は、編集の分だけずれる。
    let without_places = |text: String| {
        let mut parts = text.split("range: TextRange {");
        let first = parts.next().unwrap_or_default().to_owned();
        parts.fold(first, |text, part| text + part.split_once('}').unwrap().1)
    };
    // 無名クラスの名前には、書かれた名前空間が付く。
    let anonymous = |text: String| {
        let mut parts = text.split("\\class@anonymous");
        let mut result = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            let namespace = |c: char| c.is_alphanumeric() || c == '_' || c == '\\';
            result.truncate(result.trim_end_matches(namespace).len());
            result = result + "class@anonymous" + part;
        }
        result
    };
    shown
        .into_iter()
        .map(without_places)
        .map(anonymous)
        .collect()
}

/// `text` の中の完全な名前 `old` を `new` にする。
fn renamed(text: &str, old: &str, new: &str) -> String {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '\\');
    let (mut result, mut rest) = (String::new(), text);
    while let Some(at) = rest.find(old) {
        let after = &rest[at + old.len()..];
        result.push_str(&rest[..at]);
        let whole = !word(result.chars().next_back()) && !word(after.chars().next());
        result.push_str(if whole { new } else { old });
        rest = after;
    }
    result + rest
}

/// 1 つのクラスの、移した先のファイルと新しい名前。
///
/// 別の名前空間へ短い名前を変えずにと、変えて。それに、同じ名前空間で名前だけ。
fn places(root: &Path, from: &Path, class: &str) -> [(PathBuf, String); 3] {
    let (namespace, stem) = class.rsplit_once('\\').unwrap();
    let (folder, base) = if from.starts_with(root.join("database")) {
        ("database/factories", "Database\\Factories")
    } else if from.starts_with(root.join("app")) {
        ("app", "App")
    } else {
        ("src", "App")
    };
    let far = root.join(folder).join("Far");
    [
        (
            far.join(format!("Away/{stem}.php")),
            format!("{base}\\Far\\Away\\{stem}"),
        ),
        (
            far.join(format!("Moved{stem}.php")),
            format!("{base}\\Far\\Moved{stem}"),
        ),
        (
            from.with_file_name(format!("Moved{stem}.php")),
            format!("{namespace}\\Moved{stem}"),
        ),
    ]
}

/// サンプルのクラスを 1 つずつ移し、アプリのすべてのファイルの名前と型が、前と同じものを指すこと。
fn move_every_class(sample: &str) {
    let (_, directories) = SAMPLES.iter().find(|(name, _)| *name == sample).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let root = fixtures.join(sample);
    let mut index = index_directory(&root).unwrap();
    let mut sources = BTreeMap::new();
    for directory in *directories {
        for path in php_files(&root.join(directory)).unwrap() {
            // アプリを起動すると作られるもの。
            if path.starts_with(root.join("bootstrap/cache")) {
                continue;
            }
            let mut source = fs::read_to_string(&path).unwrap();
            // 書かなければ、クラスの名前を変えると表も変わり、列が分からなくなる。
            for (class, table) in [
                ("Post", "posts"),
                ("User", "users"),
                ("Comment", "comments"),
            ] {
                if path.ends_with(format!("app/Models/{class}.php")) {
                    let at = source.find("\n{\n").unwrap() + "\n{\n".len();
                    source.insert_str(at, &format!("    protected $table = '{table}';\n"));
                    let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
                    index.set(path.clone(), summary);
                }
            }
            sources.insert(path, source);
        }
    }
    if sample == "laravel" {
        // アプリの雛形にある設定。サンプルにはなく、vendor の既定の設定が `App\Models\User` を指している。
        let inner = "vendor/laravel/framework/config/auth.php";
        let source = fs::read_to_string(root.join(inner)).unwrap();
        let path = root.join("config/auth.php");
        let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
        index.set(path.clone(), summary);
        sources.insert(path, source);
    }
    let before: BTreeMap<&Path, Vec<String>> = sources
        .iter()
        .map(|(path, source)| (&**path, meanings(&index, path, source)))
        .collect();
    let classes: Vec<(&PathBuf, &str)> = sources
        .keys()
        .filter_map(|path| {
            let stem = path.file_stem()?.to_str()?;
            let mut classes = index.file(path)?.classes.iter().map(|class| &*class.name);
            let class = classes.find(|name| name.rsplit('\\').next() == Some(stem))?;
            Some((path, class))
        })
        .collect();
    let moved_count: usize = classes
        .par_iter()
        .map(|(from, class)| {
            let places = places(&root, from, class);
            for (to, new) in &places {
                let project = Project {
                    index: &index,
                    folders: &Folders::new([&root]),
                    read: &|path| match sources.get(path) {
                        Some(source) => Some(source.clone().into_bytes()),
                        None => fs::read(path).ok(),
                    },
                    cancelled: &AtomicBool::new(false),
                };
                let result = moved(&project, &[((*from).clone(), to.clone())]).unwrap();
                assert_eq!(result.kept, [], "{class}");
                let mut changed = sources.clone();
                apply(&mut changed, &result);
                let mut changed_index = index.clone();
                changed_index.remove(from);
                for (path, source) in &changed {
                    if *source != sources[path] || path == *from {
                        let arena = LocalArena::new();
                        let summary = summarize(parse(&arena, source.as_bytes()));
                        let place = if path == *from { to } else { path };
                        changed_index.set(place.clone(), summary);
                    }
                }
                let escaped = |name: &str| name.replace('\\', "\\\\");
                for (path, source) in &changed {
                    let after = meanings(&changed_index, path, source);
                    let expected = before[&**path].iter().map(|name| {
                        renamed(&renamed(name, class, new), &escaped(class), &escaped(new))
                    });
                    let expected: Vec<String> = expected.collect();
                    let pairs = expected.iter().zip(&after);
                    let lost: Vec<_> = pairs.filter(|(a, b)| a != b).collect();
                    let same = lost.is_empty() && expected.len() == after.len();
                    assert!(same, "{class} → {new}: {}\n{lost:#?}", path.display());
                }
            }
            places.len()
        })
        .sum();
    println!("{sample}: {} クラス、移動 {moved_count} 件", classes.len());
    assert!(classes.len() > 15);
}

#[test]
fn every_class_of_the_laravel_sample_can_be_moved() {
    move_every_class("laravel");
}

#[test]
fn every_class_of_the_symfony_sample_can_be_moved() {
    move_every_class("symfony");
}
