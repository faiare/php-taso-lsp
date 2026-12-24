//! 改名のテスト。
//!
//! ソースの印は `marked` と同じ。`«»` と `‹›` を付けた場所を変え、`{??}` は知らせるだけにする。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::annotations::{SAMPLES, annotations};
use crate::marked::{Marked, variable};
use crate::symbol::{constant, method, parse_symbol, property};
use mago_allocator::LocalArena;
use php_taso_lsp::folders::Folders;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::Symbol;
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::{index_directory, php_files};
use php_taso_lsp::references::{Location, Project, References};
use php_taso_lsp::rename::{Refusal, Rename, rename};

const FILE: &str = "/p/a.php";

/// 編集を後ろから当てたソース。
fn apply(
    sources: &BTreeMap<PathBuf, String>,
    edits: &[Location],
    name: &str,
) -> BTreeMap<PathBuf, String> {
    let mut sources = sources.clone();
    for edit in edits.iter().rev() {
        let source = sources.get_mut(&edit.path).unwrap();
        source.replace_range(edit.range.start as usize..edit.range.end as usize, name);
    }
    sources
}

fn errors(source: &str) -> usize {
    parse(&LocalArena::new(), source.as_bytes()).errors.len()
}

/// 改名した後の、同じ記号。
fn renamed_symbol(symbol: &Symbol, name: &str, edits: &[Location]) -> Symbol {
    let sibling = |full: &str| match full.rsplit_once('\\') {
        Some((namespace, _)) => format!("{namespace}\\{name}").into(),
        None => name.into(),
    };
    match symbol {
        Symbol::Class(class) => Symbol::Class(sibling(class)),
        Symbol::Function(function) => Symbol::Function(sibling(function)),
        Symbol::GlobalConstant(constant) => Symbol::GlobalConstant(sibling(constant)),
        Symbol::Method { class, .. } => method(class, name),
        Symbol::Property { class, .. } => property(class, name),
        Symbol::Constant { class, .. } => constant(class, name),
        Symbol::Variable(range) => {
            let edits = edits.iter().filter(|edit| edit.path == Path::new(FILE));
            let before = edits.filter(|edit| edit.range.end < range.end);
            // 手前の編集の分だけずれる。
            let shifted = before.fold(range.start as usize, |start, edit| {
                start + name.len() - (edit.range.end - edit.range.start) as usize
            });
            Symbol::Variable(TextRange::at(shifted, name.len()))
        }
    }
}

/// 印のとおりに変わり、そのまま解析でき、もう一度の改名で元に戻ること。
#[track_caller]
fn check(symbol: &Symbol, name: &str, files: &[(&str, &str)]) -> Rename {
    let marked = Marked::new(files);
    let result = marked
        .project(|p| rename(p, Path::new(FILE), symbol, name))
        .unwrap();
    let shown = |edits: &[Location], maybe: &[Location]| {
        marked.show(&References {
            references: edits.to_vec(),
            maybe: maybe.to_vec(),
            ..References::default()
        })
    };
    let expected = &marked.expected;
    let edits = [&expected.declarations[..], &expected.references[..]].concat();
    assert_eq!(
        shown(&result.edits, &result.maybe),
        shown(&edits, &expected.maybe)
    );

    let sources = apply(&marked.sources, &result.edits, name);
    for (path, source) in &sources {
        assert_eq!(errors(source), errors(&marked.sources[path]), "{source}");
    }
    let old = &result.edits[0];
    let old = &marked.sources[&old.path][old.range.start as usize..old.range.end as usize];
    let again = Marked::of(sources);
    let back = again
        .project(|p| {
            rename(
                p,
                Path::new(FILE),
                &renamed_symbol(symbol, name, &result.edits),
                old,
            )
        })
        .unwrap();
    assert_eq!(apply(&again.sources, &back.edits, old), marked.sources);
    result
}

#[track_caller]
fn check_variable(source: &str) {
    let source = format!("<?php {source}");
    let files = [("a.php", &*source)];
    check(&variable(&Marked::new(&files)), "renamed", &files);
}

/// 改名しない理由。
#[track_caller]
fn refused(symbol: &Symbol, name: &str, files: &[(&str, &str)]) -> Refusal {
    let marked = Marked::new(files);
    marked
        .project(|p| rename(p, Path::new(FILE), symbol, name))
        .unwrap_err()
}

#[track_caller]
fn check_conflict(symbol: &Symbol, name: &str, files: &[(&str, &str)]) {
    let refusal = refused(symbol, name, files);
    assert!(matches!(refusal, Refusal::Conflict { .. }), "{refusal:?}");
}

#[track_caller]
fn check_outside(symbol: &Symbol, files: &[(&str, &str)], expected: &str) {
    match refused(symbol, "renamed", files) {
        Refusal::Outside { symbol, .. } => assert_eq!(symbol, expected),
        refusal => panic!("{refusal:?}"),
    }
}

#[test]
fn variables_are_renamed_in_every_scope_that_shares_them() {
    check_variable(
        "function f($«a») { \"$‹a› ${‹a›}\"; return function () use ($‹a›) { return fn () => $‹a›; }; }",
    );
    check_variable("/** @param int ${?a?} */ function f($«a») { return compact('{?a?}'); }");
    let files = [
        ("a.php", "<?php function f($«a») { $‹a›; }"),
        ("b.php", "<?php f(‹a›: 1); f(b: 1); g(a: 1);"),
    ];
    check(&variable(&Marked::new(&files)), "renamed", &files);
}

#[test]
fn constructor_parameters_are_renamed_with_their_property() {
    let files = [(
        "a.php",
        "<?php class A { function __construct(private int $«a», $b) { $this->‹a› = $‹a› + $b; } function f($a) { return $this->‹a›; } }
        new A(‹a›: 1, b: 2);",
    )];
    check(&property("A", "a"), "renamed", &files);
    // 引数から尋ねても同じ。
    check(&variable(&Marked::new(&files)), "renamed", &files);
}

#[test]
fn methods_are_renamed_with_everything_they_override() {
    let files = [
        (
            "a.php",
            "<?php interface I { function «run»(); } abstract class P { abstract function ‹run›(); }
            class C extends P implements I { function ‹run›() { parent::‹run›(); } } class Alone { function run() {} }",
        ),
        (
            "b.php",
            "<?php trait T { function ‹run›() {} } class U implements I { use T; } class V { use T { ‹run› as go; } }
            function f(I $i, P $p, Alone $a, $x) { $i->‹run›(); $p->‹run›(); $a->run(); $x->{?run?}(); }
            new class implements I { function ‹run›() { $this->‹run›(); } }; new class { function run() {} };",
        ),
    ];
    for class in ["I", "P", "C", "T"] {
        check(&method(class, "run"), "renamed", &files);
    }
}

/// `P` と `I` は、両方を継承する `C` を通してだけつながる。
#[test]
fn unrelated_parents_are_joined_by_their_child() {
    let files = [(
        "a.php",
        "<?php interface I { function «run»(); } class P { function ‹run›() {} } class C extends P implements I {}",
    )];
    check(&method("P", "run"), "renamed", &files);
}

#[test]
fn private_members_are_renamed_alone() {
    let files = [(
        "a.php",
        "<?php class P { private function «run»() {} private $x; function f() { $this->‹run›(); $this->x; } }
        class C extends P { function run() {} public $x; } (new C)->run();",
    )];
    check(&method("P", "run"), "renamed", &files);
    let files = [(
        "a.php",
        "<?php class P { private function run() {} } class C extends P { function «run»() {} } (new C)->‹run›();",
    )];
    check(&method("C", "run"), "renamed", &files);
}

#[test]
fn properties_and_constants_are_renamed_with_their_redeclarations() {
    check(
        &property("C", "x"),
        "renamed",
        &[(
            "a.php",
            "<?php class P { protected static $«x»; } class C extends P { protected static $‹x› = 1; function f() { static::$‹x›; parent::$‹x›; self::X; } } ['x' => 1];",
        )],
    );
    check(
        &constant("I", "X"),
        "class_",
        &[(
            "a.php",
            "<?php interface I { const «X» = 1; } class C implements I { const ‹X› = self::‹X›, Y = 2; } C::‹X›; X;",
        )],
    );
    check(
        &constant("E", "One"),
        "Renamed",
        &[(
            "a.php",
            "<?php enum E { case «One»; case Two; function f() { return $this === self::‹One›; } }",
        )],
    );
}

#[test]
fn classes_are_renamed_without_touching_aliases() {
    let result = check(
        &Symbol::Class("N\\Foo".into()),
        "Renamed",
        &[
            ("a.php", "<?php namespace N; class «Foo» { const A = ‹Foo›::class; }"),
            ("Foo.php", "<?php namespace M; use N\\‹Foo›; new ‹Foo›; ‹Foo›::class; \\N\\‹Foo›::A; '{?N\\Foo?}'; /** {?Foo?} */"
                .replace("{?N\\Foo?}", "N\\{?Foo?}").as_str()),
            ("c.php", "<?php use N\\‹Foo› as Bar; use N; new Bar; new N\\‹Foo›;"),
            ("d.php", "<?php namespace M\\X; use N\\{‹Foo› as Foo}; new Foo; new \\Foo;"),
        ],
    );
    assert_eq!(result.files, []);

    let files = [
        ("src/Foo.php", "<?php class «Foo» {}"),
        ("a.php", "<?php new ‹Foo›;"),
    ];
    let result = check(&Symbol::Class("Foo".into()), "Bar", &files);
    let moved = |name: &str| Path::new("/p/src").join(name);
    assert_eq!(result.files, [(moved("Foo.php"), moved("Bar.php"))]);
}

#[test]
fn names_in_docblocks_are_renamed_when_they_are_certain() {
    check(
        &Symbol::Class("N\\Foo".into()),
        "Renamed",
        &[
            (
                "a.php",
                "<?php namespace N; /** @method ‹Foo› make() Foo */ class «Foo» {}"
                    .replace("() Foo", "() {?Foo?}")
                    .as_str(),
            ),
            (
                "b.php",
                "<?php use N\\‹Foo›; use N\\‹Foo› as Bar; /** @param ‹Foo›|Bar|\\N\\‹Foo›[] $a @see ‹Foo›::run() */ function f($a) {}",
            ),
        ],
    );
    check(
        &method("A", "run"),
        "renamed",
        &[(
            "a.php",
            "<?php class A { function «run»() {} } /** @method int ‹run›() @see A::‹run›() A::{?run?} */ class B extends A {}",
        )],
    );
    // 変えた後の名前を、docblock が別のクラスの名前として使っている。
    check_conflict(
        &Symbol::Class("N\\Foo".into()),
        "Bar",
        &[
            ("a.php", "<?php namespace N; class Foo {}"),
            (
                "b.php",
                "<?php namespace M; use N\\Foo; /** @param Bar $a */ function f(Foo $b, $a) {}",
            ),
        ],
    );
}

#[test]
fn functions_are_renamed_through_imports() {
    check(
        &Symbol::Function("N\\foo".into()),
        "renamed",
        &[
            (
                "a.php",
                "<?php namespace N; if (!function_exists('N\\{?foo?}')) { function «foo»() {} } ‹foo›();",
            ),
            (
                "b.php",
                "<?php use function N\\‹foo›; use function N\\‹foo› as bar; ‹foo›(); bar(); foo2();",
            ),
        ],
    );
}

#[test]
fn global_constants_are_renamed() {
    check(
        &Symbol::GlobalConstant("N\\X".into()),
        "RENAMED",
        &[
            ("a.php", "<?php namespace N; const «X» = 1; ‹X›; x;"),
            (
                "b.php",
                "<?php use const N\\‹X›; use const N\\‹X› as Z; ‹X›; Z; \\N\\‹X›;",
            ),
        ],
    );
    check(
        &Symbol::GlobalConstant("X".into()),
        "RENAMED",
        &[
            (
                "a.php",
                "<?php if (!defined('{?X?}')) define('«X»', 1); else define(\"‹X›\", 2);",
            ),
            ("b.php", "<?php namespace M; ‹X›; \\‹X›;"),
        ],
    );
}

#[test]
fn aliases_with_the_same_name_are_renamed_with_their_method() {
    let source = "<?php trait T { function «run»() {} } class C { use T { T::‹run› as public ‹run›; } } (new C)->‹run›();";
    check(&method("T", "run"), "renamed", &[("a.php", source)]);
}

#[test]
fn the_case_of_a_name_can_be_changed() {
    let files = [(
        "a.php",
        "<?php class «foo» { function RUN() { $this->run(); } } new ‹foo›;",
    )];
    check(&Symbol::Class("foo".into()), "Foo", &files);
    let files = [("a.php", "<?php const «run» = 1; ‹run›;")];
    check(&Symbol::GlobalConstant("run".into()), "RUN", &files);
    let files = [(
        "a.php",
        "<?php class A { function «run»() { $this->‹run›(); } }",
    )];
    check(&method("A", "run"), "Run", &files);
}

#[test]
fn unchanged_names_need_no_edits() {
    let marked = Marked::new(&[("a.php", "<?php class A {}")]);
    let result = marked.project(|p| rename(p, Path::new(FILE), &Symbol::Class("A".into()), "A"));
    assert_eq!(result, Ok(Rename::default()));
}

#[test]
fn names_must_be_valid() {
    let source = "<?php class A { function m($«a») {} const C = 1; public $p; } function f() {} const G = 1;";
    let files = [("a.php", source)];
    let class = Symbol::Class("A".into());
    let function = Symbol::Function("f".into());
    let global = Symbol::GlobalConstant("G".into());
    let a = variable(&Marked::new(&files));
    for (symbol, name) in [
        (&class, "1a"),
        (&class, ""),
        (&class, "a b"),
        (&class, "N\\B"),
        (&class, "String"),
        (&class, "match"),
        (&function, "list"),
        (&global, "list"),
        (&global, "NULL"),
        (&method("A", "m"), "__call"),
        (&constant("A", "C"), "class"),
        (&a, "this"),
        (&a, "$b"),
        (&a, "_GET"),
        (&property("A", "p"), "a-b"),
    ] {
        assert_eq!(
            refused(symbol, name, &files),
            Refusal::InvalidName(name.into())
        );
    }
    let accepts = |symbol: &Symbol, name: &str| {
        let marked = Marked::new(&files);
        assert!(
            marked
                .project(|p| rename(p, Path::new(FILE), symbol, name))
                .is_ok(),
            "{name}"
        );
    };
    accepts(&method("A", "m"), "list");
    accepts(&constant("A", "C"), "String");
    accepts(&function, "string");
    accepts(&global, "string");
    accepts(&class, "日本語");
}

#[test]
fn names_php_decides_are_kept() {
    let files = [(
        "a.php",
        "<?php class A { function __construct() {} } $_GET; $x;",
    )];
    let refusal = refused(&method("A", "__construct"), "make", &files);
    assert_eq!(refusal, Refusal::Predefined("__construct".into()));
    let refusal = refused(&Symbol::Variable(TextRange::at(44, 5)), "make", &files);
    assert_eq!(refusal, Refusal::Predefined("$_GET".into()));
}

#[test]
fn declarations_outside_the_project_are_not_renamed() {
    let vendor = (
        "vendor/v.php",
        "<?php namespace V; interface I { function run(); } class M { protected $x; } class Foo {}",
    );
    let files = [
        (
            "a.php",
            "<?php class A implements V\\I, Countable { function run() {} function count(): int { return 0; } } class B extends V\\M { protected $x; function own() {} }",
        ),
        vendor,
    ];
    check_outside(&method("A", "run"), &files, "V\\I::run");
    check_outside(&method("A", "count"), &files, "Countable::count");
    check_outside(&property("B", "x"), &files, "V\\M::x");
    check_outside(&Symbol::Class("V\\Foo".into()), &files, "V\\Foo");
    check_outside(&Symbol::Class("ArrayObject".into()), &files, "ArrayObject");
    check_outside(&Symbol::Function("strlen".into()), &files, "strlen");
    check_outside(&Symbol::GlobalConstant("PHP_EOL".into()), &files, "PHP_EOL");
    check_outside(&method("BackedEnum", "from"), &files, "BackedEnum::from");
}

#[test]
fn ancestors_that_are_not_indexed_are_reported() {
    let files = [(
        "a.php",
        "<?php class A extends Gone { function «run»() {} }",
    )];
    let result = check(&method("A", "run"), "renamed", &files);
    assert_eq!(result.unknown_ancestors, ["Gone"]);
}

#[test]
fn names_in_use_are_refused() {
    let variables = |source: &str| {
        let files = [("a.php", source)];
        check_conflict(&variable(&Marked::new(&files)), "b", &files);
    };
    variables("<?php function f($«a», $b) {}");
    variables("<?php function f($«a») { return fn ($b) => $‹a› + $b; }");
    variables("<?php class A { function __construct(public $«a», $b) {} }");
    variables("<?php class A { public $b; function __construct(public $«a») {} }");

    let members = [(
        "a.php",
        "<?php class P { function a() {} public $a; const A = 1; } class C extends P { function B() {} public $b; const B = 1; }
        class Q { function b() {} } class D extends Q { function a() {} }",
    )];
    check_conflict(&method("P", "a"), "b", &members);
    check_conflict(&method("D", "a"), "b", &members);
    check_conflict(&property("P", "a"), "b", &members);
    check_conflict(&constant("P", "A"), "B", &members);

    let class = Symbol::Class("N\\A".into());
    let declared = ("b.php", "<?php namespace N; class A {}");
    for other in [
        "<?php namespace N; class B {} new A;",
        "<?php use N\\A; use M\\B; new A;",
        "<?php use N\\A; use M\\X as b; new A;",
        "<?php use N\\A; new B;",
        "<?php namespace M; use N\\A; class B {}",
    ] {
        check_conflict(&class, "B", &[("a.php", other), declared]);
    }

    let function = Symbol::Function("N\\a".into());
    let declared = ("b.php", "<?php namespace N; function a() {}");
    check_conflict(
        &function,
        "b",
        &[("a.php", "<?php namespace N; function b() {}"), declared],
    );
    check_conflict(&function, "strlen", &[declared]);
    check_conflict(
        &Symbol::Function("a".into()),
        "b",
        &[
            ("a.php", "<?php function a() {}"),
            ("b.php", "<?php namespace M; function b() {} a();"),
        ],
    );

    let constant = Symbol::GlobalConstant("N\\A".into());
    let declared = ("b.php", "<?php namespace N; const A = 1;");
    check_conflict(&constant, "PHP_EOL", &[declared]);
    for other in [
        "<?php namespace N; const B = 1;",
        "<?php use const N\\A; use const M\\X as B; A;",
        "<?php namespace M; use const N\\A; B;",
    ] {
        check_conflict(&constant, "B", &[("a.php", other), declared]);
    }
    let global = Symbol::GlobalConstant("A".into());
    let user = ("b.php", "<?php namespace M; const B = 1; A;");
    check_conflict(&global, "B", &[("a.php", "<?php const A = 1;"), user]);

    let aliased = "<?php trait T { function a() {} function c() {} } class C { use T { c as b; } }";
    check_conflict(&method("T", "a"), "b", &[("a.php", aliased)]);
}

#[test]
fn an_outdated_index_is_noticed() {
    let marked = Marked::new(&[("a.php", "<?php class A {}")]);
    let result = marked.project(|project| {
        let project = Project {
            read: &|_| Some(b"<?php  class A {}".to_vec()),
            ..*project
        };
        rename(&project, Path::new(FILE), &Symbol::Class("A".into()), "B")
    });
    assert_eq!(result, Err(Refusal::Outdated(FILE.into())));
}

/// サンプルの宣言をすべて変え、解析できることと、もう一度の改名で元に戻ることを確かめる。
#[test]
fn samples_survive_renaming_every_declaration() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut renamed = 0;
    let mut outside = BTreeSet::new();
    for (sample, directories) in SAMPLES {
        let root = fixtures.join(sample);
        let index = index_directory(&root).unwrap();
        let mut sources = BTreeMap::new();
        for directory in directories {
            for path in php_files(&root.join(directory)).unwrap() {
                let source = fs::read_to_string(&path).unwrap();
                sources.insert(path, source);
            }
        }
        let mut names = BTreeSet::new();
        for source in sources.values() {
            let annotations = annotations(source, sample).into_iter();
            names.extend(annotations.filter(|a| a.kind == "decl").map(|a| a.value));
        }
        let cancelled = AtomicBool::new(false);
        let run =
            |index: &Index, sources: &BTreeMap<PathBuf, String>, symbol: &Symbol, name: &str| {
                let project = Project {
                    index,
                    folders: &Folders::new([&root]),
                    read: &|path| match sources.get(path) {
                        Some(source) => Some(source.clone().into_bytes()),
                        None => fs::read(path).ok(),
                    },
                    cancelled: &cancelled,
                };
                rename(&project, Path::new(""), symbol, name)
            };
        for name in names {
            let symbol = parse_symbol(&index, name);
            let new_name = "renamedByTest";
            let result = match run(&index, &sources, &symbol, new_name) {
                Ok(result) => result,
                Err(Refusal::Outside { symbol, .. }) => {
                    outside.insert(format!("{name}: {symbol}"));
                    continue;
                }
                Err(refusal) => panic!("{name}: {refusal:?}"),
            };
            let changed = apply(&sources, &result.edits, new_name);
            let mut changed_index = index.clone();
            for (path, source) in changed.iter().filter(|(path, s)| sources[*path] != **s) {
                let arena = LocalArena::new();
                let program = parse(&arena, source.as_bytes());
                assert!(program.errors.is_empty(), "{name}: {}", path.display());
                changed_index.set(path.clone(), summarize(program));
            }
            let first = &result.edits[0];
            let old = &sources[&first.path][first.range.start as usize..first.range.end as usize];
            let symbol = renamed_symbol(&symbol, new_name, &result.edits);
            let back = run(&changed_index, &changed, &symbol, old).unwrap();
            assert_eq!(apply(&changed, &back.edits, old), sources, "{name}");
            renamed += 1;
        }
    }
    println!("改名 {renamed} 件、断ったもの {outside:#?}");
    // 標準の `Countable` を実装している。
    assert!(outside.contains("App\\Entity\\Book::count: Countable::count"));
}
