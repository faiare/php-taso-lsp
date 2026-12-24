//! 参照の検索のテスト。改名は `rename`。
//!
//! ソースの印: `«名前»` は宣言、`‹名前›` は確かな参照、`{?名前?}` は分からないもの。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use annotations::{Annotation, SAMPLES, annotations};
use marked::{Marked, variable};
use php_taso_lsp::folders::Folders;
use php_taso_lsp::infer::Symbol;
use php_taso_lsp::parse::TextRange;
use php_taso_lsp::project::{index_directory, php_files};
use php_taso_lsp::references::{Location, Project, References, Stopped, find};
use symbol::{constant, method, parse_symbol, property};

#[path = "../annotations/mod.rs"]
mod annotations;
mod marked;
mod moved;
mod rename;
#[path = "../annotations/symbol.rs"]
mod symbol;

#[track_caller]
fn check(symbol: &Symbol, files: &[(&str, &str)]) {
    let marked = Marked::new(files);
    let found = marked
        .project(|project| find(project, Path::new("/p/a.php"), symbol))
        .unwrap();
    assert_eq!(
        marked.show(&found),
        marked.show(&marked.expected),
        "{symbol}"
    );
}

/// `a.php` だけのプロジェクトで、`«»` の変数を探す。
#[track_caller]
fn check_variable(source: &str) {
    let source = format!("<?php {source}");
    let files = [("a.php", &*source)];
    check(&variable(&Marked::new(&files)), &files);
}

#[test]
fn variables_belong_to_their_function() {
    check_variable(
        "function f($«a») { ‹$a›; } function g($a) { $a; } $a;"
            .replace("‹$a›", "$‹a›")
            .as_str(),
    );
    check_variable(
        "$«a» = 1; function f() { $a = 2; } class A { public $a; function m($a) { $this->a = $a; self::$a; } } $‹a›;",
    );
    check_variable(
        "function f($«a») { [$‹a›, $b] = $‹a›; foreach ($‹a› as $‹a›) {} unset($‹a›); static $x = 1; }",
    );
    check_variable("function f($«a») { return new class { function m() { return $a; } }; }");
}

#[test]
fn variables_not_evaluated_are_found() {
    check_variable("function f($«a») { yield $‹a›; $x = $y->m(...)($‹a›); $‹a›->{$‹a›}; $$‹a›; }");
    check_variable("function f($«a») { \"$‹a› {$‹a›[0]} ${‹a›} ${‹a›[0]} $a2\"; `$‹a›`; }");
    check_variable(
        "function f($«a») { try {} catch (E $‹a›) { $‹a›::x; new $‹a›; } match (true) { default => $‹a› }; }",
    );
    check_variable("function f($«a») { echo <<<X\n $‹a› {$‹a›->b}\nX; }");
}

#[test]
fn closures_share_only_what_they_use() {
    check_variable(
        "$«a» = 1; $f = function ($b) use ($‹a›) { $‹a›; return function () use (&$‹a›) { $‹a› = 1; }; };",
    );
    check_variable("$«a» = 1; $f = function () { $a = 2; }; $f = function ($a) { $a; };");
    check_variable("$«a» = 1; $f = fn ($b) => fn () => $‹a› + $b; $f = fn ($a) => fn () => $a;");
    // 宣言が内側にあっても、外側とつながる。
    check_variable(
        "$f = function () use (&$‹a›) { $«a» = 1; }; $‹a›;"
            .replace("$«a» = 1; }; $‹a›", "$‹a› = 1; }; $«a»")
            .as_str(),
    );
    check_variable("$«a» = 1; function f() { global $‹a›; $‹a›++; } function g() { $a; }");
}

#[test]
fn names_of_variables_in_text_are_uncertain() {
    check_variable(
        "/** @param int ${?a?} the $ab */ function f($«a») { return compact('{?a?}', ['b', '{?a?}'], 'ab'); } /** $a */ function g($a) {}",
    );
    check_variable("function f($«a») { /** @var int ${?a?} */ $‹a› = 1; }");
}

#[test]
fn named_arguments_follow_the_parameter() {
    check(
        &variable(&Marked::new(&[(
            "a.php",
            "<?php class A { function m(int $«a») {} }",
        )])),
        &[
            ("a.php", "<?php class A { function m(int $«a») {} }"),
            (
                "b.php",
                "<?php (new A)->m(‹a›: 1); f(a: 1); $x->m({?a?}: 1); (new A)->n(a: 1); new A(a: 1);",
            ),
        ],
    );
    check(
        &property("P", "a"),
        &[(
            "a.php",
            "<?php class P { function __construct(public $«a») {} function f() { $this->‹a›; } }
            class C extends P {} class D extends P { function __construct($a) { parent::__construct(‹a›: $a); } }
            new P(‹a›: 1); new C(‹a›: 1); new D(a: 1); new $x({?a?}: 1); new class(‹a›: 1) extends P {};
            #[P(‹a›: 1)] class E {}",
        )],
    );
}

#[test]
fn methods_are_told_apart_by_their_owner() {
    check(
        &method("A", "run"),
        &[
            (
                "a.php",
                "<?php class A { function «run»() { $this->‹run›(); self::‹RUN›(); } }
                class B { function run() { $this->run(); } } class C extends A {} class D extends A { function run() { parent::‹run›(); } }",
            ),
            (
                "b.php",
                "<?php function f(A $a, ?A $n, A|C $both, A|B $either, $x, D $d) {
                    $a->‹run›(); $n?->‹run›(); $both->‹run›(); $either->{?run?}(); $x->{?run?}(); $d->run();
                    (new C)->‹run›(); A::‹run›(...); $x->{?run?}(...); yield $x->{?run?}(); run(); $a->run2();
                }",
            ),
        ],
    );
}

#[test]
fn owners_that_cannot_be_ruled_out_are_uncertain() {
    check(
        &method("Child", "run"),
        &[(
            "a.php",
            "<?php class Base { function go() { $this->{?run?}(); } } class Child extends Base { function «run»() {} }
            class Forwards { function __call($n, $a) {} } class Lost extends Unknown {} class Other {}
            function f(Base $a, Forwards $b, Lost $c, Other $d, Child $e, Gone $f) {
                $a->{?run?}(); $b->{?run?}(); $c->{?run?}(); $d->run(); $e->{?run?}; $d->run; $f->{?run?}();
                [Child::class, '{?run?}']; 'Child::{?run?}'; 'Child@{?run?}'; 'Other::run'; 'run it';
            }",
        )],
    );
}

#[test]
fn classes_of_imported_types_are_found() {
    let files = [
        ("a.php", "<?php /** @phpstan-type Row int */ class «A» {}"),
        (
            "b.php",
            "<?php /** @phpstan-import-type Row from ‹A› as Line */ class B {}",
        ),
    ];
    check(&Symbol::Class("A".into()), &files);
}

#[test]
fn members_only_in_docblocks_are_uncertain() {
    let files = [
        (
            "a.php",
            "<?php class A { public $x; function «go»() {} } (new A)->‹go›();",
        ),
        (
            "b.php",
            "<?php /** @method static void {?go?}() */ class Facade {} Facade::{?go?}();",
        ),
        (
            "c.php",
            "<?php class Other { function go() {} } (new Other)->go();",
        ),
    ];
    check(&method("A", "go"), &files);
}

#[test]
fn properties_and_constants_are_found() {
    check(
        &property("A", "x"),
        &[(
            "a.php",
            "<?php class A { public static $y, $«x» = 1; function x($x) { self::$‹x›; static::$‹x› = $x; $this->‹x›; $this->x(); A::x; $this->X; } }
            \"{$u->{?x?}} $v->{?x?}\"; A::$‹x›['x']; ['x' => 1];",
        )],
    );
    check(
        &constant("E", "One"),
        &[(
            "a.php",
            "<?php enum E { case «One»; case Two; const Main = self::‹One›; function f() { return match ($this) { E::‹One› => 1, self::Two => 'One' }; } }
            #[X(E::‹One›)] function f(E $e = E::‹One›) { $e::‹One›; F::One; $u::{?One?}; E::ONE; 'E::{?One?}'; }
            class F { const One = 1; }",
        )],
    );
}

#[test]
fn classes_are_found_wherever_they_are_written() {
    check(
        &Symbol::Class("N\\Foo".into()),
        &[
            (
                "a.php",
                "<?php namespace N; /** A foo */ final class «Foo» { function f(): ?‹Foo› { return new self; } }",
            ),
            (
                "b.php",
                "<?php namespace M; use N\\‹Foo›; use N\\{‹Foo› as Bar, Other}; use N;
                /** @param ‹Foo›[] $a a foo {?Foo?} @see \\N\\‹Foo› \\M\\Foo */
                #[‹Foo›] class C extends ‹Foo› implements \\N\\‹Foo› { use N\\‹Foo›; }
                ‹Bar›::X; ‹Foo›::class; $x instanceof ‹foo›; try {} catch (‹Foo› $e) {} Foo(); Foo; $x->Foo;
                'N\\{?Foo?}'; \"N\\\\{?Foo?}\"; '\\\\N\\\\{?Foo?}'; 'N\\{?Foo?}::bar'; 'Foo';",
            ),
            ("c.php", "<?php namespace M; new Foo; new \\Foo; new namespace\\Foo;"),
        ],
    );
}

#[test]
fn classes_written_in_docblocks_are_found() {
    let other = "<?php namespace M; use N\\‹Foo›; use N\\‹Foo› as Bar; use N\\Other;
        /**
         * @template T of ‹Foo›
         * @template Foo2
         * @extends Base<int, ‹Foo›>
         * @method ‹Foo› make(‹Foo›|null $a, Other $b)
         * @property-read array{a: ‹Foo›, b?: list<‹Bar›>} $all
         * @mixin ‹Foo›
         * @phpstan-type Alias callable(‹Foo›): ?‹Foo›
         */
        class C {
            /** @var \\N\\‹Foo›::A|Foo2 {@see ‹Foo›::run()} {@link ‹Foo›} */
            public $a;
            /** @param class-string<‹Foo›> $a @return ($a is ‹Foo› ? ‹Foo› : int) @throws ‹Foo› {?Foo?} */
            function f($a) { /** @var ‹Foo› $x */ $x = 1; }
            /** @see Foo.php @see https://Foo @see Food foo */
            public $b;
        }";
    check(
        &Symbol::Class("N\\Foo".into()),
        &[
            ("a.php", "<?php namespace N; class «Foo» {}"),
            (
                "b.php",
                &other
                    .replace("@see Foo.php", "@see {?Foo?}.php")
                    .replace("https://Foo", "https://{?Foo?}"),
            ),
            // 型引数と、ほかの名前空間のクラス。
            (
                "c.php",
                "<?php namespace N; /** @template Bar */ class D { /** @return Bar */ function f() {} }",
            ),
            (
                "d.php",
                "<?php namespace M; /** @see Foo @var N\\Foo */ class E {}",
            ),
        ],
    );
}

#[test]
fn members_written_in_docblocks_are_found() {
    check(
        &method("A", "run"),
        &[
            (
                "a.php",
                "<?php /** @see self::‹run›() @see {?run?}() run() */ class A { function «run»() {} /** @see static::‹run› @see run2() */ function a() {} }",
            ),
            (
                "b.php",
                "<?php /** @method A ‹run›() @see parent::‹run›() */ class B extends A {}
                /** @see A::‹run›() @see B::‹run› @see A::$run Other::run() */ class Other { function run() {} /** @see run() */ public $x; }
                /** @method A {?run?}() */ class Facade {}
                /** @see Unknown::{?run?}() calls A::{?run?}() to run @see Both::run */ class X {}
                class Both extends Other { const run = 1; }",
            ),
        ],
    );
    check(
        &property("A", "x"),
        &[(
            "a.php",
            "<?php class A { public $«x»; /** @see A::$‹x› A::{?x?} */ function x() {} }
            /** @property int $‹x› @property-read int $y */ class B extends A {} /** @property A $x */ class C { public $x; }",
        )],
    );
    check(
        &constant("A", "ONE"),
        &[(
            "a.php",
            "<?php class A { const «ONE» = 1; /** @var self::‹ONE›|A::ONE_*|B::ONE $a @see A::‹ONE› */ public $a; } class B { const ONE = 1; }",
        )],
    );
    check(
        &Symbol::Function("N\\foo".into()),
        &[(
            "a.php",
            "<?php namespace N; function «foo»() {} /** @see {?foo?}() @see \\N\\{?foo?}() @see \\foo() */ class A {}",
        )],
    );
}

#[test]
fn functions_are_found_through_imports() {
    check(
        &Symbol::Function("N\\foo".into()),
        &[
            ("a.php", "<?php namespace N; function «foo»() {} ‹foo›(); \\foo(); ‹Foo›(...); $x->foo(); new Foo;"),
            ("b.php", "<?php use function N\\‹foo›; use function N\\{‹foo› as bar}; ‹foo›(); ‹bar›(); '{?N\\foo?}';".replace("{?N\\foo?}", "N\\{?foo?}").as_str()),
            ("c.php", "<?php namespace M; function foo() {} foo(); \\N\\‹foo›();"),
        ],
    );
}

#[test]
fn global_constants_are_found_through_imports_and_the_fallback() {
    check(
        &Symbol::GlobalConstant("N\\X".into()),
        &[
            (
                "a.php",
                "<?php namespace N; const «X» = 1, Y = ‹X›; function f($a = ‹X›) { yield ‹X›; x; X(); new X; $a->X; A::X; \\X; }
                #[A(‹X›)] class A { const X = ‹X›; }",
            ),
            (
                "b.php",
                "<?php namespace M; use const N\\‹X›; use const N\\{‹X› as Z}; use function N\\X; use N;
                ‹X›; ‹Z›; z; N\\‹X›; \\n\\‹X›; namespace\\X; defined('N\\{?X?}'); 'X';",
            ),
            ("c.php", "<?php X; const X = 2;"),
        ],
    );
    // 名前空間の中に宣言がなければ、外のものを使う。
    check(
        &Symbol::GlobalConstant("X".into()),
        &[
            (
                "a.php",
                "<?php if (!defined('{?X?}')) { define('«X»', 1); } ‹X›; constant('\\\\{?X?}'); 'x'; 'X::a';",
            ),
            (
                "b.php",
                "<?php namespace M; ‹X›; \\‹X›; namespace\\X; M\\X;",
            ),
            ("c.php", "<?php namespace N; const X = 1; X; \\‹X›;"),
        ],
    );
    check(
        &Symbol::GlobalConstant("N\\X".into()),
        &[(
            "a.php",
            "<?php namespace M; define('N\\\\«X»', 1); define(\"\\\\n\\\\«X»\", 1); \\N\\‹X›; X;",
        )],
    );
}

#[test]
fn traits_and_anonymous_classes_are_followed() {
    check(
        &method("T", "run"),
        &[(
            "a.php",
            "<?php trait T { function «run»() {} } trait U { function run() {} }
            class A { use T, U { T::‹run› insteadof U; U::run as other; } function f() { $this->‹run›(); } }
            class B { use T { ‹run› as protected {?mine?}; } }
            $a = new class { use T; function f() { $this->‹run›(); } }; $b = new class { function run() { $this->run(); } };",
        )],
    );
    // 無名クラスの宣言は、参照ではない。
    check(
        &method("I", "run"),
        &[(
            "a.php",
            "<?php interface I { function «run»(); } new class implements I { function run() {} };",
        )],
    );
}

#[test]
fn files_outside_the_project_are_read_only_for_their_symbols() {
    let files = [
        (
            "a.php",
            "<?php class A extends V { function mine() {} } (new A)->‹run›();",
        ),
        (
            "vendor/v.php",
            "<?php class V { function «run»() { $this->‹run›(); $x->{?run?}(); $x->mine(); } }",
        ),
    ];
    check(&method("V", "run"), &files);
    check(
        &method("A", "mine"),
        &[
            ("a.php", "<?php class A extends V { function «mine»() {} }"),
            (
                "vendor/v.php",
                "<?php class V { function run() { $x->mine(); } }",
            ),
        ],
    );
}

#[test]
fn a_search_can_be_stopped() {
    let marked = Marked::new(&[("a.php", "<?php class A {}")]);
    let symbol = Symbol::Class("A".into());
    let cancelled = AtomicBool::new(true);
    let result = marked.project(|project| {
        let project = Project {
            cancelled: &cancelled,
            ..*project
        };
        find(&project, Path::new("/p/a.php"), &symbol)
    });
    assert_eq!(result, Err(Stopped::Cancelled));

    let result = marked.project(|project| {
        let project = Project {
            read: &|_| None,
            ..*project
        };
        find(&project, Path::new("/p/a.php"), &symbol)
    });
    assert_eq!(result, Err(Stopped::Unreadable("/p/a.php".into())));
}

/// `as` で付けた別名で使ったものも、漏らさない。
#[test]
fn aliases_of_trait_methods_are_followed() {
    check(
        &method("T", "run"),
        &[
            (
                "a.php",
                "<?php trait T { function «run»() {} } class A { use T { ‹run› as {?go?}; } }",
            ),
            (
                "b.php",
                "<?php class Other { function go() {} } (new A)->‹go›(); (new Other)->go(); $x->{?go?}();",
            ),
        ],
    );
    // 別のメソッドに付けた名前。`I` の宣言は上書きしている。
    let files = |t: &'static str, i: &'static str| {
        let calls = "class Other { use T { go as run; } }
            function f(C $c, Other $o) { $c->run(); $o->run(); $c->go(); }";
        let calls = match i {
            "run" => calls.to_owned(),
            _ => calls
                .replace("as run", "as {?run?}")
                .replace("$c->run", "$c->{?run?}"),
        };
        format!(
            "<?php trait T {{ function {t}() {{}} function go() {{}} }} interface I {{ function {i}(); }}
            class C implements I {{ use T {{ go as {{?run?}}; }} }} {calls}"
        )
    };
    check(&method("I", "run"), &[("a.php", &files("run", "«run»"))]);
}

/// docblock の中の参照の正解。コメントには注釈を付けられないので、ここに並べる。
const DOCBLOCKS: [(&str, &str, &str); 5] = [
    ("app/Models/Post.php:34", "Comment", "App\\Models\\Comment"),
    (
        "src/Repository/BookRepository.php:11",
        "Book>",
        "App\\Entity\\Book",
    ),
    (
        "src/Repository/BookRepository.php:21",
        "Book",
        "App\\Entity\\Book",
    ),
    ("src/Security/BookVoter.php:12", "Book", "App\\Entity\\Book"),
    ("src/Service/Catalog.php:65", "Book", "App\\Entity\\Book"),
];

/// サンプルの 1 つの記号の正解。
#[derive(Default)]
struct Expected {
    declarations: BTreeSet<Location>,
    references: BTreeSet<Location>,
    maybe: BTreeSet<Location>,
    /// `references` のうち、フレームワークの知識が要るものの数。
    framework: usize,
}

/// サンプルに書いた正解と、漏れも余分もないこと。
///
/// 正解のうち、確かな参照と答えられないものは、分からないものに入っていること。
#[test]
fn samples() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut problems = Vec::new();
    for (sample, directories) in SAMPLES {
        let root = fixtures.join(sample);
        let index = index_directory(&root).unwrap();
        let mut sources = HashMap::new();
        for directory in directories {
            for path in php_files(&root.join(directory)).unwrap() {
                let source = fs::read_to_string(&path).unwrap();
                sources.insert(path, source);
            }
        }
        let mut symbols: BTreeMap<String, Expected> = BTreeMap::new();
        for (at, name, symbol) in DOCBLOCKS {
            let (file, line) = at.split_once(':').unwrap();
            let path = root.join(file);
            let Some(source) = sources.get(&path) else {
                continue;
            };
            let line: usize = line.parse().unwrap();
            let before: usize = source
                .split_inclusive('\n')
                .take(line - 1)
                .map(str::len)
                .sum();
            let text = source[before..].lines().next().unwrap();
            let start = before + text.find(name).unwrap_or_else(|| panic!("{at}"));
            let expected = symbols.entry(symbol.to_owned()).or_default();
            expected.references.insert(locate(&path, source, start));
        }
        let mut variables: Vec<(PathBuf, usize, usize, BTreeSet<Location>)> = Vec::new();
        let mut elsewhere: BTreeSet<Location> = BTreeSet::new();
        for (path, source) in &sources {
            let annotations = annotations(source, sample);
            let place = |annotation: &Annotation| locate(path, source, annotation.start);
            for annotation in &annotations {
                let of = |value: &str| value.to_owned();
                match annotation.kind {
                    "decl" => {
                        let expected = symbols.entry(of(annotation.value)).or_default();
                        expected.declarations.insert(place(annotation));
                    }
                    "def" if !annotation.value.starts_with('@') => {
                        let expected = symbols.entry(of(annotation.value)).or_default();
                        expected.references.insert(place(annotation));
                        expected.framework += usize::from(annotation.framework);
                    }
                    "maybe" => {
                        let expected = symbols.entry(of(annotation.value)).or_default();
                        expected.maybe.insert(place(annotation));
                    }
                    "none" => {
                        elsewhere.insert(place(annotation));
                    }
                    "mark" if source[annotation.start..].starts_with('$') => {
                        let mark = format!("@{}", annotation.value);
                        let uses = annotations
                            .iter()
                            .filter(|a| a.kind == "def" && a.value == mark)
                            .filter(|a| source[a.start..].starts_with('$'));
                        let uses = uses.map(place).collect();
                        variables.push((path.clone(), annotation.line, annotation.start, uses));
                    }
                    _ => {}
                }
            }
        }

        let cancelled = AtomicBool::new(false);
        let project = Project {
            index: &index,
            folders: &Folders::new([&root]),
            read: &|path| fs::read(path).ok(),
            cancelled: &cancelled,
        };
        let show = |location: &Location| {
            let source = &sources[&location.path];
            let line = source[..location.range.start as usize]
                .matches('\n')
                .count()
                + 1;
            let file = location.path.strip_prefix(&root).unwrap().display();
            let text = &source[location.range.start as usize..location.range.end as usize];
            format!("{file}:{line} {text}")
        };
        let (mut certain, mut framework, mut total) = (0, 0, 0);
        for (name, expected) in &symbols {
            // `decl` のある記号だけが、すべての参照に注釈を付けてある。
            if expected.declarations.is_empty() {
                continue;
            }
            let found = find(&project, Path::new(""), &parse_symbol(&index, name)).unwrap();
            let maybe: BTreeSet<Location> = found.maybe.into_iter().collect();
            let references: BTreeSet<Location> = found.references.into_iter().collect();
            certain += references.len();
            framework += expected.framework;
            total += expected.references.len();
            if BTreeSet::from_iter(found.declarations) != expected.declarations {
                problems.push(format!("{name}: 宣言が違う"));
            }
            for extra in references.difference(&expected.references) {
                problems.push(format!("{name}: 余分 {}", show(extra)));
            }
            let unsure = expected.references.difference(&references);
            for lost in unsure.chain(&expected.maybe).filter(|l| !maybe.contains(l)) {
                problems.push(format!("{name}: 漏れ {}", show(lost)));
            }
        }
        println!(
            "{sample}: 確かな参照 {certain} / {total}（フレームワークの知識が要るものは {framework}）"
        );

        for (path, line, start, expected) in variables {
            let source = &sources[&path];
            let declared = locate(&path, source, start).range;
            let found: References = find(&project, &path, &Symbol::Variable(declared)).unwrap();
            let references = BTreeSet::from_iter(found.references);
            let name = &source[declared.start as usize..declared.end as usize];
            for lost in expected.difference(&references) {
                problems.push(format!("{line} 行の ${name}: 漏れ {}", show(lost)));
            }
            // 変数は、すべての場所に注釈を付けてあるとは限らない。別の記号と書いてあれば余分。
            let others = symbols.values().flat_map(|e| e.references.iter());
            let others: BTreeSet<&Location> = others.collect();
            let named = |l: &Location| {
                let source = &sources[&l.path];
                source[l.range.end as usize..].starts_with(':')
            };
            let wrong = |l: &&Location| others.contains(l) || elsewhere.contains(l) && !named(l);
            for extra in references.iter().filter(wrong) {
                problems.push(format!("{line} 行の ${name}: 余分 {}", show(extra)));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// `start` から始まる名前の場所。`$` は除く。
fn locate(path: &Path, source: &str, start: usize) -> Location {
    let start = start + usize::from(source[start..].starts_with('$'));
    let rest = &source[start..];
    let length = rest.find(|c: char| !c.is_alphanumeric() && c != '_');
    Location {
        path: path.to_owned(),
        range: TextRange::at(start, length.unwrap_or(rest.len())),
    }
}

/// 名前として読まれると言える文字列だけを、分からないものとして答えること。
#[test]
fn strings_are_names_only_where_php_reads_them() {
    let files = [(
        "a.php",
        r"<?php namespace App; class A { function «run»() {} } class B { function run() {} }
        function f(A $a, B $b, $x) {
            [$a, '{?run?}']; [$b, 'run']; [$x, '{?run?}']; [A::class, '{?run?}']; [B::class, 'run'];
            ['App\A', '{?run?}']; ['walk', 'run']; ['run' => 'run']; $x['run']; trans('run');
            'App\A::{?run?}'; 'A@{?run?}'; 'App\B@run'; 'Other@run';
            method_exists($a, '{?run?}'); method_exists($b, 'run'); property_exists($a, 'run');
            new \ReflectionMethod(A::class, '{?run?}'); new \ReflectionProperty(A::class, 'run');
        }",
    )];
    check(&method(r"App\A", "run"), &files);
}

#[test]
fn functions_are_named_in_strings_only_as_callables() {
    check(
        &Symbol::Function("go".into()),
        &[(
            "a.php",
            "<?php function «go»() {} array_map('{?go?}', []); function_exists('{?go?}'); ['go' => 'go']; strlen('go');",
        )],
    );
}
