//! ファイルのアウトラインと、索引からの宣言の検索。

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use mago_allocator::LocalArena;
use php_taso_lsp::folders::Folders;
use php_taso_lsp::index::Index;
use php_taso_lsp::parse::{Syntax, TextRange};
use php_taso_lsp::project::{index_directory, summarize_source};
use php_taso_lsp::references::{Project, Stopped};
use php_taso_lsp::symbols::outline::{Item, outline};
use php_taso_lsp::symbols::search::{locate, select};
use rayon::prelude::*;

fn text(source: &str, range: TextRange) -> &str {
    &source[range.start as usize..range.end as usize]
}

/// 1 行に 1 つずつの、種類・名前・範囲の始めと終わりの文字。
fn describe(source: &str, items: &[Item], depth: usize, written: &mut String) {
    for item in items {
        let whole = text(source, item.range);
        assert!(item.range.start <= item.name_range.start && item.name_range.end <= item.range.end);
        assert!(text(source, item.name_range).ends_with(item.name.rsplit('\\').next().unwrap()));
        assert_eq!(whole.trim(), whole, "{}", item.name);
        let short = |mut characters: Vec<char>| {
            characters.retain(|c| *c != '\n');
            characters.into_iter().collect::<String>()
        };
        let start = short(whole.chars().take(9).collect());
        let end = short(
            whole
                .chars()
                .skip(whole.chars().count().saturating_sub(5))
                .collect(),
        );
        let indent = "  ".repeat(depth);
        writeln!(
            written,
            "{indent}{:?} {} [{start}…{end}]",
            item.kind, item.name
        )
        .unwrap();
        describe(source, &item.children, depth + 1, written);
    }
}

fn outlined_in(path: &str, source: &str) -> String {
    let arena = LocalArena::new();
    let items = outline(Syntax::of(Path::new(path)).parse(&arena, source.as_bytes()));
    let mut written = String::new();
    describe(source, &items, 0, &mut written);
    written
}

fn outlined(source: &str) -> String {
    outlined_in("/a.php", source)
}

#[test]
fn every_kind_of_declaration_is_nested_as_written() {
    let source = "<?php
namespace App\\Models;

use A;
/** Doc. */
#[A]
final class Post extends B
{
    use T;
    /** c */
    public const A = 1, B = 2;
    #[X] const int C = 3;
    private ?string $title = null, $body;
    public string $hook { get => 'a'; }
    public function __construct(private readonly int $id, /** p */ #[Y] protected $x = 1, $plain) {}
    /** m */
    #[Z]
    abstract function run(): void;
}
interface I { function i(); }
trait T { static $s; }
enum Suit: string { case Hearts = 'h'; /** d */ case Spades = 's'; const D = 1; }
#[Q]
const X = 1;
define('App\\\\Y', 2);
if (!function_exists('f')) {
    function f() { function g() {} return new class { function hidden() {} }; }
}
";
    let expected = "\
Namespace App\\Models [namespace…; }}]
  Class Post [/** Doc. …id;}]
    Constant A [A = 1…A = 1]
    Constant B [B = 2…B = 2]
    Constant C [#[X] cons… = 3;]
    Property $title [$title = … null]
    Property $body [$body…$body]
    Property $hook [public st…a'; }]
    Constructor __construct [public fu…n) {}]
    Property $id [private r…t $id]
    Property $x [/** p */ …x = 1]
    Method run [/** m */…void;]
  Interface I [interface…(); }]
    Method i [function … i();]
  Trait T [trait T {…$s; }]
    Property $s [static $s…c $s;]
  Enum Suit [enum Suit… 1; }]
    Case Hearts [case Hear… 'h';]
    Case Spades [/** d */ … 's';]
    Constant D [const D =… = 1;]
  Constant X [#[Q]cons… = 1;]
  Constant App\\Y [define('A…, 2);]
  Function f [function … }; }]
    Function g [function …() {}]
";
    assert_eq!(outlined(source), expected);

    let source = "<?php namespace A { class B {} } namespace { class C {} }";
    let expected = "\
Namespace A [namespace… {} }]
  Class B [class B {… B {}]
Class C [class C {… C {}]
";
    assert_eq!(outlined(source), expected);
}

#[test]
fn unfinished_files_keep_the_declarations_that_can_be_read() {
    // 書きかけのコードと、読める宣言の名前。
    for (source, expected) in [
        (
            "class A {\n public function run() {\n $this->\n }\n private $b;\n}\nclass B {}",
            "A run $b B",
        ),
        (
            "class A {\n public function run() {\n if ($a) {\n public function go() {}\n}\nclass B {}",
            "A run go B",
        ),
        (
            "class A {\n public $\n public function run() {}\n}",
            "A run",
        ),
        ("class A {\n const \n function b() {}\n}", "A b"),
        ("class A {\n function b() {}\n\n\n", "A b"),
        ("class {\n function b() {}\n}", "b"),
        ("function a(\n\nclass B {}", "B"),
        ("const A = \n\nclass B {}", "A B"),
        (
            "define('', 1); define(' ', 1); define('A', \n\nclass B {}",
            "A B",
        ),
        ("", ""),
    ] {
        let outlined = outlined(&format!("<?php\n{source}"));
        let names = outlined.lines().map(|line| line.split_whitespace().nth(1));
        let names: Vec<&str> = names.flatten().collect();
        assert_eq!(names.join(" "), expected, "{source}");
    }
}

#[test]
fn templates_show_only_the_php_in_them() {
    let blade = |source| outlined_in("/resources/views/a.blade.php", source);
    assert_eq!(
        blade("<div>@if($a) <x-b :c=\"1\" /> @endif {{ $b }}</div>"),
        ""
    );
    assert_eq!(
        blade("<p>\n@php\nfunction a() {}\n@endphp\n</p>"),
        "Function a [function …() {}]\n"
    );
}

const ROOT: &str = "/project";

/// `files` は、プロジェクトからのパスと内容。
fn index(files: &[(&str, &str)]) -> Index {
    let mut index = Index::default();
    for (path, source) in files {
        let path = Path::new(ROOT).join(path);
        let source = format!("<?php {source}");
        let syntax = Syntax::of(&path);
        let summary = summarize_source(&LocalArena::new(), source.as_bytes(), syntax);
        index.set(path, summary.unwrap());
    }
    index
}

fn select_in(index: &Index, query: &str, cancelled: bool) -> Result<Vec<String>, Stopped> {
    let project = Project {
        index,
        folders: &Folders::new([ROOT]),
        read: &|_| panic!("選ぶ間は、ファイルを読まない"),
        cancelled: &AtomicBool::new(cancelled),
    };
    let found = select(&project, query)?.into_iter();
    let found = found.map(|(_, declared)| format!("{}:{}", declared.container, declared.name));
    Ok(found.collect())
}

#[test]
fn names_are_matched_loosely_and_the_closest_come_first() {
    let index = index(&[
        (
            "a.php",
            "namespace App; class BlogPost {} class PostController {} class Post { public $post; }
            enum Kind { case PostIt; } function repost() {} const POST = 1; class Other {}
            interface PrOduceSet {}",
        ),
        (
            "vendor/b/b.php",
            "namespace B; class Post { function post() {} }",
        ),
    ]);
    let select = |query: &str| select_in(&index, query, false).unwrap();
    assert_eq!(
        select("post"),
        [
            // 打ったとおり、大文字と小文字だけの違い、始まりだけ、文字の順だけの順。
            "App\\Post:post",
            "App:POST",
            "App:Post",
            "App\\Kind:PostIt",
            "App:PostController",
            "App:repost",
            "App:BlogPost",
            "App:PrOduceSet",
            // プロジェクトの外のものは、よく合っても後。
            "B\\Post:post",
            "B:Post",
        ]
    );
    assert_eq!(select("pcon"), ["App:PostController"]);
    assert_eq!(select("$post"), ["App\\Post:post"]);
    assert_eq!(select("tsop"), [""; 0]);
    assert_eq!(select("").len(), 12);
    assert_eq!(select_in(&index, "post", true), Err(Stopped::Cancelled));
}

#[test]
fn neither_side_of_the_project_crowds_out_the_other() {
    let many = |prefix: &str| {
        let classes = (0..300).map(|number| format!("class {prefix}{number} {{}} "));
        classes.collect::<String>()
    };
    let index = index(&[
        ("a.php", &many("SubTotalRow")),
        ("vendor/b.php", &(many("Other") + "class Str {}")),
    ]);
    let found = select_in(&index, "str", false).unwrap();
    assert_eq!(found.len(), 101);
    assert_eq!(found[0], ":SubTotalRow0");
    assert_eq!(found[100], ":Str");
    assert_eq!(select_in(&index, "o", false).unwrap().len(), 200);
}

#[test]
fn places_come_from_the_current_text() {
    let before = index(&[(
        "a.php",
        "if (A) { function f() {} } else { function f() {} } class C { public $p; } define('N\\\\D', 1); class Gone {}",
    )]);
    let project = Project {
        index: &before,
        folders: &Folders::new([ROOT]),
        read: &|_| None,
        cancelled: &AtomicBool::new(false),
    };
    let wanted = select(&project, "").unwrap();
    let wanted: Vec<_> = wanted.into_iter().map(|(_, declared)| declared).collect();
    let now = "<?php\n\nclass C { public $p; }\n define('N\\\\D', 1);\nif (A) { function f() {} } else { function f() {} }";
    let arena = LocalArena::new();
    let found = locate(Syntax::Php.parse(&arena, now.as_bytes()), &wanted);
    let mut places: Vec<_> = wanted
        .iter()
        .zip(found)
        .map(|(declared, range)| (declared.name, range.map(|r| (r.start, text(now, r)))))
        .collect();
    places.sort_unstable();
    let at = |needle: &str| u32::try_from(now.find(needle).unwrap()).unwrap();
    let last = u32::try_from(now.rfind("f() {}").unwrap()).unwrap();
    assert_eq!(
        places,
        [
            ("C", Some((at("C {"), "C"))),
            ("D", Some((at("D'"), "D"))),
            ("Gone", None),
            ("f", Some((at("f() {}"), "f"))),
            ("f", Some((last, "f"))),
            ("p", Some((at("$p"), "$p"))),
        ]
    );
}

/// 索引にある宣言は、どれもアウトラインにある。
#[test]
fn outlines_have_everything_in_the_index() {
    fn names(items: &[Item], found: &mut BTreeSet<TextRange>) {
        for item in items {
            assert!(item.range.start <= item.name_range.start);
            assert!(item.name_range.end <= item.range.end);
            found.insert(item.name_range);
            names(&item.children, found);
        }
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel");
    let index = index_directory(&root).unwrap();
    let project = Project {
        index: &index,
        folders: &Folders::new([&root]),
        read: &|_| None,
        cancelled: &AtomicBool::new(false),
    };
    let files: Vec<_> = index.files().collect();
    let total: usize = files
        .par_iter()
        .map(|(path, summary)| {
            let source = std::fs::read(path).unwrap();
            let arena = LocalArena::new();
            let mut here = BTreeSet::new();
            names(&outline(Syntax::of(path).parse(&arena, &source)), &mut here);
            for class in &summary.classes {
                let methods = class.methods.iter().map(|method| method.range);
                let properties = class.properties.iter().map(|property| property.range);
                let constants = class.constants.iter().map(|constant| constant.range);
                let members = methods.chain(properties).chain(constants);
                for range in members.chain([class.range]) {
                    assert!(here.contains(&range), "{} {range:?}", path.display());
                }
            }
            for function in &summary.functions {
                assert!(here.contains(&function.range), "{}", path.display());
            }
            here.len()
        })
        .sum();
    assert!(total > 10_000, "{total}");
    let found = select(&project, "PostController").unwrap();
    assert_eq!(found[0].1.name, "PostController");
}
