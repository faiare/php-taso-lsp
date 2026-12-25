//! 診断のテスト。サンプルのアプリに誤検出がないことと、誤りを書き足したときに出ることを確かめる。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::{env, fs};

use mago_allocator::LocalArena;
use php_taso_lsp::diagnostics::{Kind, diagnose, is_checked, is_complete};
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::locale::Locale;
use php_taso_lsp::parse::parse;
use php_taso_lsp::project::{index_directory, php_files};
use php_taso_lsp::stubs;

static PHP: LazyLock<Index> = LazyLock::new(|| Index::with_php(stubs::summary()));
static LARAVEL: LazyLock<Index> = LazyLock::new(|| sample("laravel"));
static SYMFONY: LazyLock<Index> = LazyLock::new(|| sample("symfony"));

fn root(sample: &str) -> PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    fixtures.join(sample)
}

fn sample(name: &str) -> Index {
    assert!(
        root(name).join("vendor/autoload.php").exists(),
        "先に composer install --working-dir=tests/fixtures/{name} を実行する"
    );
    index_directory(&root(name)).unwrap()
}

fn read(path: &Path) -> Option<Vec<u8>> {
    fs::read(path).ok()
}

/// `source` の誤りの、種類と、その範囲のソース。
fn found(index: &Index, source: &str) -> Vec<(Kind, String)> {
    let arena = LocalArena::new();
    let found = diagnose(
        parse(&arena, source.as_bytes()),
        Path::new("a.php"),
        index,
        &read,
        &|| true,
    );
    let found = found.into_iter().map(|diagnostic| {
        let range = diagnostic.range.start as usize..diagnostic.range.end as usize;
        (diagnostic.message.kind(), source[range].to_owned())
    });
    found.collect()
}

/// `files` を索引に入れて、最初のものを調べる。
#[track_caller]
fn check_in(index: &Index, files: &[(&str, &str)], expected: &[(Kind, &str)]) {
    let mut index = index.clone();
    for (path, source) in files {
        let source = format!("<?php {source}");
        let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
        index.set((*path).into(), summary);
    }
    let source = format!("<?php {}", files[0].1);
    let found = found(&index, &source);
    let found: Vec<_> = found.iter().map(|(k, text)| (*k, text.as_str())).collect();
    assert_eq!(found, expected, "{source}");
}

#[track_caller]
fn check(source: &str, expected: &[(Kind, &str)]) {
    check_in(&PHP, &[("a.php", source)], expected);
}

/// 何も出ない。
#[track_caller]
fn silent(source: &str) {
    check(source, &[]);
}

#[track_caller]
fn message(source: &str, english: &str, japanese: &str) {
    let arena = LocalArena::new();
    let source = format!("<?php {source}");
    let program = parse(&arena, source.as_bytes());
    let mut index = PHP.clone();
    index.set("a.php".into(), summarize(program));
    let found = diagnose(program, Path::new("a.php"), &index, &read, &|| true);
    for (locale, expected) in [(Locale::English, english), (Locale::Japanese, japanese)] {
        let found: Vec<_> = found.iter().map(|d| d.message.text(locale)).collect();
        assert_eq!(found, [expected], "{source}");
    }
}

#[test]
fn only_the_first_syntax_error_is_reported() {
    use Kind::Syntax;
    check("$a = 1", &[(Syntax, "1")]);
    check("$a = 'é' // x\n; $b = 'é' // x\n", &[(Syntax, "'")]);
    check(
        "function f( { } class { $x = new Gone; use Foo;",
        &[(Syntax, "{")],
    );
    message("f(1;", "Expected `)`", "`)` がありません");
    message(
        "class A { function f() {",
        "Unexpected end of file, expected `}`",
        "`}` がないまま、ファイルが終わっています",
    );
    message(
        "$a = 'x",
        "Unterminated string",
        "文字列が閉じられていません",
    );
}

#[test]
fn undefined_names_are_reported() {
    use Kind::{UndefinedClass, UndefinedConstant, UndefinedFunction};
    check(
        "namespace App; use Lib\\Gone; use Lib\\Other as Alias;
        function f(Gone $a): ?Alias { return new Exception(gone(), GONE, \\strlen(''), E_ALL); }
        class A extends Missing implements \\Countable { const X = self::class; }",
        &[
            (UndefinedClass, "Gone"),
            (UndefinedClass, "Alias"),
            (UndefinedClass, "Exception"),
            (UndefinedFunction, "gone"),
            (UndefinedConstant, "GONE"),
            (UndefinedClass, "Missing"),
        ],
    );
    message(
        "new Gone;",
        "Class `Gone` not found",
        "クラス `Gone` が見つかりません",
    );
    message(
        "namespace A; gone();",
        "Function `gone` not found",
        "関数 `gone` が見つかりません",
    );
    message(
        "echo GONE;",
        "Constant `GONE` not found",
        "定数 `GONE` が見つかりません",
    );
}

#[test]
fn names_that_may_exist_are_left_alone() {
    // 使うかどうかを確かめている。
    silent("if (class_exists(Gone::class)) { new Gone; }");
    silent("if (class_exists('Lib\\\\Gone')) { new Lib\\Gone; }");
    silent("$c = 'Gone'; if (class_exists($c)) { new Gone; }");
    silent("if (function_exists('gone')) { gone(); }");
    silent("if (extension_loaded('gone')) { gone(GONE); }");
    silent("defined('GONE') || define('GONE', 1); echo GONE;");
    // 入れていない拡張と、古い版の PHP のもの。
    silent("new Redis; new Swoole\\Coroutine; apcu_fetch('a'); each($a);");
    // 関数の中の宣言は、索引にない。
    silent("function f() { class Inner {} function inner() {} } new Inner; inner();");
    // 属性と docblock は、読まれるまで要らない。
    silent("#[Gone(Lost::X, A::NO, new Other, HERE)] class A { /** @var Gone */ public $a; }");
    // なくても動く所では、パッケージを入れていないだけかもしれない。
    silent("use Lib\\Gone; try {} catch (Gone $e) {} $a instanceof Gone; $a = Gone::class;");
    check(
        "namespace App; try {} catch (Exception $e) {} $a instanceof Closure;",
        &[
            (Kind::UndefinedClass, "Exception"),
            (Kind::UndefinedClass, "Closure"),
        ],
    );
    // 宣言がすべて索引にあると言えない。
    let source = "<?php new Gone; gone(); echo GONE;";
    let arena = LocalArena::new();
    assert_eq!(
        diagnose(
            parse(&arena, source.as_bytes()),
            Path::new("a.php"),
            &PHP,
            &read,
            &|| false
        ),
        []
    );
}

#[test]
fn names_made_in_other_files_are_left_alone() {
    let used = ("a.php", "new Short; echo LATER; new Phar\\Inside;");
    check_in(
        &PHP,
        &[
            used,
            ("b.php", "class Long {} class_alias('Long', 'Short');"),
            ("c.php", "function boot() { define('LATER', 1); }"),
            (
                "d.php",
                "spl_autoload_register(fn ($c) => str_starts_with($c, 'Phar\\\\') && require 'phar://x');",
            ),
        ],
        &[],
    );
    check_in(
        &PHP,
        &[used],
        &[
            (Kind::UndefinedClass, "Short"),
            (Kind::UndefinedConstant, "LATER"),
            (Kind::UndefinedClass, "Inside"),
        ],
    );
}

#[test]
fn undefined_members_are_reported() {
    use Kind::{UndefinedClassConstant, UndefinedMethod, UndefinedProperty};
    check(
        "final class A { const X = 1; public $p; static $s; function f(?B $b) {
            $this->f(null); $this->gone(); $this->p; $this->lost; self::X; self::Y; self::$s; self::$t;
            static::away(); $b?->nope(); $b->f(null);
        } }
        class B extends A { }
        (new DateTime)->gone();
        enum E { case One; } E::One; E::Two; E::cases();",
        &[
            (UndefinedMethod, "gone"),
            (UndefinedProperty, "lost"),
            (UndefinedClassConstant, "Y"),
            (UndefinedProperty, "t"),
            (UndefinedMethod, "away"),
            (UndefinedMethod, "nope"),
            (UndefinedMethod, "gone"),
            (UndefinedClassConstant, "Two"),
        ],
    );
    message(
        "namespace N; class A {} (new A)->gone();",
        "Method `gone` does not exist on `N\\A`",
        "`N\\A` にメソッド `gone` はありません",
    );
    message(
        "class A {} (new A)->gone;",
        "Property `$gone` does not exist on `A`",
        "`A` にプロパティ `$gone` はありません",
    );
    message(
        "class A {} A::GONE;",
        "Constant `GONE` does not exist on `A`",
        "`A` に定数 `GONE` はありません",
    );
}

#[test]
fn members_that_may_exist_are_left_alone() {
    for source in [
        // 宣言のないものを受け取るクラス。
        "class A { function __call($n, $a) {} } (new A)->gone(); A::gone();",
        "class A { static function __callStatic($n, $a) {} } A::gone();",
        "class A { function __get($n) {} } (new A)->gone;",
        "/** @mixin Gone */ class A {} (new A)->gone();",
        "/** @method gone() @property $lost */ class A {} (new A)->gone(); (new A)->lost;",
        "$a = new stdClass; $a->gone; class B extends ArrayObject {} (new B)->gone;",
        "#[AllowDynamicProperties] class A {} (new A)->gone;",
        "class A { function f() { $this->made = 1; return $this->made; } }",
        "class A { function f($k) { $this->$k = 1; return $this->made; } }",
        "class A { function f() { [$this->a, [$this->b]] = g(); $this->a . $this->b; } } function g() {}",
        "class A { function f() { preg_match('/a/', 'a', $this->made); $this->made[0]; } }",
        "(new IteratorIterator(new ArrayIterator))->gone();",
        // 値が、索引にないクラスのものかもしれない。
        "trait T { function f() { $this->gone(); static::GONE; } }",
        "abstract class A { function f() { $this->gone(); } }",
        "function f(Iterator $i, Throwable $t) { $i->gone(); $t->gone(); }",
        "function f(A|B $x) { $x->gone(); } class A {} class B {}",
        // 子クラスにはある。
        "class A { function f() { $this->gone(); } } class B extends A { function gone() {} }",
        "function f(DOMNode $n) { $n->getAttribute('a'); }",
        // 確かめている。
        "class A { function f() { if (method_exists($this, 'gone')) { $this->gone(); } } }",
        "class A {} $a = new A; if (isset($a->gone)) { $a->gone; } $a->lost ?? null; empty($a->no);",
        // クロージャは、別のオブジェクトに結び付けられる。
        "class A { function f() { B::macro('x', function () { $this->gone(); self::gone(); }); } }",
        "class A { function f() { return function () { $this->gone(...); static::gone(...); }; } }",
        // 参照を通して、別の値が入る。
        "class A {} class B { function go() {} } $x = new A; $y = &$x; $y = new B; $x->go();",
        "class A {} class B { function go() {} } $x = new A;
         $f = function () use (&$x) { $x = new B; }; $f(); $x->go();",
        "class A {} class B { function go() {} } $x = new A; swap($x); $x->go();
         function swap(&$x) { $x = new B; }",
        "class A {} class B { function go() {} }
         class C { private $x; function __construct() { $this->x = new A; }
         function set($x) { $this->x = $x; } function f() { $this->x->go(); } }",
        "class A {} class B { function go() {} }
         function f() { static $x = null; $x ??= new A; $x->go(); $x = new B; }
         function g() { global $x; $x = new A; f(); $x->go(); }",
        // 2 周目では、別の型になる。
        "class A {} class B { function go() {} } $x = new A;
         while (true) { $x->go(); foreach ([new B] as $x) {} }",
        "class A {} class B { function go() {} } $x = new A;
         foreach ([1] as $i) { if ($i) { $x->go(); } $x = new B; }",
        // 型の分からないもの。
        "$gone->a(); $gone->b; function f($x) { $x->a(); $x::B; }",
    ] {
        let found = check_kinds(&PHP, source);
        assert_eq!(found, [], "{source}");
    }
}

/// `use` 以外の誤り。
fn check_kinds(index: &Index, source: &str) -> Vec<(Kind, String)> {
    let source = format!("<?php {source}");
    let mut index = index.clone();
    let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
    index.set("a.php".into(), summary);
    let mut found = found(&index, &source);
    found.retain(|(kind, _)| !matches!(kind, Kind::UndefinedClass | Kind::UnusedImport));
    found
}

/// ほかのファイルで代入しているプロパティは、宣言がなくてもある。
#[test]
fn properties_created_in_other_files_are_left_alone() {
    let directory = env::temp_dir().join(format!("taso-created-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("b.php");
    let path = path.to_str().unwrap();
    let used = ("a.php", "function f(A $a) { return $a->made; }");
    for (declared, expected) in [
        ("class A {}", &[(Kind::UndefinedProperty, "made")][..]),
        ("class A {} function g(A $a) { $a->made = 1; }", &[]),
        ("class A { function g($k) { $this->$k = 1; } }", &[]),
    ] {
        fs::write(path, format!("<?php {declared}")).unwrap();
        check_in(&PHP, &[used, (path, declared)], expected);
    }
    fs::remove_dir_all(&directory).unwrap();
}

/// PHPUnit の代役は、元のクラスにないメソッドも持つ。
#[test]
fn test_doubles_are_left_alone() {
    let double =
        "namespace PHPUnit\\Framework\\MockObject; interface MockObject { function method(); }";
    let used = "class A { private Repo $r; function f() { $this->r->method(); $this->r->gone(); } }
        class Repo {}";
    check_in(
        &PHP,
        &[("a.php", used), ("b.php", double)],
        &[(Kind::UndefinedMethod, "gone")],
    );
}

#[test]
fn members_of_classes_with_unknown_parents_are_left_alone() {
    let found = check_kinds(
        &PHP,
        "class A extends Gone {} (new A)->gone(); A::GONE;
         class B {} class C extends B { use Lost; } function f(B $b) { $b->gone(); }",
    );
    assert_eq!(found, []);
}

#[test]
fn unused_imports_are_reported() {
    use Kind::UnusedImport;
    check(
        "namespace A; use B\\Gone; use B\\{One, Two as Deux}; use function B\\f; use const B\\C;
        class X { }",
        &[
            (UnusedImport, "use B\\Gone;"),
            (UnusedImport, "One"),
            (UnusedImport, "Two as Deux"),
            (UnusedImport, "use function B\\f;"),
            (UnusedImport, "use const B\\C;"),
        ],
    );
    // 名前空間ごとに数える。
    check(
        "namespace A { use DateTime; } namespace B { use DateTime; new DateTime; }",
        &[(UnusedImport, "use DateTime;")],
    );
    message(
        "use DateTime;",
        "`DateTime` is not used",
        "`DateTime` は使われていません",
    );
}

#[test]
fn imports_used_anywhere_are_left_alone() {
    silent("namespace A; use DateTime; function f(datetime $a) {}");
    silent("namespace A; use Countable; /** @param Countable&\\Iterator $a */ function f($a) {}");
    silent("namespace A; use Countable; /* @see Countable */");
    silent("namespace A; use Attribute as Route; #[Route] class X {}");
    silent("namespace A; use Gone\\Deep; #[X(Deep\\One::class)] class X {}");
    silent("namespace A; use function strlen; strlen(...); use const E_ALL; echo E_ALL;");
    silent(
        "namespace A; use Countable; class X { use T { T::f as g; } } trait T { function f(Countable $c) {} }",
    );
}

/// 直していないアプリには、誤りがない。
#[test]
fn samples_have_no_errors() {
    for (name, index) in [("laravel", &*LARAVEL), ("symfony", &*SYMFONY)] {
        let root = root(name);
        let mut checked = 0;
        for path in php_files(&root).unwrap() {
            if !is_checked(Some(&root), &path) {
                continue;
            }
            checked += 1;
            let source = fs::read(&path).unwrap();
            let arena = LocalArena::new();
            let found = diagnose(parse(&arena, &source), &path, index, &read, &|| true);
            assert_eq!(found, [], "{path:?}");
        }
        assert!(checked > 20, "{name}: {checked}");
    }
}

/// アプリのクラスを使うコードに誤りを書くと、その所にだけ出る。
#[test]
fn mistakes_in_the_samples_are_found() {
    check_in(
        &LARAVEL,
        &[(
            "app/Tried.php",
            "namespace App; use Illuminate\\Http\\Request; use Illuminate\\Support\\Str;
            use Illuminate\\Support\\Collecton; use Illuminate\\Support\\Facades\\DB;
            use Illuminate\\Http\\JsonResponse; use DB as Alias;
            class Tried { function f(Request $r, Collecton $c) {
                Str::slugg('a'); $r->anything(); DB::table('a')->where('a', 1); Alias::table('b');
                collect([1])->whatever; (new JsonResponse)->gone(); rout('a'); route('a');
            } }",
        )],
        &[
            (Kind::UndefinedClass, "Collecton"),
            (Kind::UndefinedFunction, "rout"),
        ],
    );
    check_in(
        &SYMFONY,
        &[(
            "src/Tried.php",
            "namespace App; use Symfony\\Component\\HttpFoundation\\Request;
            use Symfony\\Component\\HttpFoundation\\Response;
            final class Tried { function f(Request $r): Respons {
                $r->getSesion(); $r->getSession(); return new Response('', Response::HTTP_OKAY);
            } }",
        )],
        &[
            (Kind::UndefinedClass, "Respons"),
            (Kind::UndefinedMethod, "getSesion"),
            (Kind::UndefinedClassConstant, "HTTP_OKAY"),
        ],
    );
}

#[test]
fn templates_and_dependencies_are_not_checked() {
    let root = Path::new("/vendor/app");
    let is_checked = |path: &str| is_checked(Some(root), &root.join(path));
    assert!(is_checked("app/A.php"));
    assert!(!is_checked("vendor/a/b/C.php"));
    assert!(!is_checked("resources/views/a.blade.php"));
    assert!(!is_checked(".phpstorm.meta.php"));
}

#[test]
fn projects_are_complete_only_with_their_dependencies() {
    for name in ["laravel", "symfony"] {
        let root = root(name);
        assert!(is_complete(&root, &root.join("src/A.php")), "{name}");
        // 道具の設定は、その道具の宣言を使う。
        assert!(!is_complete(&root, &root.join(".php-cs-fixer.php")));
    }
    let root = env::temp_dir().join(format!("taso-complete-{}", std::process::id()));
    let vendor = root.join("vendor/one");
    fs::create_dir_all(&vendor).unwrap();
    let is_complete = |composer: &str| {
        fs::write(root.join("composer.json"), composer).unwrap();
        is_complete(&root, &root.join("src/A.php"))
    };
    let installed = r#"{"autoload": {"psr-4": {"A\\": ["src/"]}}}"#;
    assert!(!is_complete(installed), "vendor/autoload.php がない");
    fs::write(root.join("vendor/autoload.php"), "").unwrap();
    assert!(is_complete(installed));
    assert!(is_complete(
        r#"{"autoload": {"psr-4": {"A\\": "src/"}, "exclude-from-classmap": ["/tests/"]}}"#
    ));
    assert!(!is_complete(r#"{"type": "wordpress-plugin"}"#));
    assert!(!is_complete(r#"{"autoload": {"files": ["../lib/a.php"]}}"#));
    assert!(!is_complete("{"));
    std::os::unix::fs::symlink("/", vendor.join("linked")).unwrap();
    assert!(!is_complete(installed), "ほかの場所のパッケージ");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn variables_without_a_value_are_reported() {
    use Kind::UndefinedVariable as Undefined;
    check(
        "function f($a) { echo $a, $b; $c = 1; return \"$c {$d->x}\"; }",
        &[(Undefined, "$b"), (Undefined, "$d")],
    );
    check(
        "class A { public $p; function m() { return fn($x) => $x + $y + $this->p + $p; } }",
        &[(Undefined, "$y"), (Undefined, "$p")],
    );
    check(
        "$g = 1; function f() { $h = 1; return function ($a) use ($i) { return $g + $h + $i; }; }",
        &[(Undefined, "$i"), (Undefined, "$g"), (Undefined, "$h")],
    );
    // 値で渡すと分かっている。
    check(
        "class A { function __construct(int $a) {} function m($a, &$b) {} }
        function f(A $o, $n) { strlen($a); $o->m($b, $c); new A($d); $o->m(b: $e, a: $f); }",
        &[
            (Undefined, "$a"),
            (Undefined, "$b"),
            (Undefined, "$d"),
            (Undefined, "$f"),
        ],
    );
    check(
        "function f() { while (true) { g($a); $b->c = 1; } } function g($x) {}",
        &[(Undefined, "$a"), (Undefined, "$b")],
    );
    message(
        "function f() { return $total; }",
        "Variable `$total` is never assigned a value",
        "変数 `$total` に値を入れている所がありません",
    );
}

#[test]
fn variables_that_may_have_a_value_are_left_alone() {
    // 後ろか、条件の中で入れる。
    silent("function f($a) { if ($a) { $b = 1; } while ($a) { echo $c; $c = 1; } return $b; }");
    silent(
        "function f($l) { [$a, 'k' => [$b]] = $l; list(, $c) = $l; $d[] = 1; $e['x']['y'] = 1;
        foreach ($l as $k => [$v]) {} foreach ($l as &$r) {} $n++; $s .= 'a'; $q ??= 1;
        try {} catch (Exception $x) {} static $t, $u = 1; global $w; $z = &$y;
        return [$a, $b, $c, $d, $e, $k, $v, $r, $n, $s, $q, $x, $t, $u, $w, $y, $z]; }",
    );
    // なくてもよいと分かって読む。
    silent(
        "function f() { if (isset($a, $b['x']) || empty($c)) { echo $a, $b, $c; }
        echo $d ?? 1, @$e; unset($i); }",
    );
    // 参照で渡すか、受け取るものが分からない。
    silent(
        "function f($o) { preg_match('/a/', 'a', $m); $o->x($n); $o($p); echo $m, $n, $p;
        $q = [&$r]; echo $r; exec('a', $out[0]); echo $out; }",
    );
    // 名前の分からない変数ができる。
    silent("function f($l) { extract($l); echo $a; }");
    silent("function f() { include 'a.php'; echo $a; }");
    silent("function f($n) { $$n = 1; echo $a; }");
    silent("function f($s) { eval($s); echo $a; }");
    // 関数の外と、PHP が入れるもの。
    silent("echo $a; $f = fn() => $b; echo $b;");
    silent("class A { function m() { echo $this::class, $_GET['a'], $GLOBALS['b']; } }");
    silent(
        "class A { public int $p { set { $this->p = $value; } } static $s; }
        function f() { return A::$s; }",
    );
    silent("function f() { $g = function () use (&$a) { $a = 1; }; $g(); return $a; }");
    silent("function f() { /** @var int $a */ return $a; }");
}

#[test]
fn calls_without_enough_arguments_are_reported() {
    use Kind::MissingArgument as Missing;
    check(
        "class A { function __construct(int $a) {} function m($a, $b = 1, ...$c) {}
            static function s($a, $b) {} }
        final class B extends A {}
        function f($a, $b) {}
        f(1); f(1, 2); new A; new A(); new B(1); (new B(1))->m(); A::s(1); A::s(b: 1); A::s(b: 1, a: 2);",
        &[
            (Missing, "f"),
            (Missing, "A"),
            (Missing, "A"),
            (Missing, "m"),
            (Missing, "s"),
            (Missing, "s"),
        ],
    );
    message(
        "class A { function m($a, $b) {} } (new A)->m(1);",
        "Missing argument `$b` in call to `A::m`",
        "`A::m` に渡す引数 `$b` がありません",
    );
}

#[test]
fn calls_that_may_have_enough_arguments_are_left_alone() {
    silent("function f($a, $b) {} f(...[1, 2]); f(1, ...[2]); $g = f(...);");
    silent("function f(?int $a = null, ...$b) {} f();");
    // 子クラスは、引数を省けるように変えている。
    silent(
        "class A { function m($a) {} } class B extends A { function m($a = 1) {} }
        function f(A $a) { $a->m(); }",
    );
    // どちらの宣言が使われるか分からない。
    silent("if (PHP_VERSION_ID > 80000) { function f() {} } else { function f($a) {} } f();");
    silent("function f($a) {} function g($a) {} if (function_exists('f')) { g(); }");
    silent("function f($a) {} if (version_compare('1', '2', '>=')) { f(1); } else { f(); }");
}

#[test]
fn arguments_that_are_always_refused_are_reported() {
    use Kind::ArgumentType as Refused;
    check(
        "interface I {} final class A {} class B {} class C extends B {} enum E { case X; }
        function n(int $a, ?string $b = null, int|array ...$c) {}
        function o(B $b, ?I $i = null) {}
        n('a'); n([]); n(1, []); n(1, null, 2, [], new B); n(null); n(new A); n(b: 'x', a: 'y');
        o(1); o(new A); o(new B, new A); o(E::X); o(new C, E::X); o('B');",
        &[
            (Refused, "'a'"),
            (Refused, "[]"),
            (Refused, "[]"),
            (Refused, "new B"),
            (Refused, "null"),
            (Refused, "new A"),
            (Refused, "'y'"),
            (Refused, "1"),
            (Refused, "new A"),
            (Refused, "new A"),
            (Refused, "E::X"),
            (Refused, "E::X"),
            (Refused, "'B'"),
        ],
    );
    // 変数・プロパティ・戻り値・引数を通しても、型宣言と値だけから言える。
    check(
        "class A { private array $p = []; function __construct(private string $s) {}
            private function l(): array { return []; }
            /** @param list<int> $x */
            function m(array $x, string $y): void {
                $v = 'word'; $this->t($v); $this->t($x); $this->t($this->p); $this->t($this->l());
                $this->l2($y); strlen($x); count($y); $this->t($y);
            }
            private function t(int $n): void {} private function l2(array $l): void {} }",
        &[
            (Refused, "$v"),
            (Refused, "$x"),
            (Refused, "$this->p"),
            (Refused, "$this->l()"),
            (Refused, "$y"),
            (Refused, "$x"),
            (Refused, "$y"),
        ],
    );
    message(
        "function f(int $a) {} f([1]);",
        "Parameter `$a` of `f` expects `int`, but `array<int,int>` is given",
        "`f` の引数 `$a` は `int` なので、`array<int,int>` は渡せません",
    );
}

#[test]
fn strict_files_refuse_other_scalars() {
    let code = "function s(string $a) {} function i(int $a) {} function d(float $a) {}
        s(1); i('1'); i(1.5); d(1); s('a'); i(true);";
    silent(code);

    check(
        &format!("declare(strict_types=1); {code}"),
        &[
            (Kind::ArgumentType, "1"),
            (Kind::ArgumentType, "'1'"),
            (Kind::ArgumentType, "1.5"),
            (Kind::ArgumentType, "true"),
        ],
    );
}

#[test]
fn arguments_that_may_be_accepted_are_left_alone() {
    // 変換される値と、一部だけが合う型。
    silent(
        "function i(int $a) {} function s(string $a) {} function f(int|string $x, ?int $y, $z) {
        i('12'); i(' 1.5'); i(true); s(1); i($x); i($y); i($z); s(new Exception); }",
    );
    // docblock は、実際の値と違うことがある。
    silent(
        "/** @return string */ function r() { return g(); } /** @param string $a */
        function f(int $n, $a) { i($a); i(r()); /** @var array $v */ $v = g(); i($v); }
        function i(int $a) {} function g() { return $GLOBALS['x']; }
        /** @param array $a */ function d($a) {} d(1); d('a');
        /** @param string $a */ function m(mixed $a) {} m([]);",
    );
    // 子クラスが、インターフェースも実装しているかもしれない。
    silent("interface I {} class A {} function f(I $i) {} function g(A $a) { f($a); }");
    // 祖先が分からない。
    check(
        "class A extends Gone\\B {} class C {} function f(C $c) {} f(new A);",
        &[(Kind::UndefinedClass, "B")],
    );
    // ループの前の回と、参照で入れた値。
    silent(
        "function i(int $a) {} function f(array $l) { $n = null;
        foreach ($l as $x) { if ($n !== null) { i($n); } $n = 1; }
        $r = 'a'; g($r); i($r); $h = null; $c = function () use (&$h) { $h = 1; }; $c(); i($h);
        $k = []; foreach ($l as $x) { $k[] = 'a'; } i($k[0]); }
        function g(&$a) { $a = 1; }",
    );
    // `$this` は、クロージャを結び付けた先のもの。
    silent(
        "class A { function m() { return function () { f($this); }; } } class B {} function f(B $b) {}",
    );
    // 子クラスは、ほかの型も受け取れる。
    silent(
        "class A { function m(int $a) {} } class B extends A { function m(int|array $a) {} }
        function f(A $a) { $a->m([]); }",
    );
    silent(
        "interface I { function m(int $a); } class A implements I { function m($b) {} }
        function f(I $i) { $i->m([]); }",
    );
    // 標準の関数は、null を警告だけで受け取る。`strtr` は、配列も受け取る。
    silent("strlen(null); strtr('a', ['a' => 'b']); random_int(PHP_INT_MIN, 0);");
    silent("function f(?parent $a = null) {} f(new Exception);");
}

/// 子クラスで上書きしても、同じ誤りになるなら知らせる。
#[test]
fn overrides_that_refuse_too_are_reported() {
    check(
        "interface I { function m(int $a, $b); }
        class A implements I { function m(?int $a, $b, $c = 1) {} }
        abstract class B implements I { function m(int|string $a, $b) {} }
        function f(I $i) { $i->m([], 1); $i->m(1); $i->m('x', 1); }",
        &[(Kind::ArgumentType, "[]"), (Kind::MissingArgument, "m")],
    );
    silent(
        "interface I { function m($a); } class A implements I { function m($a = 1) {} }
        function f(I $i) { $i->m(); }",
    );
}

#[test]
fn values_that_the_return_type_always_refuses_are_reported() {
    use Kind::ReturnType as Refused;
    check(
        "class A { function a(): int { return []; } function b(): ?string { return null; }
            function c(): static { return $this; } function d(): self { return new B; }
            function e(int $x): string { if ($x) { return $x; } return null; } }
        class B {}
        function f(): array { $v = 1; return $v; }
        function g(): int { $f = function (): array { return []; }; return $f; }",
        &[
            (Refused, "[]"),
            (Refused, "new B"),
            (Refused, "null"),
            (Refused, "$v"),
            (Refused, "$f"),
        ],
    );
    check(
        "$f = function (): int { return []; }; $g = fn (): int => [1]; $h = fn (): ?int => null;
        class A { function a() { return fn (): static => $this; } function b() { return fn (): self => new B; } }
        class B {}
        trait T { function c() { return fn (): self => $this; } }
        function g(): int { $f = function () { return []; }; return 1; }
        $i = function (): iterable { yield 1; }; $j = fn (): void => g();",
        &[(Refused, "[]"), (Refused, "[1]"), (Refused, "new B")],
    );
    message(
        "function f(): int { return []; }",
        "The return type is `int`, but `array` is returned",
        "戻り値の型は `int` なので、`array` は返せません",
    );
    silent(
        "/** @return int */ function a() { return []; }
        function b(): iterable { yield 1; return 2; }
        function c(): Generator { yield 1; return 'a'; }
        function d(): int { /** @var string $x */ $x = g(); return $x; }
        function e(array $l): int { $n = null; foreach ($l as $i) { if ($n) { return $n; } $n = 1; } return 1; }
        function g() { return $GLOBALS['a']; }
        trait T { function t(): self { return new X; } } class X {}
        interface I {} class C {} function h(C $c): I { return $c; }
        function i(): string { return 1; }",
    );
}

#[test]
fn named_arguments_that_are_not_declared_are_reported() {
    check(
        "function f(int $a, $b = 1) {} class A { function m($x) {} } class B extends A { function m($y) {} }
        final class C { function __construct(public int $id) {} }
        function g(A $a) { $a->m(z: 1, x: 1); $a->m(x: 1, y: 2); }
        f(a: 1, c: 2); new C(id: 1, name: 'a');",
        &[
            (Kind::UnknownArgument, "z"),
            (Kind::UnknownArgument, "c"),
            (Kind::UnknownArgument, "name"),
        ],
    );
    silent("function f(...$all) {} f(a: 1);");
}

#[test]
fn calls_to_php_itself_without_enough_arguments_are_reported() {
    check(
        "str_replace('a'); (new DateTime)->modify(); mt_rand(); strtr('a', []); get_class();
        implode(['a']); array_walk($argv, 'trim'); new DateTimeZone;",
        &[
            (Kind::MissingArgument, "str_replace"),
            (Kind::MissingArgument, "modify"),
            (Kind::MissingArgument, "DateTimeZone"),
        ],
    );
}

#[test]
fn members_absent_from_a_new_object_are_reported() {
    let code = "class Mine extends DateTime { function __call($a, $b) {} }
        (new DateTime)->nothing(); function f(DateTime $d) { $d->nothing(); }";
    check(code, &[(Kind::UndefinedMethod, "nothing")]);
}

#[test]
fn doubles_are_left_alone_without_phpunit() {
    silent("class A {} function f(A $a) { $a->expects(1)->method('b'); }");
}

#[test]
fn files_running_in_an_archive_use_its_other_classes() {
    let loader =
        "spl_autoload_register(fn ($c) => str_starts_with($c, 'Phar\\\\') && require 'phar://x');";
    check_in(
        &PHP,
        &[
            ("a.php", "new Phar\\Inside; new Bundled\\Node;"),
            ("b.php", loader),
        ],
        &[],
    );
    check_in(
        &PHP,
        &[("a.php", "new Bundled\\Node;"), ("b.php", loader)],
        &[(Kind::UndefinedClass, "Node")],
    );
}
