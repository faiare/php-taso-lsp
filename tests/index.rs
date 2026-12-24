//! 索引作り。ファイルの列挙、単語の表、要約の大きさ、ASCII でない docblock。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use mago_allocator::LocalArena;
use php_taso_lsp::docblock::{TagKind, TypeSyntax, Typed, tags};
use php_taso_lsp::index::{FileSummary, Index, summarize};
use php_taso_lsp::parse::parse;
use php_taso_lsp::project::php_files;

/// 失敗しても消える一時ディレクトリ。
struct Temporary(PathBuf);

impl Temporary {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("php-taso-lsp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, relative: &str) -> PathBuf {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "<?php\n").unwrap();
        path
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn php_files_lists_every_nested_file_once_in_path_order() {
    let directory = Temporary::new("index-walk");
    let mut expected = Vec::new();
    // 並列にたどる順が結果に出ないように、幅も深さもあるようにする。
    for outer in 0..20 {
        for inner in 0..10 {
            expected.push(directory.write(&format!("d{outer}/e{inner}/f/B.php")));
            expected.push(directory.write(&format!("d{outer}/e{inner}/A.php")));
        }
    }
    // パスの順（要素ごと）と、文字列の順が違うもの。
    for name in [
        "a/x.php",
        "a-b/x.php",
        "a.php",
        "views/x.blade.php",
        "dir.php/y.php",
    ] {
        expected.push(directory.write(name));
    }
    for name in [
        "_laravel_idea/Skipped.php",
        "vendor/_laravel_idea/deep/Skipped.php",
        "readme.md",
        "d0/php",
        "d0/C.phpx",
        "d0/D.php.bak",
    ] {
        directory.write(name);
    }
    expected.sort();

    assert_eq!(php_files(&directory.0).unwrap(), expected);
}

#[cfg(unix)]
#[test]
fn php_files_does_not_follow_symbolic_links() {
    use std::os::unix::fs::symlink;

    let outside = Temporary::new("index-link-target");
    let target = outside.write("Outside.php");
    let directory = Temporary::new("index-link");
    let kept = directory.write("src/Kept.php");
    symlink(&target, directory.0.join("file.php")).unwrap();
    symlink(&outside.0, directory.0.join("src/linked")).unwrap();
    symlink(&directory.0, directory.0.join("src/cycle")).unwrap();

    assert_eq!(php_files(&directory.0).unwrap(), [kept]);
}

#[test]
fn php_files_fails_on_a_missing_directory() {
    let directory = Temporary::new("index-missing");

    let error = php_files(&directory.0.join("none")).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

fn summary_of(source: &str) -> FileSummary {
    let arena = LocalArena::new();
    summarize(parse(&arena, source.as_bytes()))
}

#[test]
fn files_with_finds_whole_words_ignoring_ascii_case() {
    let mut index = Index::default();
    index.set(
        "a.php".into(),
        summary_of(
            "<?php
// コメント内 in_comment 備考
$x = 'in_string 文字列内';
/* 1abc foobar */
function 挨拶する_関数() { MixedCase(); }
# lastWord",
        ),
    );
    index.set("b.php".into(), summary_of("<?php // mixedcase 末尾の単語"));
    let found = |word: &str| {
        let mut files: Vec<&Path> = index.files_with(word).collect();
        files.sort();
        files
    };
    let a = Path::new("a.php");
    let b = Path::new("b.php");

    for word in [
        "in_comment",
        "備考",
        "コメント内",
        "in_string",
        "文字列内",
        "foobar",
        "挨拶する_関数",
        "lastword",
        "LASTWORD",
        "x",
    ] {
        assert_eq!(found(word), [a], "{word}");
    }
    assert_eq!(found("末尾の単語"), [b]);
    assert_eq!(found("MIXEDCASE"), [a, b]);
    for word in [
        "1abc",
        "abc",
        "foo",
        "bar",
        "comment",
        "挨拶する",
        "関数",
        "末尾",
    ] {
        assert!(found(word).is_empty(), "{word}");
    }
}

#[test]
fn summaries_keep_no_spare_capacity() {
    // 1 つずつ足すと容量が余る、3 個か 5 個にする。
    let summary = summary_of(
        "<?php
namespace App;

const C1 = 1, C2 = 2, C3 = 3;
define('C4', 4);
define('C5', 5);

function f1($a, $b, $c, $d, $e) {}
function f2($a, $b, $c) {}
function f3() {}
function f4() {}
function f5() {}

interface Wide extends I1, I2, I3, I4, I5 {}

/**
 * @template T1
 * @template T2
 * @template T3
 * @extends Base<T1>
 * @implements I1<T2>
 * @implements I2<T3>
 * @mixin M1
 * @mixin M2
 * @mixin M3
 * @method void d1()
 * @method void d2()
 * @method void d3()
 * @property int $q1
 * @property int $q2
 * @property int $q3
 */
class Full extends Base implements I1, I2, I3, I4, I5
{
    use R1, R2, R3;
    use R4, R5;

    const K1 = 1, K2 = 2, K3 = 3;
    const K4 = 4;
    const K5 = 5;

    public $p1, $p2, $p3;
    public $p4;
    public $p5;

    public function m1($a, $b, $c, $d, $e) {}
    public function m2() {}
    public function m3() {}
    public function m4() {}
    public function m5() {}
}
",
    );
    let mut spare = Vec::new();
    // 中身を読めていないのに通ることがないように、長さも確かめる。
    macro_rules! exact {
        ($vector:expr, $length:expr) => {{
            let vector = &$vector;
            assert_eq!(vector.len(), $length, "{}", stringify!($vector));
            if vector.capacity() != vector.len() {
                spare.push(format!(
                    "{}: len {} capacity {}",
                    stringify!($vector),
                    vector.len(),
                    vector.capacity()
                ));
            }
        }};
    }

    exact!(summary.classes, 2);
    exact!(summary.functions, 5);
    exact!(summary.constants, 5);
    exact!(summary.functions[0].parameters, 5);
    exact!(summary.functions[1].parameters, 3);
    let class = |name: &str| {
        let found = summary.classes.iter().find(|class| &*class.name == name);
        found.unwrap_or_else(|| panic!("{name}"))
    };
    exact!(class("App\\Wide").parents, 5);
    let full = class("App\\Full");
    exact!(full.parents, 1);
    exact!(full.interfaces, 5);
    exact!(full.traits, 5);
    exact!(full.methods, 5);
    exact!(full.properties, 5);
    exact!(full.constants, 5);
    exact!(full.methods[0].parameters, 5);
    let docs = full.documented.as_ref().unwrap();
    exact!(docs.methods, 3);
    exact!(docs.properties, 3);
    exact!(docs.templates, 3);
    exact!(docs.ancestors, 3);
    exact!(docs.mixins, 3);

    assert!(spare.is_empty(), "{}", spare.join("\n"));
}

#[test]
fn docblock_names_outside_ascii_end_at_the_following_delimiter() {
    let kinds = |source: &'static str| tags(source).map(|tag| tag.kind).collect::<Vec<_>>();
    let name = TypeSyntax::Name;
    let typed = |r#type, variable| {
        TagKind::Param(Typed {
            r#type: Some(r#type),
            name: Some(variable),
        })
    };

    assert_eq!(
        kinds("/**\r\n * @param Éléphant|利用者[]\t$café\r\n * @param \\名前空間\\型 $値*/"),
        [
            typed(
                TypeSyntax::Union(vec![
                    name("Éléphant"),
                    TypeSyntax::List(Box::new(name("利用者"))),
                ]),
                "café"
            ),
            typed(name("\\名前空間\\型"), "値"),
        ]
    );
    assert_eq!(
        kinds("/** @return 表<鍵,値> 説明 */"),
        [TagKind::Return(Some(TypeSyntax::Generic {
            name: "表",
            arguments: vec![name("鍵"), name("値")],
        }))]
    );
    assert_eq!(
        kinds("/** @return 型::定数_* */"),
        [TagKind::Return(Some(TypeSyntax::Constant {
            class: "型",
            constant: "定数_*",
        }))]
    );
    let Some(TagKind::Return(Some(TypeSyntax::Shape { items, .. }))) =
        kinds("/** @return array{名前: 文字列, é: int} */").pop()
    else {
        panic!("shape");
    };
    let items: Vec<_> = items.iter().map(|item| (item.key, &item.value)).collect();
    assert_eq!(
        items,
        [(Some("名前"), &name("文字列")), (Some("é"), &name("int"))]
    );
    // 区切りがないまま終わるもの。
    assert_eq!(
        kinds("/** @var 型 $変数"),
        [TagKind::Var(Typed {
            r#type: Some(name("型")),
            name: Some("変数"),
        })]
    );
}
