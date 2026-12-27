//! 実際の実行ファイルを起動し、標準入出力で話して確かめる。

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use mago_allocator::LocalArena;
use php_taso_lsp::folders::Folders;
use php_taso_lsp::index::Index;
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::{index_directory, php_files};
use php_taso_lsp::references::{Location, Project, find};
use php_taso_lsp::symbols::search::select;
use serde_json::{Value, json};
use taso_lsp_testing::client::{at, place, uri, write_file};

use annotations::{SAMPLES, annotations};
use client::{Client, project};
use symbol::parse_symbol;

#[allow(dead_code, reason = "一部の項目だけを使う")]
mod annotations;
#[allow(dead_code, reason = "一部の項目だけを使う")]
mod client;
#[path = "annotations/symbol.rs"]
mod symbol;

const REQUEST_CANCELLED: i64 = -32800;
const CONTENT_MODIFIED: i64 = -32801;
const REQUEST_FAILED: i64 = -32803;

fn laravel() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel");
    assert!(
        root.join("vendor/autoload.php").exists(),
        "先に composer install --working-dir=tests/fixtures/laravel を実行する"
    );
    root
}

#[test]
fn only_what_is_used_is_announced() {
    let root = project("announced", &[]);
    let encoding = |accepted: Value| {
        let mut client = Client::start();
        let result = client.initialize(&root, &json!({"general": {"positionEncodings": accepted}}));
        assert_eq!(result["serverInfo"]["name"], "php-taso-lsp");
        let mut capabilities = result["capabilities"].clone();
        let encoding = capabilities["positionEncoding"].take();
        assert_eq!(
            capabilities,
            json!({
                "positionEncoding": null,
                "textDocumentSync": {"openClose": true, "change": 2},
                "definitionProvider": true,
                "documentHighlightProvider": true,
                "documentSymbolProvider": true,
                "workspaceSymbolProvider": true,
                "documentFormattingProvider": true,
                "documentRangeFormattingProvider": true,
                "hoverProvider": true,
                "implementationProvider": true,
                "completionProvider": {
                    "resolveProvider": true,
                    "triggerCharacters": [">", ":", "$", "\\", "@", "'", "\"", ".", "-"],
                },
                "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
                "diagnosticProvider": {
                    "interFileDependencies": true,
                    "workspaceDiagnostics": false,
                },
                "inlayHintProvider": true,
                "referencesProvider": true,
                "renameProvider": true,
                "workspace": {"fileOperations": {"willRename": {"filters": [
                    {"scheme": "file", "pattern": {"glob": "**/*.php", "matches": "file"}},
                    {"scheme": "file", "pattern": {"glob": "**", "matches": "folder"}},
                ]}}},
            })
        );
        encoding
    };
    // Taso Code は utf-8 を受け付けない。
    assert_eq!(encoding(json!(["utf-32", "utf-16"])), "utf-16");
    assert_eq!(encoding(json!(["utf-16", "utf-8"])), "utf-8");
    assert_eq!(encoding(Value::Null), "utf-16");
}

#[test]
fn laravel_definitions() {
    let root = laravel();
    let mut client = Client::open(&root, &json!({}));
    let publisher = root.join("app/Services/PostPublisher.php");
    let newsletter = root.join("app/Mail/Newsletter.php");
    let controller = root.join("app/Http/Controllers/PostController.php");
    let routes = root.join("routes/api.php");
    for (path, before, name, expected, declaration) in [
        (
            &publisher,
            "use App\\Mail\\",
            "Newsletter",
            "Newsletter.php",
            "class Newsletter",
        ),
        (
            &publisher,
            "$this->newsletter->",
            "publish",
            "Newsletter.php",
            "function publish",
        ),
        (
            &publisher,
            "$this->",
            "newsletter",
            "PostPublisher.php",
            "private Newsletter $",
        ),
        (
            &publisher,
            "$item->",
            "publish",
            "Publishable.php",
            "function publish",
        ),
        (
            &publisher,
            "return ",
            "$count",
            "PostPublisher.php",
            "        $count = 0",
        ),
        (
            &newsletter,
            "parent::",
            "summary",
            "Message.php",
            "function summary",
        ),
        // 宣言している名前そのもの。
        (
            &newsletter,
            "function ",
            "summary",
            "Newsletter.php",
            "function summary",
        ),
        (
            &controller,
            "return ",
            "response",
            "helpers.php",
            "    function response",
        ),
        (
            &controller,
            "$post->",
            "load",
            "Model.php",
            "function load(",
        ),
        // 文字列の中の、関係とコントローラーのメソッドの名前。
        (
            &controller,
            "$post->load('",
            "author",
            "Post.php",
            "function author",
        ),
        (
            &routes,
            "Route::get('/', '",
            "latest",
            "DraftController.php",
            "function latest",
        ),
    ] {
        let text = fs::read_to_string(path).unwrap();
        client.did_open(path, &text);
        let (line, column) = place(&text, &format!("{before}{name}"));
        let found = client.definition(path, (line, column + before.len()));
        let [location] = &found.as_array().unwrap()[..] else {
            panic!("{name}: {found}");
        };
        let uri = location["uri"].as_str().unwrap();
        assert!(uri.ends_with(expected), "{name}: {uri}");
        let declared = fs::read_to_string(uri.strip_prefix("file://").unwrap()).unwrap();
        let line = location["range"]["start"]["line"].as_u64().unwrap();
        let line = declared
            .lines()
            .nth(usize::try_from(line).unwrap())
            .unwrap();
        assert!(line.contains(declaration), "{name}: {line}");
    }
    // 指すものが分からないもの。
    let text = fs::read_to_string(&publisher).unwrap();
    let (line, column) = place(&text, "$item->publish();\n            //     ^^^^^^^ maybe");
    assert_eq!(client.definition(&publisher, (line, column + 7)), json!([]));
    // 名前として使わない文字列。
    let text = fs::read_to_string(&routes).unwrap();
    let (line, column) = place(&text, "'drafts'");
    assert_eq!(client.definition(&routes, (line, column + 1)), json!([]));
}

#[test]
fn laravel_hovers() {
    let root = laravel();
    let markdown = json!({
        "textDocument": {"hover": {"contentFormat": ["markdown", "plaintext"]}}
    });
    let mut client = Client::open(&root, &markdown);
    let publisher = root.join("app/Services/PostPublisher.php");
    let controller = root.join("app/Http/Controllers/PostController.php");
    let status = root.join("app/Enums/PostStatus.php");
    for (path, needle, skip, expected) in [
        (
            &publisher,
            "$item->publish",
            0,
            "$item: App\\Contracts\\Publishable",
        ),
        (&publisher, "return $count", 7, "$count: int"),
        (
            &publisher,
            "$this->newsletter",
            0,
            "$this: App\\Services\\PostPublisher",
        ),
        (
            &publisher,
            "$this->newsletter",
            7,
            "App\\Services\\PostPublisher::$newsletter: App\\Mail\\Newsletter",
        ),
        (
            &publisher,
            "newsletter->summary",
            12,
            "App\\Mail\\Newsletter::summary(): string",
        ),
        (
            &publisher,
            "use App\\Contracts",
            5,
            "interface App\\Contracts\\Publishable",
        ),
        (
            &controller,
            "class PostController",
            6,
            "class App\\Http\\Controllers\\PostController",
        ),
        (
            &status,
            "case Published",
            5,
            "App\\Enums\\PostStatus::Published: App\\Enums\\PostStatus",
        ),
    ] {
        let text = fs::read_to_string(path).unwrap();
        client.did_open(path, &text);
        let (line, column) = place(&text, needle);
        assert_eq!(
            client.hover(path, (line, column + skip)),
            format!("```php\n{expected}\n```"),
            "{needle}"
        );
    }
}

#[test]
fn columns_after_japanese_and_emoji() {
    let text =
        "<?php\nclass 本 { public int $頁 = 1; }\n/* 😀 */ $あ😀 = new 本; echo '😀', $あ😀->頁;\n";
    let root = project("日本 語", &[("本.php", text)]);
    let path = root.join("本.php");
    let line = text.lines().nth(2).unwrap();
    for (accepted, count) in [
        (
            "utf-16",
            (|text| text.encode_utf16().count()) as fn(&str) -> usize,
        ),
        ("utf-8", str::len),
    ] {
        let mut client = Client::open(
            &root,
            &json!({
                "general": {"positionEncodings": [accepted]},
                "textDocument": {"definition": {"linkSupport": true}},
            }),
        );
        client.did_open(&path, text);
        let column = |needle: &str| count(&line[..line.rfind(needle).unwrap()]);
        let link = |origin: &str, target_line: u64, before: &str, target: &str| {
            let start = count(before);
            let target = json!({
                "start": {"line": target_line, "character": start},
                "end": {"line": target_line, "character": start + count(target)},
            });
            json!([{
                "originSelectionRange": {
                    "start": {"line": 2, "character": column(origin)},
                    "end": {"line": 2, "character": column(origin) + count(origin)},
                },
                "targetUri": uri(&path),
                "targetRange": target,
                "targetSelectionRange": target,
            }])
        };
        assert_eq!(
            client.definition(&path, (2, column("頁"))),
            link("頁", 1, "class 本 { public int ", "$頁"),
        );
        assert_eq!(
            client.definition(&path, (2, column("$あ😀"))),
            link("$あ😀", 2, "/* 😀 */ ", "$あ😀"),
        );
        assert_eq!(client.hover(&path, (2, column("$あ😀"))), "$あ😀: 本");
    }
}

#[test]
fn edits_are_applied_in_order() {
    let root = project("edits", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, "<?php\n// 😀\nclass A {}\n$x = new A;\n");
    let range = |line, start, end| json!({"start": {"line": line, "character": start}, "end": {"line": line, "character": end}});
    // 後の変更は、前の変更を当てた内容の位置で書かれている。
    client.did_change(
        &path,
        &json!([
            {"range": range(1, 3, 5), "text": "あ\n"},
            {"range": range(3, 6, 7), "text": "Bcd"},
            {"range": range(4, 9, 10), "text": "Bcd"},
        ]),
    );
    assert_eq!(client.hover(&path, (4, 0)), "$x: Bcd");
    assert_eq!(client.defined(&path, (4, 9)), [("a.php".into(), 3)]);

    client.did_change(&path, &json!([{"text": "<?php\n$x = 1;\n"}]));
    assert_eq!(client.hover(&path, (1, 0)), "$x: int");

    // 開いていないファイルへの変更は、当てる相手がない。
    client.did_change(&root.join("b.php"), &json!([{"text": "<?php class B {}"}]));
    assert_eq!(client.hover(&path, (1, 0)), "$x: int");
}

#[test]
fn open_files_win_over_the_disk() {
    let root = project(
        "open_files",
        &[
            ("a.php", "<?php\nclass A {}\n"),
            ("use.php", "<?php\nnew A;\nnew Fresh;\n"),
        ],
    );
    let (declared, user) = (root.join("a.php"), root.join("use.php"));
    let mut client = Client::open(&root, &json!({}));
    let (old, new) = ((1, 4), (2, 4));
    assert_eq!(client.defined(&user, old), [("a.php".into(), 1)]);

    client.did_open(&declared, "<?php\n\n\nclass Fresh {}\n");
    assert_eq!(client.defined(&user, old), []);
    assert_eq!(client.defined(&user, new), [("a.php".into(), 3)]);

    // 開いている間は、ディスクが変わっても、消えても影響しない。
    write_file(&declared, "<?php\n\nclass A {}\n");
    client.file_changed(&declared, 2);
    assert_eq!(client.defined(&user, old), []);
    assert_eq!(client.defined(&user, new), [("a.php".into(), 3)]);

    client.did_close(&declared);
    assert_eq!(client.defined(&user, old), [("a.php".into(), 2)]);
    assert_eq!(client.defined(&user, new), []);

    // プロジェクトの外のファイルは、開いている間だけ。
    let outside = project(
        "open_files_outside",
        &[("b.php", "<?php\nclass Fresh {}\n")],
    );
    client.did_open(&outside.join("b.php"), "<?php\nclass Fresh {}\n");
    assert_eq!(client.defined(&user, new), [("b.php".into(), 1)]);
    client.did_close(&outside.join("b.php"));
    assert_eq!(client.defined(&user, new), []);
}

#[test]
fn files_changed_on_the_disk_are_read_again() {
    let root = project("watched", &[("use.php", "<?php\nnew A;\n")]);
    let user = root.join("use.php");
    let mut client = Client::open(&root, &json!({}));
    let place = (1, 4);
    assert_eq!(client.defined(&user, place), []);

    let file = root.join("a.php");
    write_file(&file, "<?php\nclass A {}\n");
    client.file_changed(&file, 1);
    assert_eq!(client.defined(&user, place), [("a.php".into(), 1)]);

    // 知らせる前でも、いまの内容の位置を答える。
    write_file(&file, "<?php\n\n\nclass A {}\n");
    assert_eq!(client.defined(&user, place), [("a.php".into(), 3)]);

    fs::remove_file(&file).unwrap();
    client.file_changed(&file, 3);
    assert_eq!(client.defined(&user, place), []);

    // Taso Code は、ディレクトリの作成と削除を、そのディレクトリだけで知らせる。
    let directory = root.join("src");
    write_file(&directory.join("deep/b.php"), "<?php class A {}");
    client.file_changed(&directory, 1);
    assert_eq!(client.defined(&user, place), [("b.php".into(), 0)]);
    fs::remove_dir_all(&directory).unwrap();
    client.file_changed(&directory, 3);
    assert_eq!(client.defined(&user, place), []);
}

#[test]
fn snapshots_of_the_database_changed_on_the_disk_are_read_again() {
    let framework = "<?php\nnamespace Illuminate\\Foundation { class Application {} }
namespace Illuminate\\Database\\Eloquent { class Model {} }\n";
    let model = "<?php\nclass Item extends \\Illuminate\\Database\\Eloquent\\Model {}\n";
    let root = project(
        "snapshot",
        &[("framework.php", framework), ("Item.php", model)],
    );
    let user = root.join("use.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&user, "<?php\n(new Item)->\n");
    let columns = |client: &mut Client| -> Vec<String> {
        let list = client.request("textDocument/completion", &at(&user, 1, 12));
        let items = list["items"].as_array().into_iter().flatten();
        let labels = items.filter_map(|item| item["label"].as_str());
        let columns = labels.filter(|label| label.starts_with("column_"));
        columns.map(str::to_owned).collect()
    };
    assert_eq!(columns(&mut client), [""; 0]);

    let dump = root.join("database/schema/mysql-schema.sql");
    write_file(&dump, "CREATE TABLE `items` (`column_a` int);\n");
    client.file_changed(&dump, 1);
    assert_eq!(columns(&mut client), ["column_a"]);

    write_file(&dump, "CREATE TABLE `items` (`column_b` int);\n");
    client.file_changed(&dump, 2);
    assert_eq!(columns(&mut client), ["column_b"]);

    fs::remove_file(&dump).unwrap();
    client.file_changed(&dump, 3);
    assert_eq!(columns(&mut client), [""; 0]);
}

#[test]
fn changes_of_files_are_asked_for_when_the_client_registers_them() {
    let root = project("registered", &[]);
    let watching = |supported: bool| {
        let capabilities =
            json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": supported}}});
        let mut client = Client::open(&root, &capabilities);
        // 索引ができるまで待たされる。
        client.hover(&root.join("a.php"), (0, 0));
        let mut asked = std::mem::take(&mut client.others);
        asked.retain(|message| message["method"] == "client/registerCapability");
        asked
    };
    assert_eq!(watching(false), [Value::Null; 0]);
    let asked = watching(true);
    assert_eq!(asked.len(), 1);
    let registrations = &asked[0]["params"]["registrations"];
    assert_eq!(
        registrations[0]["method"],
        "workspace/didChangeWatchedFiles"
    );
    assert_eq!(
        registrations[0]["registerOptions"]["watchers"],
        json!([
            {"globPattern": "**/*.php"},
            {"globPattern": "**/database/schema/*-schema.{sql,dump}"},
            {"globPattern": "**", "kind": 4},
        ])
    );
}

#[test]
fn every_declaration_of_a_name_is_returned() {
    let root = project(
        "duplicates",
        &[
            ("a.php", "<?php\nclass A { function m() {} }\n"),
            ("b.php", "<?php\n\nclass a { function M() {} }\n"),
            (
                "f.php",
                "<?php\nif (X) {\nfunction f() {}\n}\nif (Y) {\nfunction f() {}\n}\n",
            ),
            ("use.php", "<?php\n(new A)->m();\nf();\n"),
        ],
    );
    let user = root.join("use.php");
    let mut client = Client::open(&root, &json!({}));
    let both = [("a.php".to_owned(), 1), ("b.php".to_owned(), 2)];
    assert_eq!(client.defined(&user, (1, 5)), both);
    assert_eq!(client.defined(&user, (1, 9)), both);
    assert_eq!(
        client.defined(&user, (2, 0)),
        [("f.php".into(), 2), ("f.php".into(), 5)]
    );
}

#[test]
fn declarations_of_php_itself_have_hovers() {
    let text = "<?php\n$n = strlen('a');\nnew ArrayObject;\n(new Exception)->getMessage();\n";
    let root = project("standard", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, text);
    for (needle, hover) in [
        ("strlen", "function strlen(string $string): int"),
        ("ArrayObject", "class ArrayObject"),
        ("getMessage", "Exception::getMessage(): string"),
        ("$n", "$n: int"),
    ] {
        let place = place(text, needle);
        assert_eq!(client.hover(&path, place), hover);
    }
    // 同じ名前の宣言がプロジェクトにあれば、そちらだけを答える。
    client.did_open(&root.join("b.php"), "<?php\n\nclass ArrayObject {}\n");
    assert_eq!(
        client.defined(&path, place(text, "ArrayObject")),
        [("b.php".into(), 2)]
    );
}

#[test]
fn constants_have_places_and_types() {
    let text = "<?php
namespace N;
use const PHP_EOL;
const LIMIT = 3;
define('N\\\\NAME', 'x');
class A { const SIZE = 1.5; const int TOTAL = 2; }
echo \\n\\LIMIT . NAME . A::SIZE . A::TOTAL . -A::SIZE . PHP_EOL . PHP_VERSION;
";
    let root = project("constants", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, text);
    let line = text.lines().nth(6).unwrap();
    for (needle, skip, hover, target) in [
        ("LIMIT", 0, "N\\LIMIT: int", ("a.php", 3)),
        ("NAME", 0, "N\\NAME: string", ("a.php", 4)),
        ("A::SIZE", 3, "N\\A::SIZE: float", ("a.php", 5)),
        ("A::TOTAL", 3, "N\\A::TOTAL: int", ("a.php", 5)),
        ("-A::SIZE", 4, "N\\A::SIZE: float", ("a.php", 5)),
    ] {
        let place = (6, line.find(needle).unwrap() + skip);
        assert_eq!(client.hover(&path, place), hover, "{needle}");
        let (file, line) = target;
        assert_eq!(
            client.defined(&path, place),
            [(file.to_owned(), line)],
            "{needle}"
        );
    }
    let place = (6, line.find("PHP_VERSION").unwrap());
    assert_eq!(client.hover(&path, place), "PHP_VERSION: string");
}

#[test]
fn hovers_show_parameters_as_declared() {
    let text = "<?php
class A { function m(self $a, ?int &$b, string ...$c): static {} }
function f($x) {}
(new A)->m(); f(1);
";
    let root = project("parameters", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, text);
    assert_eq!(
        client.hover(&path, (3, 9)),
        "A::m(A $a, ?int &$b, string ...$c): static"
    );
    assert_eq!(client.hover(&path, (3, 14)), "function f($x)");
}

#[test]
fn hovers_show_types_written_in_docblocks() {
    let source = "<?php
interface I { /** @param B[] $list
 * @return B */ function run(array $list); }
class A implements I { function run(array $list) {} /** @var B[] */ public array $all; }
trait T { /** @return self */ function own() {} }
class B {}
";
    let root = project("docblocks", &[("a.php", source)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, source);
    for (needle, hover) in [
        ("run(array $list) {}", "A::run(B[] $list): B"),
        ("$all", "A::$all: B[]"),
        ("own()", "T::own(): self"),
    ] {
        assert_eq!(client.hover(&path, place(source, needle)), hover);
    }
}

#[test]
fn completions_are_edits_and_explained_when_chosen() {
    let model = "<?php\n\nnamespace App\\Models;\n\n/**\n * A post.\n */\nclass Post\n{
    /**
     * Sends it.
     *
     * @return bool
     */
    public function send(string $to, int ...$times): bool {}

    public function __construct(/** Its name. */ public string $name) {}\n}\n";
    let root = project("completion", &[("Post.php", model)]);
    let resolves = json!({"textDocument": {"completion": {"completionItem": {
        "resolveSupport": {"properties": ["documentation", "detail"]},
    }}}});
    let mut client = Client::open(&root, &resolves);
    let path = root.join("use.php");
    // 絵文字は、UTF-8 で 4 バイト、UTF-16 で 2 文字。
    let place = |text: &str, needle: &str| {
        let (line, column) = place(text, needle);
        let shift = 2 * text.lines().nth(line).unwrap()[..column]
            .matches('😀')
            .count();
        (line, column - shift)
    };
    let text = "<?php\n\n/* 😀 */ new Pos;\n$p = new \\App\\Models\\Post('');\n/* 😀 */ $p->se;\n$p->send('a', );\n$p > 1;\n";
    client.did_open(&path, text);
    let edit = |line: u32, start: u32, end: u32, text: &str| {
        json!({
            "range": {
                "start": {"line": line, "character": start},
                "end": {"line": line, "character": end},
            },
            "newText": text,
        })
    };

    let (line, column) = place(text, "Pos;");
    let list = client.request("textDocument/completion", &at(&path, line, column + 3));
    assert_eq!(list["isIncomplete"], false, "{list}");
    let items = list["items"].as_array().unwrap();
    let post = items
        .iter()
        .find(|item| item["detail"] == "App\\Models\\Post");
    let post = post.unwrap();
    assert_eq!(post["label"], "Post");
    assert_eq!(post["textEdit"], edit(2, 13, 16, "Post"));
    assert_eq!(
        post["additionalTextEdits"],
        json!([edit(0, 5, 5, "\n\nuse App\\Models\\Post;")])
    );
    let resolved = client.request("completionItem/resolve", post);
    assert_eq!(resolved["detail"], "App\\Models\\Post");
    assert_eq!(resolved["documentation"]["value"], "A post.");

    let (line, column) = place(text, "se;");
    let list = client.request("textDocument/completion", &at(&path, line, column + 2));
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["textEdit"], edit(4, 13, 15, "send"));
    assert!(items[0].get("detail").is_none());
    let resolved = client.request("completionItem/resolve", &items[0]);
    assert_eq!(
        resolved["detail"],
        "App\\Models\\Post::send(string $to, int ...$times): bool"
    );
    assert_eq!(resolved["documentation"]["value"], "Sends it.");

    let list = client.request("textDocument/completion", &at(&path, line, column));
    let items = list["items"].as_array().unwrap();
    let name = items.iter().find(|item| item["label"] == "name").unwrap();
    let resolved = client.request("completionItem/resolve", name);
    assert_eq!(resolved["detail"], "App\\Models\\Post::$name: string");
    assert_eq!(resolved["documentation"]["value"], "Its name.");

    let (line, column) = place(text, ", );");
    let help = client.request("textDocument/signatureHelp", &at(&path, line, column + 2));
    assert_eq!(
        help,
        json!({
            "signatures": [{
                "label": "App\\Models\\Post::send(string $to, int ...$times): bool",
                "parameters": [{"label": "string $to"}, {"label": "int ...$times"}],
            }],
            "activeSignature": 0,
            "activeParameter": 1,
        })
    );
    let help = client.request("textDocument/signatureHelp", &at(&path, 0, 0));
    assert_eq!(help, Value::Null);

    // 比べる `>` を打っても、候補を開かない。
    let (line, column) = place(text, " 1;");
    let mut params = at(&path, line, column);
    params["context"] = json!({"triggerKind": 2, "triggerCharacter": ">"});
    let list = client.request("textDocument/completion", &params);
    assert_eq!(list["items"], json!([]));
}

#[test]
fn signatures_come_with_the_items_when_detail_is_not_resolved() {
    let declared = "<?php\nnamespace App;\n
        /** Wraps it. */ function wrap(string $text, int $width = 80): string {}
        class Base {
            /** Sends it. @return list<string> */ public function send(string $to, int ...$times): array {}
            public int $size;
        }
        class Post extends Base {}\n";
    let root = project("signatures", &[("declared.php", declared)]);
    let path = root.join("use.php");
    let text = "<?php\n(new \\App\\Post)->s;\nwra;\n";
    let details = |capabilities: Value| {
        let mut client = Client::open(&root, &capabilities);
        client.did_open(&path, text);
        ["s;", "wra;"].map(|needle| {
            let (line, column) = place(text, needle);
            let end = column + needle.len() - 1;
            let list = client.request("textDocument/completion", &at(&path, line, end));
            let items = list["items"].as_array().unwrap().clone();
            let shown = items.into_iter().map(|item| {
                assert!(item.get("documentation").is_none());
                let resolved = client.request("completionItem/resolve", &item);
                let detail = |item: &Value| item["detail"].as_str().map(str::to_owned);
                (item["label"].clone(), detail(&item), detail(&resolved))
            });
            shown.collect::<Vec<_>>()
        })
    };
    let send = "App\\Base::send(string $to, int ...$times): array<int,string>";
    let wrap = "function App\\wrap(string $text, int $width): string";
    // 説明だけを後から受け取る相手には、プロパティなどの `detail` も最初から付ける。
    let documentation = json!({"textDocument": {"completion": {"completionItem": {
        "resolveSupport": {"properties": ["documentation"]},
    }}}});
    for (capabilities, is_final) in [(json!({}), false), (documentation, true)] {
        let [members, functions] = details(capabilities);
        let method = members.iter().find(|(label, ..)| label == "send").unwrap();
        assert_eq!(method.1.as_deref(), Some(send));
        assert_eq!(method.1, method.2);
        let property = members.iter().find(|(label, ..)| label == "size").unwrap();
        let size = Some("App\\Base::$size: int");
        assert_eq!(property.1.as_deref(), size.filter(|_| is_final));
        assert_eq!(property.2.as_deref(), size);
        let function = functions.iter().find(|(label, ..)| label == "wrap");
        let function = function.unwrap();
        assert_eq!(function.1.as_deref(), Some(wrap));
        assert_eq!(function.1, function.2);
    }
}

#[test]
fn arguments_given_by_the_framework_are_not_shown() {
    let root = laravel();
    let path = root.join("app/tried.php");
    let text = "<?php\nuse App\\Models\\Draft;\nDraft::titled();\n";
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, text);
    let (line, column) = place(text, ");");
    let help = client.request("textDocument/signatureHelp", &at(&path, line, column));
    let shown = &help["signatures"][0];
    assert_eq!(
        shown["label"],
        "App\\Models\\Draft::scopeTitled(string $words): void"
    );
    assert_eq!(shown["parameters"], json!([{"label": "string $words"}]));

    let list = client.request("textDocument/completion", &at(&path, line, column - 1));
    let items = list["items"].as_array().unwrap();
    let scope = items.iter().find(|item| item["label"] == "titled").unwrap();
    assert_eq!(scope["detail"], shown["label"]);
    let resolved = client.request("completionItem/resolve", scope);
    assert_eq!(resolved["detail"], shown["label"]);
}

#[test]
fn comments_blanks_and_strings_have_no_answer() {
    let text = "<?php\nclass A {}\n// A\n/** about A */\n$s = 'A' . \"A\";\n\n";
    let root = project("no_names", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, text);
    for place in [
        (2, 3),
        (3, 10),
        (4, 6),
        (4, 12),
        (4, 3),
        (5, 0),
        (0, 2),
        (99, 99),
    ] {
        assert_eq!(client.definition(&path, place), json!([]), "{place:?}");
        assert_eq!(client.hover(&path, place), "", "{place:?}");
    }
    let untitled = json!({
        "textDocument": {"uri": "untitled:1"}, "position": {"line": 0, "character": 0}
    });
    assert_eq!(
        client.request("textDocument/definition", &untitled),
        Value::Null
    );
}

#[test]
fn abandoned_requests_are_answered_once_with_an_error() {
    let root = laravel();
    let path = root.join("app/Mail/Newsletter.php");
    let text = fs::read_to_string(&path).unwrap();
    let (line, column) = place(&text, "$this->sent");
    let mut client = Client::open(&root, &json!({}));

    // 索引ができるまでの間に、続けて送る。
    client.did_open(&path, &text);
    let cancelled = client.send("textDocument/hover", &at(&path, line, column));
    client.notify("$/cancelRequest", &json!({"id": cancelled}));
    let outdated = client.send("textDocument/hover", &at(&path, line, column));
    let edited = text.replacen("<?php\n", "<?php\n\n", 1);
    client.did_change(&path, &json!([{"text": edited}]));
    let current = client.send("textDocument/hover", &at(&path, line + 1, column));
    // 同じ内容の送り直しと、ほかのファイルの変更では、答えを捨てない。
    client.did_change(&path, &json!([{"text": edited}]));
    client.did_open(&root.join("app/Other.php"), "<?php class Other {}");

    assert_eq!(
        client.response(cancelled)["error"]["code"],
        REQUEST_CANCELLED
    );
    assert_eq!(client.response(outdated)["error"]["code"], CONTENT_MODIFIED);
    assert_eq!(
        client.response(current)["result"]["contents"]["value"],
        "$this: App\\Mail\\Newsletter"
    );
    // 応え終えた要求の取り消しは、何も起こさない。
    client.notify("$/cancelRequest", &json!({"id": current}));
    client.hover(&path, (line + 1, column));
    let again: Vec<_> = client
        .others
        .iter()
        .filter(|m| m.get("id").is_some())
        .collect();
    assert!(again.is_empty(), "{again:?}");
}

#[test]
fn broken_input_does_not_stop_the_server() {
    let root = project("broken", &[("a.php", "<?php\nclass A {}\n")]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));

    client.write("{not json");
    client.write("[1, 2]");
    client.input.write_all(b"Garbage\r\n\r\n").unwrap();
    client
        .input
        .write_all(b"Content-Length: 2\r\n\r\n\xff\xfe")
        .unwrap();
    client.notify("textDocument/didOpen", &json!({"textDocument": 1}));
    client.notify("no/such/notification", &json!(null));
    for (method, params, code) in [
        ("textDocument/hover", json!({"position": "x"}), -32602),
        ("textDocument/completion", json!({}), -32602),
        ("textDocument/formatting", json!({}), -32602),
        ("textDocument/codeLens", json!({}), -32601),
    ] {
        let id = client.send(method, &params);
        assert_eq!(client.response(id)["error"]["code"], code, "{method}");
    }

    // 書きかけのコード、深い入れ子、長い連結。
    let nested = format!("<?php\n$x = {}1;", "(".repeat(5000));
    let chained = format!("<?php\n$x = 'a'{};", " . 'a'".repeat(300));
    let brackets = "<?php\n".to_owned() + &"[{(".repeat(3000);
    let long = [" && $a", " . $a", "->b", "[1]"].map(|link| {
        let chain = link.repeat(50_000);
        format!("<?php\n$x = $a{chain};")
    });
    let documented = format!("<?php\n/** @var {}A $x */", "array<".repeat(10_000));
    for text in [
        "<?php\nclass { function ( { $a->",
        "<?php\n$a = new ; $a->; A::; fn(",
        &nested,
        &chained,
        &brackets,
        &long[0],
        &long[1],
        &long[2],
        &long[3],
        &documented,
        "\0\0\0",
        "",
    ] {
        client.did_change(&path, &json!([{"text": text}]));
        client.did_open(&path, text);
        for column in [0, 1, 6, 21, 26] {
            client.definition(&path, (1, column));
            client.hover(&path, (1, column));
            let here = at(&path, 1, column);
            client.request("textDocument/completion", &here);
            client.request("textDocument/signatureHelp", &here);
        }
        client.references(&path, (1, 1), true);
    }
    client.did_change(&path, &json!([{"text": "<?php\nclass A {}\nnew A;\n"}]));
    assert_eq!(client.defined(&path, (2, 4)), [("a.php".into(), 1)]);
}

#[test]
fn lone_surrogates_in_documents_do_not_lose_edits() {
    let root = project("surrogate", &[]);
    let nests = json!({"textDocument": {
        "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
    }});
    let mut client = Client::open(&root, &nests);
    let path = root.join("a.php");
    // 名前と、名前の始まりの行と列。
    let outline = |client: &mut Client, path: &Path| -> Vec<(String, u64, u64)> {
        let params = json!({"textDocument": {"uri": uri(path)}});
        let symbols = client.request("textDocument/documentSymbol", &params);
        symbols
            .as_array()
            .unwrap()
            .iter()
            .map(|symbol| {
                let start = &symbol["selectionRange"]["start"];
                (
                    symbol["name"].as_str().unwrap().to_owned(),
                    start["line"].as_u64().unwrap(),
                    start["character"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    let named = |name: &str, line, column| (name.to_owned(), line, column);
    // 対のないサロゲートは serde_json で作れないので、本文を文字列で書く。`text` は JSON の中身。
    let insert = |client: &mut Client, version: u32, line: u32, text: &str| {
        client.write(&format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{}","version":{version}}},"contentChanges":[{{"range":{{"start":{{"line":{line},"character":0}},"end":{{"line":{line},"character":0}}}},"text":"{text}"}}]}}}}"#,
            uri(&path)
        ));
    };
    let rename = |client: &mut Client, line: u32, (start, end): (u32, u32), name: &str| {
        let range = json!({
            "start": {"line": line, "character": start},
            "end": {"line": line, "character": end},
        });
        client.did_change(&path, &json!([{"range": range, "text": name}]));
    };

    client.did_open(&path, "<?php\nfunction first() {}\n");
    assert_eq!(outline(&mut client, &path), [named("first", 1, 9)]);

    insert(&mut client, 2, 1, r"// \ud800\n");
    assert_eq!(outline(&mut client, &path), [named("first", 2, 9)]);

    rename(&mut client, 2, (9, 14), "second");
    assert_eq!(outline(&mut client, &path), [named("second", 2, 9)]);

    // 同じ行の後ろにあるものの列は、サロゲートを 1 つ分と数える。
    insert(&mut client, 4, 3, r"/* \ud800 */ function third() {}\n");
    assert_eq!(
        outline(&mut client, &path),
        [named("second", 2, 9), named("third", 3, 17)]
    );

    rename(&mut client, 3, (17, 22), "fourth");
    assert_eq!(
        outline(&mut client, &path),
        [named("second", 2, 9), named("fourth", 3, 17)]
    );

    // 開くときの本文にあっても、開ける。
    let opened = root.join("b.php");
    client.write(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{}","languageId":"php","version":1,"text":"<?php\n/* \ud800 */ function first() {{}}\n"}}}}}}"#,
        uri(&opened)
    ));
    assert_eq!(outline(&mut client, &opened), [named("first", 1, 17)]);
}

#[test]
fn deleting_half_of_an_emoji_keeps_later_columns_aligned_with_the_editor() {
    let root = project("half_emoji", &[]);
    let nests = json!({"textDocument": {
        "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
    }});
    let mut client = Client::open(&root, &nests);
    let path = root.join("a.php");
    // 名前と、名前の始まりの列。
    let outline = |client: &mut Client| -> (String, u64) {
        let params = json!({"textDocument": {"uri": uri(&path)}});
        let symbols = client.request("textDocument/documentSymbol", &params);
        let [symbol] = symbols.as_array().unwrap().as_slice() else {
            panic!("{symbols}");
        };
        (
            symbol["name"].as_str().unwrap().to_owned(),
            symbol["selectionRange"]["start"]["character"]
                .as_u64()
                .unwrap(),
        )
    };
    let replace = |client: &mut Client, (start, end): (u32, u32), text: &str| {
        let range = json!({
            "start": {"line": 1, "character": start},
            "end": {"line": 1, "character": end},
        });
        client.did_change(&path, &json!([{"range": range, "text": text}]));
    };

    client.did_open(&path, "<?php\n/* 😀 */ function f() {}\n");
    assert_eq!(outline(&mut client), ("f".to_owned(), 18));

    // 絵文字は列 3〜5。後ろの片側だけを消す。
    replace(&mut client, (4, 5), "");
    assert_eq!(outline(&mut client), ("f".to_owned(), 17));

    replace(&mut client, (17, 18), "second");
    assert_eq!(outline(&mut client), ("second".to_owned(), 17));
}

/// 対のないサロゲートも送れるように、本文を文字列で書いて開き、変える文書。`text` は JSON の中身。
/// 版はここで数えるので、[`Client::did_change`] と混ぜない。
struct Typed {
    uri: String,
    version: u32,
}

impl Typed {
    fn open(client: &mut Client, path: &Path, text: &str) -> Self {
        let uri = uri(path);
        client.write(&format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{uri}","languageId":"php","version":1,"text":"{text}"}}}}}}"#
        ));
        Self { uri, version: 1 }
    }

    /// `line` 行目の、UTF-16 の列 `start` から `end` までを置き換える。
    fn replace(&mut self, client: &mut Client, line: u32, (start, end): (u32, u32), text: &str) {
        self.version += 1;
        let Self { uri, version } = self;
        client.write(&format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{uri}","version":{version}}},"contentChanges":[{{"range":{{"start":{{"line":{line},"character":{start}}},"end":{{"line":{line},"character":{end}}}}},"text":"{text}"}}]}}}}"#
        ));
    }
}

/// アウトラインの名前。
fn outline_names(client: &mut Client, path: &Path) -> Vec<String> {
    let params = json!({"textDocument": {"uri": uri(path)}});
    let symbols = client.request("textDocument/documentSymbol", &params);
    let symbols = symbols.as_array().unwrap().iter();
    symbols
        .map(|symbol| symbol["name"].as_str().unwrap().to_owned())
        .collect()
}

/// ファイル全体の整形の答え。
fn format_document(client: &mut Client, path: &Path) -> Value {
    client.request(
        "textDocument/formatting",
        &json!({
            "textDocument": {"uri": uri(path)},
            "options": {"tabSize": 4, "insertSpaces": true},
        }),
    )
}

/// 整形の編集が足す文字をつなげたもの。編集がなければ失敗する。
fn formatted_text(edits: &Value) -> String {
    let edits = edits
        .as_array()
        .unwrap_or_else(|| panic!("整形しない: {edits}"));
    assert!(!edits.is_empty());
    edits
        .iter()
        .map(|edit| edit["newText"].as_str().unwrap())
        .collect()
}

/// 改名の編集の、始まりの行と列と、足す文字。位置の順。
fn renamed_places(response: &Value) -> Vec<(u64, u64, String)> {
    let edits = response["result"]["documentChanges"][0]["edits"]
        .as_array()
        .unwrap_or_else(|| panic!("{response}"));
    let mut places: Vec<_> = edits
        .iter()
        .map(|edit| {
            let start = &edit["range"]["start"];
            (
                start["line"].as_u64().unwrap(),
                start["character"].as_u64().unwrap(),
                edit["newText"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    places.sort();
    places
}

#[test]
fn an_emoji_changed_by_its_second_half_becomes_another_emoji() {
    let root = project("emoji_second_half", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let mut typed = Typed::open(&mut client, &path, r"<?php\nfunction 😀() {}\n");
    assert_eq!(outline_names(&mut client, &path), ["😀"]);

    // 絵文字は列 9〜11。
    typed.replace(&mut client, 1, (10, 11), r"\ude01");
    assert_eq!(outline_names(&mut client, &path), ["😁"]);
}

#[test]
fn halves_of_an_emoji_sent_in_separate_changes_are_joined() {
    let root = project("emoji_separate_changes", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let mut typed = Typed::open(&mut client, &path, r"<?php\nfunction 😀() {}\n");

    typed.replace(&mut client, 1, (10, 11), "");
    assert_eq!(outline_names(&mut client, &path), ["\u{FFFD}"]);

    typed.replace(&mut client, 1, (10, 10), r"\ude01");
    assert_eq!(outline_names(&mut client, &path), ["😁"]);
}

#[test]
fn edits_that_look_like_no_change_are_not_lost() {
    let root = project("emoji_unseen_edit", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let mut typed = Typed::open(&mut client, &path, r"<?php\nfunction \ud800() {}\n");
    assert_eq!(outline_names(&mut client, &path), ["\u{FFFD}"]);

    // 見せる文字はどちらも `U+FFFD` だが、もとの値は変わる。
    typed.replace(&mut client, 1, (9, 10), r"\ud83d");
    assert_eq!(outline_names(&mut client, &path), ["\u{FFFD}"]);

    typed.replace(&mut client, 1, (10, 10), r"\ude01");
    assert_eq!(outline_names(&mut client, &path), ["😁"]);
}

#[test]
fn formatting_does_not_write_half_of_an_emoji() {
    let root = project("emoji_formatting", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let mut typed = Typed::open(&mut client, &path, r"<?php\n\n$a   =   '\ud83d';\n");
    assert_eq!(format_document(&mut client, &path), Value::Null);

    typed.replace(&mut client, 2, (11, 11), r"\ude00");
    let written = formatted_text(&format_document(&mut client, &path));
    assert!(written.contains("$a = '😀';"), "{written}");
    assert!(!written.contains('\u{FFFD}'), "{written}");
}

#[test]
fn lines_away_from_half_of_an_emoji_are_formatted() {
    let root = project("emoji_formatting_away", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    Typed::open(
        &mut client,
        &path,
        r"<?php\n\n$a = '\ud83d';\n$kept = 1;\n$b   =   2;\n",
    );

    let edits = format_document(&mut client, &path);
    let written = formatted_text(&edits);
    assert!(written.contains("$b = 2;"), "{written}");
    assert!(!written.contains('\u{FFFD}'), "{written}");
}

#[test]
fn names_with_half_of_an_emoji_are_not_renamed() {
    let root = project("emoji_rename", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &renames());
    Typed::open(
        &mut client,
        &path,
        r"<?php\nfunction f() {\n    $a\ud83d = 1;\n    $b = 2;\n    return $a\ud83d + $b;\n}\n",
    );

    let reason = client.refusal(&path, (2, 5));
    assert!(
        reason.contains("絵文字の片側だけの文字が残っているので変えられない"),
        "{reason}"
    );

    // 片側を含まない名前は変えられる。片側は 1 つ分と数える。
    let renamed = client.rename(&path, (3, 5), "total");
    assert_eq!(
        renamed_places(&renamed),
        [(3, 5, "total".to_owned()), (4, 18, "total".to_owned())]
    );
}

#[test]
fn methods_with_half_of_an_emoji_are_not_added() {
    let child = "<?php\nclass A extends Base {}\n";
    let root = project("emoji_actions", &[("a.php", child)]);
    let path = root.join("a.php");
    let capabilities = json!({"textDocument": {"codeAction": {
        "codeActionLiteralSupport": {"codeActionKind": {"valueSet": ["quickfix"]}}
    }}});
    let mut client = Client::open(&root, &capabilities);
    client.did_open(&path, child);
    let mut base = Typed::open(
        &mut client,
        &root.join("base.php"),
        r"<?php\nabstract class Base {\n    abstract function run($a = '\ud83d');\n}\n",
    );
    let found = code_actions(&mut client, &path, child, "class", &json!({}));
    assert_eq!(found, json!([]));

    let column = "    abstract function run($a = '".len() as u32 + 1;
    base.replace(&mut client, 2, (column, column), r"\ude00");
    let found = code_actions(&mut client, &path, child, "class", &json!({}));
    assert_eq!(
        kinds_and_titles(&found),
        [("quickfix", "未実装のメソッド `run` を追加")]
    );
    let edits = found[0]["edit"]["changes"][uri(&path)].as_array().unwrap();
    let written: String = edits
        .iter()
        .map(|edit| edit["newText"].as_str().unwrap())
        .collect();
    assert!(written.contains("'😀'"), "{written}");
    assert!(!written.contains('\u{FFFD}'), "{written}");
}

#[test]
fn real_replacement_characters_are_formatted_and_renamed() {
    let text = "<?php\n\n$a\u{FFFD}   =   '\u{FFFD}';\n";
    let root = project("real_replacement", &[("disk.php", text)]);
    let mut client = Client::open(&root, &renames());
    let opened = root.join("opened.php");
    client.did_open(&opened, text);
    for path in [root.join("disk.php"), opened] {
        let written = formatted_text(&format_document(&mut client, &path));
        assert!(written.contains("$a\u{FFFD} = '\u{FFFD}';"), "{written}");
        let renamed = client.rename(&path, (2, 1), "total");
        assert_eq!(renamed_places(&renamed), [(2, 1, "total".to_owned())]);
    }
}

/// 補完の候補が文書に足す文字。`textEdit` と `additionalTextEdits` のもの。
fn inserted(client: &mut Client, path: &Path, (line, column): (usize, usize)) -> Vec<String> {
    let list = client.request("textDocument/completion", &at(path, line, column));
    let items = list["items"].as_array().unwrap().iter();
    items
        .flat_map(|item| {
            let imports = item["additionalTextEdits"].as_array().into_iter().flatten();
            std::iter::once(&item["textEdit"]).chain(imports)
        })
        .map(|edit| edit["newText"].as_str().unwrap().to_owned())
        .collect()
}

/// `name` を足す候補があるか。
fn offers(inserted: &[String], name: &str) -> bool {
    inserted.iter().any(|text| text.contains(name))
}

#[test]
fn variables_with_half_of_an_emoji_are_not_completed() {
    let root = project("emoji_completion_variables", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let mut typed = Typed::open(
        &mut client,
        &path,
        r"<?php\nfunction f() {\n    $ab\ud83d = 1;\n    $abc = 2;\n    $ab\n}\n",
    );
    let found = inserted(&mut client, &path, (4, 7));
    assert!(offers(&found, "abc"), "{found:?}");
    assert!(!offers(&found, "\u{FFFD}"), "{found:?}");

    typed.replace(&mut client, 2, (8, 8), r"\ude00");
    let found = inserted(&mut client, &path, (4, 7));
    assert!(offers(&found, "abc"), "{found:?}");
    assert!(offers(&found, "ab😀"), "{found:?}");
}

#[test]
fn declarations_with_half_of_an_emoji_in_other_documents_are_not_completed() {
    let root = project("emoji_completion_declarations", &[]);
    let path = root.join("a.php");
    let other = root.join("b.php");
    let mut client = Client::open(&root, &json!({}));
    let mut declared = Typed::open(
        &mut client,
        &other,
        r"<?php\nfunction zz\ud83d() {}\nfunction zzz() {}\nclass Zy\ud83d {}\nclass Zyz {}\n",
    );
    Typed::open(&mut client, &path, r"<?php\nzz;\nnew Zy;\n");
    let (function, class) = ((1, 2), (2, 6));

    let found = inserted(&mut client, &path, function);
    assert!(offers(&found, "zzz"), "{found:?}");
    assert!(!offers(&found, "\u{FFFD}"), "{found:?}");
    let found = inserted(&mut client, &path, class);
    assert!(offers(&found, "Zyz"), "{found:?}");
    assert!(!offers(&found, "\u{FFFD}"), "{found:?}");

    // クラスの片側が残る間も、揃った関数は出す。
    declared.replace(&mut client, 1, (12, 12), r"\ude00");
    let found = inserted(&mut client, &path, function);
    assert!(offers(&found, "zz😀"), "{found:?}");
    let found = inserted(&mut client, &path, class);
    assert!(!offers(&found, "\u{FFFD}"), "{found:?}");

    declared.replace(&mut client, 3, (9, 9), r"\ude00");
    let found = inserted(&mut client, &path, class);
    assert!(offers(&found, "Zy😀"), "{found:?}");
}

#[test]
fn names_with_real_replacement_characters_are_completed() {
    let root = project("real_replacement_completion", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(
        &path,
        "<?php\nfunction f() {\n    $ab\u{FFFD} = 1;\n    $ab\n}\n",
    );
    let found = inserted(&mut client, &path, (3, 7));
    assert!(offers(&found, "ab\u{FFFD}"), "{found:?}");
}

#[test]
fn halves_in_other_documents_do_not_stop_formatting() {
    let root = project("emoji_formatting_other", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    Typed::open(&mut client, &root.join("b.php"), r"<?php\n// \ud83d\n");
    client.did_open(&path, "<?php\n\n$a   =   '\u{FFFD}';\n");
    let written = formatted_text(&format_document(&mut client, &path));
    assert!(written.contains("$a = '\u{FFFD}';"), "{written}");
}

#[test]
fn a_huge_content_length_does_not_crash_the_server() {
    let root = project("huge_length", &[]);
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "processId": null, "rootUri": uri(&root), "capabilities": {},
    }})
    .to_string();
    for length in ["18446744073709551615", "9999999999999999"] {
        let mut process = Command::new(env!("CARGO_BIN_EXE_php-taso-lsp"))
            .env_remove("RUST_MIN_STACK")
            .env("TMPDIR", env!("CARGO_TARGET_TMPDIR"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // `take` した入力は、書き終えると閉じる。
        write!(
            process.stdin.take().unwrap(),
            "Content-Length: {}\r\n\r\n{initialize}Content-Length: {length}\r\n\r\n{{}}",
            initialize.len()
        )
        .unwrap();
        // 終わらなければ止め、終了コードがないので失敗する。
        let deadline = Instant::now() + Duration::from_secs(10);
        while process.try_wait().unwrap().is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        process.kill().ok();
        let output = process.wait_with_output().unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        // `shutdown` していないので 1。
        assert_eq!(output.status.code(), Some(1), "{length}: {errors}");
        assert!(String::from_utf8_lossy(&output.stdout).contains(r#""id":1"#));
        assert!(!errors.contains("panicked"), "{length}: {errors}");
        assert!(!errors.contains("allocation"), "{length}: {errors}");
    }
}

#[test]
fn indexing_is_reported_only_when_it_can_be_shown() {
    let root = laravel();
    let user = root.join("app/Mail/Newsletter.php");
    for (supported, accepts) in [(true, true), (true, false), (false, false)] {
        let mut client = Client::open(&root, &json!({"window": {"workDoneProgress": supported}}));
        if supported {
            let asked = client.receive();
            assert_eq!(asked["method"], "window/workDoneProgress/create");
            let mut reply = json!({"jsonrpc": "2.0", "id": asked["id"]});
            if accepts {
                reply["result"] = Value::Null;
            } else {
                reply["error"] = json!({"code": 1, "message": "no"});
            }
            client.write(&reply.to_string());
        }
        // 索引ができるまで待たされる。
        client.hover(&user, (4, 6));
        let reports: Vec<&Value> = client
            .others
            .iter()
            .filter(|message| message["method"] == "$/progress")
            .map(|message| &message["params"]["value"])
            .collect();
        if !accepts {
            assert!(reports.is_empty(), "{reports:?}");
            continue;
        }
        assert_eq!(reports[0]["kind"], "begin");
        assert_eq!(reports[0]["title"], "ワークスペースの索引を作成中");
        assert_eq!(reports.last().unwrap()["kind"], "end");
        let middle = &reports[1..reports.len() - 1];
        assert!(!middle.is_empty());
        for report in middle {
            assert_eq!(report["kind"], "report");
            assert!(report["percentage"].as_u64().unwrap() <= 100);
        }
    }
}

#[test]
fn requests_outside_the_session_are_refused() {
    let root = project("session", &[]);
    let mut client = Client::start();
    let early = client.send("textDocument/hover", &json!({}));
    assert_eq!(client.response(early)["error"]["code"], -32002);
    client.initialize(&root, &json!({}));
    assert_eq!(client.request("shutdown", &Value::Null), Value::Null);
    let late = client.send("textDocument/hover", &json!({}));
    assert_eq!(client.response(late)["error"]["code"], -32600);
    client.notify("exit", &Value::Null);
    assert_eq!(client.exit_code(), Some(0));

    let mut client = Client::open(&root, &json!({}));
    client.notify("exit", &Value::Null);
    assert_eq!(client.exit_code(), Some(1));
}

#[test]
fn a_closed_input_ends_the_server() {
    let mut process = Command::new(env!("CARGO_BIN_EXE_php-taso-lsp"))
        .env_remove("RUST_MIN_STACK")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = String::new();
    let mut stdout = process.stdout.take().unwrap();
    stdout.read_to_string(&mut output).unwrap();
    assert_eq!(output, "");
    assert_eq!(process.wait().unwrap().code(), Some(1));
}

/// 改名を、何でも受け取れる相手。
fn renames() -> Value {
    json!({
        "textDocument": {"rename": {"prepareSupport": true}},
        "workspace": {"workspaceEdit": {
            "documentChanges": true, "resourceOperations": ["create", "rename"]
        }},
    })
}

impl Client {
    /// `ファイル:行:列`。答えの順のまま。
    fn references(&mut self, path: &Path, place: (usize, usize), declaration: bool) -> Vec<String> {
        let mut params = at(path, place.0, place.1);
        params["context"] = json!({"includeDeclaration": declaration});
        let found = self.request("textDocument/references", &params);
        let found = found.as_array().unwrap().iter();
        found
            .map(|location| {
                let uri = location["uri"].as_str().unwrap();
                format!(
                    "{}:{}",
                    uri.rsplit('/').next().unwrap(),
                    start(&location["range"])
                )
            })
            .collect()
    }

    fn rename(&mut self, path: &Path, place: (usize, usize), name: &str) -> Value {
        let mut params = at(path, place.0, place.1);
        params["newName"] = json!(name);
        let id = self.send("textDocument/rename", &params);
        self.response(id)
    }

    /// 改名を断った文。`prepareRename` も同じ文で断ること。
    fn refusal(&mut self, path: &Path, place: (usize, usize)) -> String {
        let refused = self.rename(path, place, "renamed")["error"].clone();
        assert_eq!(refused["code"], REQUEST_FAILED, "{refused}");
        let id = self.send("textDocument/prepareRename", &at(path, place.0, place.1));
        assert_eq!(self.response(id)["error"], refused);
        refused["message"].as_str().unwrap().to_owned()
    }

    /// 利用者に見せた文。
    fn shown(&mut self) -> Vec<String> {
        let messages = std::mem::take(&mut self.others);
        let shown = messages
            .iter()
            .filter(|message| message["method"] == "window/showMessage");
        shown
            .map(|message| message["params"]["message"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn start(range: &Value) -> String {
    format!("{}:{}", range["start"]["line"], range["start"]["character"])
}

#[test]
fn references_include_uncertain_ones_after_certain_ones() {
    let a = "<?php\nclass A { function run() {} }\n(new A)->run();\n";
    let b = "<?php\n$x->run();\n(new A)->run();\n/** @see A::run() */\n";
    let root = project("references", &[("a.php", a), ("b.php", b)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let certain = ["a.php:2:9", "b.php:2:9", "b.php:3:12"];
    // 使った場所からも、宣言の名前からも、docblock の中からも同じ。
    for (path, place) in [
        (&path, (2, 9)),
        (&path, (1, 19)),
        (&root.join("b.php"), (3, 13)),
    ] {
        let found = client.references(path, place, false);
        assert_eq!(found[..3], certain);
        assert_eq!(found[3..], ["b.php:1:4"]);
        let all = client.references(path, place, true);
        assert_eq!(all[0], "a.php:1:19");
        assert_eq!(all[1..], found);
    }
    // 指すものが分からないものと、名前のない所。
    assert_eq!(
        client.references(&root.join("b.php"), (1, 5), true),
        [""; 0]
    );
    assert_eq!(client.references(&path, (0, 0), true), [""; 0]);

    // 編集中の内容から探す。
    client.did_open(&root.join("b.php"), "<?php\n\n\n(new A)->run();\n");
    assert_eq!(
        client.references(&path, (2, 9), false),
        ["a.php:2:9", "b.php:3:9"]
    );
}

#[test]
fn searches_start_from_any_place_a_name_is_written() {
    let text = "<?php
namespace N;
use function N\\helper;
use const N\\LIMIT;
define('N\\NAME', 'x');
const LIMIT = 1;
function helper() { return LIMIT . NAME; }
helper();
class P { public function __construct(private int $size) { echo $size; } function f() { return $this->size; } }
new P(size: 1);
function g() { yield $late = 1; $late; }
";
    let root = project("starts", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let find = |client: &mut Client, needle: &str, skip: usize| {
        let (line, column) = place(text, needle);
        client.references(&path, (line, column + skip), true)
    };
    for (starts, expected) in [
        (
            &[
                ("N\\helper;", 3),
                ("function helper", 10),
                ("helper();\n", 0),
            ][..],
            &["a.php:6:9", "a.php:2:15", "a.php:7:0"][..],
        ),
        (
            &[("N\\LIMIT;", 2), ("LIMIT = 1", 0), ("LIMIT . NAME", 5)],
            &["a.php:5:6", "a.php:3:12", "a.php:6:27"],
        ),
        (
            &[("'N\\NAME", 4), ("NAME; }", 0)],
            &["a.php:4:10", "a.php:6:35"],
        ),
        // 引数とプロパティの両方を宣言している。
        (
            &[("$size)", 1)],
            &["a.php:8:51", "a.php:8:65", "a.php:8:102", "a.php:9:6"],
        ),
        (
            &[("$late =", 0), ("$late;", 1)],
            &["a.php:10:22", "a.php:10:33"],
        ),
    ] {
        for (needle, skip) in starts {
            assert_eq!(find(&mut client, needle, *skip), expected, "{needle}");
        }
    }
}

#[test]
fn highlights_stay_in_the_file() {
    let text = "<?php
class C { use T { run as go; } }
(new C)->run(); (new C)->go(); $x->go(); (new Other)->go();
";
    let root = project(
        "highlights",
        &[
            ("a.php", text),
            (
                "t.php",
                "<?php trait T { function run() {} } (new C)->go();",
            ),
            (
                "d.php",
                "<?php class D { use T { run as other; } } class Other { function go() {} }",
            ),
        ],
    );
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    assert_eq!(client.defined(&path, (1, 18)), [("t.php".into(), 0)]);
    let highlights = client.request("textDocument/documentHighlight", &at(&path, 2, 25));
    let starts: Vec<String> = highlights
        .as_array()
        .unwrap()
        .iter()
        .map(|highlight| start(&highlight["range"]))
        .collect();
    assert_eq!(starts, ["1:18", "1:25", "2:9", "2:25", "2:35"]);
    assert_eq!(
        client.request("textDocument/documentHighlight", &at(&path, 0, 0)),
        json!([])
    );
}

#[test]
fn renaming_a_class_renames_its_file() {
    let class = "<?php\nnamespace N;\nclass Foo {}\n";
    let user = "<?php\nuse N\\Foo;\n/** @var Foo $a */\n$a = new Foo;\n// 😀\n$b = 'N\\Foo';\n";
    let root = project("rename_class", &[("src/Foo.php", class), ("use.php", user)]);
    let (declared, using) = (root.join("src/Foo.php"), root.join("use.php"));
    let edit = |line: u32, column: u32| {
        json!({
            "range": {
                "start": {"line": line, "character": column},
                "end": {"line": line, "character": column + 3},
            },
            "newText": "Bar",
        })
    };
    let warning = "同じ名前で、指すものが分からない 1 か所は変えていません: use.php:6";

    let mut client = Client::open(&root, &renames());
    client.did_open(&using, user);
    let prepared = client.request("textDocument/prepareRename", &at(&using, 1, 7));
    assert_eq!(
        prepared,
        json!({"range": edit(1, 6)["range"], "placeholder": "Foo"})
    );
    let renamed = client.rename(&using, (1, 7), "Bar");
    assert_eq!(
        renamed["result"],
        json!({"documentChanges": [
            {
                "textDocument": {"uri": uri(&declared), "version": null},
                "edits": [edit(2, 6)],
            },
            {
                "textDocument": {"uri": uri(&using), "version": 1},
                "edits": [edit(1, 6), edit(2, 9), edit(3, 9)],
            },
            {
                "kind": "rename",
                "oldUri": uri(&declared),
                "newUri": uri(&root.join("src/Bar.php")),
            },
        ]})
    );
    assert_eq!(client.shown(), [warning]);

    // 受け取れない相手には、ファイルの名前が残ることを知らせる。
    let mut client = Client::open(&root, &json!({}));
    let renamed = client.rename(&declared, (2, 6), "Bar");
    assert_eq!(
        renamed["result"],
        json!({"changes": {
            uri(&declared): [edit(2, 6)],
            uri(&using): [edit(1, 6), edit(2, 9), edit(3, 9)],
        }})
    );
    assert_eq!(
        client.shown(),
        [format!(
            "{warning}\nファイルの名前は変えていません: src/Foo.php → Bar.php"
        )]
    );
}

const COMPOSER: &str = r#"{"autoload": {"psr-4": {"App\\": "app/"}}}"#;

impl Client {
    /// `workspace/willRenameFiles` の応答。
    fn will_rename(&mut self, moves: &[(&Path, &Path)]) -> Value {
        let files: Vec<Value> = moves
            .iter()
            .map(|(from, to)| json!({"oldUri": uri(from), "newUri": uri(to)}))
            .collect();
        let id = self.send("workspace/willRenameFiles", &json!({"files": files}));
        self.response(id)
    }
}

#[test]
fn moving_files_rewrites_their_references() {
    let foo = "<?php\nnamespace App;\nclass Foo extends Near {}\n";
    let user = "<?php\nuse App\\Foo;\n/* 😀 */ new Foo; '\\App\\Foo';\n";
    let root = project(
        "move_files",
        &[
            ("composer.json", COMPOSER),
            ("app/Foo.php", foo),
            ("app/Near.php", "<?php\nnamespace App;\nclass Near {}\n"),
            ("use.php", ""),
        ],
    );
    let (from, to) = (root.join("app/Foo.php"), root.join("app/Models/Bar.php"));
    let using = root.join("use.php");
    let edit = |[line, start, end]: [u32; 3], text: &str| {
        json!({
            "range": {
                "start": {"line": line, "character": start},
                "end": {"line": line, "character": end},
            },
            "newText": text,
        })
    };
    let mut client = Client::open(&root, &renames());
    // 保存していない内容から、移す前のパスで答える。
    client.did_open(&using, user);
    let answer = client.will_rename(&[(&from, &to)]);
    assert_eq!(
        answer["result"],
        json!({"documentChanges": [
            {
                "textDocument": {"uri": uri(&from), "version": null},
                "edits": [
                    edit([1, 10, 13], "App\\Models"),
                    edit([1, 14, 14], "\n\nuse App\\Near;\n"),
                    edit([2, 6, 9], "Bar"),
                ],
            },
            {
                "textDocument": {"uri": uri(&using), "version": 1},
                "edits": [
                    edit([1, 4, 11], "App\\Models\\Bar"),
                    edit([2, 13, 16], "Bar"),
                ],
            },
        ]})
    );
    assert_eq!(
        client.shown(),
        ["同じ名前で、指すものが分からない 1 か所は変えていません: use.php:3"]
    );
    // ディレクトリ。名前が決まらない所へ移すなら、知らせるだけ。
    let answer = client.will_rename(&[(&root.join("app"), &root.join("old"))]);
    assert_eq!(answer["result"], json!({"documentChanges": []}));
    assert_eq!(
        client.shown(),
        ["クラスの名前と参照を変えていないファイルがあります: \
          app/Foo.php（移した先が composer.json の psr-4 にない）、\
          app/Near.php（移した先が composer.json の psr-4 にない）"]
    );
    // PHP に関わらないものと、ファイルでないもの。
    let answer = client.will_rename(&[(&root.join("a.txt"), &root.join("b.txt"))]);
    assert_eq!(answer["result"], json!({"documentChanges": []}));
    let files = json!({"files": [{"oldUri": "untitled:a", "newUri": "untitled:b"}]});
    let answer = client.request("workspace/willRenameFiles", &files);
    assert_eq!(answer, json!({"documentChanges": []}));
    assert_eq!(client.shown(), [""; 0]);
}

/// 索引に入らないファイルに残る名前は、クラスを移しても、改名しても知らせる。
#[test]
fn names_left_outside_the_index_are_shown() {
    let kernel = "<?php\nnamespace App;\nclass Kernel {}\n";
    let root = project(
        "remaining",
        &[
            ("composer.json", COMPOSER),
            ("app/Kernel.php", kernel),
            (
                "app/KernelTest.php",
                "<?php\nnamespace App;\nclass KernelTest {}\n",
            ),
            (
                "bin/console",
                "#!/usr/bin/env php\n<?php\n\nuse App\\Kernel;\n",
            ),
            (
                "config/services.yaml",
                "services:\n    App\\:\n        resource: '../app/'\n    App\\KernelTest: ~\n    App\\Kernel: ~\n",
            ),
            (
                "data.json",
                r#"{"class": "App\\Kernel", "test": "App\\KernelTest"}"#,
            ),
            // PHP の部分は書き換える。
            (
                "resources/views/storage/a.blade.php",
                "<?php use App\\Kernel; ?>\n{{-- App\\Kernel --}}\n{{ App\\Kernel::class }}\n",
            ),
            // 調べないもの。
            ("vendor/a/config.yaml", "App\\Kernel"),
            ("packages/a/vendor/config.yaml", "App\\Kernel"),
            ("node_modules/a.json", "App\\Kernel"),
            ("var/cache/a.xml", "App\\Kernel"),
            ("storage/a", "App\\Kernel"),
            (".git/a", "App\\Kernel"),
            ("README.md", "App\\Kernel"),
            ("binary", "\0App\\Kernel"),
            (
                "large.json",
                &format!("App\\Kernel{}", " ".repeat(1024 * 1024)),
            ),
        ],
    );
    let from = root.join("app/Kernel.php");
    let mut client = Client::open(&root, &renames());
    let left = [
        "コメントや PHP 以外のファイルに残る前の名前 4 か所は変えていません: bin/console:4、\
         config/services.yaml:5、data.json:1、resources/views/storage/a.blade.php:2",
    ];
    let answer = client.will_rename(&[(&from, &root.join("app/Http/Kernel.php"))]);
    let changes = &answer["result"]["documentChanges"];
    assert_eq!(changes.as_array().unwrap().len(), 2, "{answer}");
    assert_eq!(client.shown(), left);
    client.rename(&from, (2, 7), "Core");
    assert_eq!(client.shown(), left);
    // 保存していない内容を見る。
    client.did_open(&root.join("bin/console"), "<?php\n");
    client.rename(&from, (2, 7), "Core");
    let shown = client.shown();
    assert!(
        shown[0].contains("3 か所") && !shown[0].contains("bin/console"),
        "{shown:?}"
    );
}

/// コメントの中の完全な名前は、書き換えた docblock のほかは、残ることを知らせる。
#[test]
fn names_left_in_comments_are_shown() {
    let used = "<?php
// App\\Kernel を使う
# \\App\\Kernel::boot()
/* use App\\Kernel; App\\KernelTest */
/** 起動は App\\Kernel で行う。
 * @see \\App\\Kernel
 * @param \\App\\Kernel $a */
function f($a) { return ['App\\Kernel', new App\\Kernel]; } // Kernel
";
    let root = project(
        "commented",
        &[
            ("composer.json", COMPOSER),
            (
                "app/Kernel.php",
                "<?php\nnamespace App;\n// App\\Kernel\nclass Kernel {}\n",
            ),
            ("use.php", used),
            ("vendor/a.php", "<?php\n// App\\Kernel\n"),
        ],
    );
    let from = root.join("app/Kernel.php");
    let mut client = Client::open(&root, &renames());
    let left = "コメントや PHP 以外のファイルに残る前の名前 4 か所は変えていません: \
                app/Kernel.php:3、use.php:2、use.php:3、use.php:4";
    client.will_rename(&[(&from, &root.join("app/Http/Kernel.php"))]);
    let shown = client.shown().join("\n");
    // docblock の文章は、指すものが分からない名前として知らせる。
    assert!(
        shown.contains(left) && shown.contains(": use.php:5、use.php:8"),
        "{shown}"
    );
    client.rename(&from, (3, 7), "Core");
    let shown = client.shown().join("\n");
    assert!(
        shown.contains(left) && shown.contains(": use.php:5、use.php:8"),
        "{shown}"
    );
}

/// 名前空間ごとの指定は、そこにクラスが残らなくなるときだけ知らせる。
#[test]
fn namespaces_left_empty_are_shown() {
    let class =
        |namespace: &str, name: &str| format!("<?php\nnamespace {namespace};\nclass {name} {{}}\n");
    let root = project(
        "emptied",
        &[
            ("composer.json", COMPOSER),
            (
                "app/Service/Mail/Sender.php",
                &class("App\\Service\\Mail", "Sender"),
            ),
            ("app/Service/Clock.php", &class("App\\Service", "Clock")),
            ("app/Other.php", &class("App", "Other")),
            (
                "config/services.yaml",
                "App\\: ~\nApp\\Service\\: ~\nApp\\Service\\Mail\\: ~\n",
            ),
        ],
    );
    let mut client = Client::open(&root, &renames());
    let mut shown = |from: &str, to: &str| {
        client.will_rename(&[(&root.join(from), &root.join(to))]);
        client.shown()
    };
    let left = "コメントや PHP 以外のファイルに残る前の名前";
    assert_eq!(shown("app/Service/Clock.php", "app/Clock.php"), [""; 0]);
    assert_eq!(
        shown("app/Service/Mail", "app/Mail"),
        [format!(
            "{left} 1 か所は変えていません: config/services.yaml:3"
        )]
    );
    assert_eq!(
        shown("app/Service", "app/Domain"),
        [format!(
            "{left} 2 か所は変えていません: config/services.yaml:2、config/services.yaml:3"
        )]
    );
    // 中へ移すなら、外側の名前空間は残る。
    assert_eq!(
        shown("app/Service", "app/Service/Inner"),
        [format!(
            "{left} 1 か所は変えていません: config/services.yaml:3"
        )]
    );
}

/// 移した後に尋ねられたら、一部だけの編集を答えずに、答えられないことを知らせる。
#[test]
fn files_already_moved_are_not_rewritten() {
    let root = project(
        "moved_already",
        &[
            ("composer.json", COMPOSER),
            ("app/Foo.php", "<?php\nnamespace App;\nclass Foo {}\n"),
            ("use.php", "<?php\nnew App\\Foo;\n"),
        ],
    );
    let (from, to) = (root.join("app/Foo.php"), root.join("app/Bar.php"));
    let mut client = Client::open(&root, &renames());
    client.hover(&root.join("use.php"), (1, 9));
    fs::rename(&from, &to).unwrap();
    // 変更をまだ知らせていない。
    let answer = client.will_rename(&[(&from, &to)]);
    assert_eq!(answer["error"]["code"], REQUEST_FAILED, "{answer}");
    client.file_changed(&from, 3);
    client.file_changed(&to, 1);
    let answer = client.will_rename(&[(&from, &to)]);
    assert_eq!(answer["result"], json!({"documentChanges": []}));
    assert_eq!(
        client.shown(),
        ["クラスの名前と参照を変えていないファイルがあります: \
          app/Foo.php（移す前のファイルが索引にない）"]
    );
}

/// 編集を当てて移し、変更を知らせた後も、続けて移せること。
#[test]
fn files_can_be_moved_again() {
    let class = "<?php\nnamespace App;\nclass Foo {}\n";
    let root = project(
        "move_again",
        &[
            ("composer.json", COMPOSER),
            ("app/Foo.php", class),
            ("use.php", "<?php\nnew App\\Foo;\n"),
        ],
    );
    let using = root.join("use.php");
    let mut client = Client::open(&root, &renames());
    let mut from = root.join("app/Foo.php");
    for (to, used) in [
        ("app/A/Foo.php", "A\\Foo"),
        ("app/B/Foo.php", "B\\Foo"),
        ("app/Foo.php", "Foo"),
    ] {
        let to = root.join(to);
        let answer = client.will_rename(&[(&from, &to)]);
        for change in answer["result"]["documentChanges"].as_array().unwrap() {
            let path = [&from, &using]
                .into_iter()
                .find(|p| uri(p) == change["textDocument"]["uri"]);
            let path = path.unwrap();
            let mut text = fs::read_to_string(path).unwrap();
            for edit in change["edits"].as_array().unwrap().iter().rev() {
                let offset = |place: &Value| {
                    let line = usize::try_from(place["line"].as_u64().unwrap()).unwrap();
                    let before: usize = text.split_inclusive('\n').take(line).map(str::len).sum();
                    before + usize::try_from(place["character"].as_u64().unwrap()).unwrap()
                };
                let range = offset(&edit["range"]["start"])..offset(&edit["range"]["end"]);
                text.replace_range(range, edit["newText"].as_str().unwrap());
            }
            fs::write(path, text).unwrap();
        }
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(&from, &to).unwrap();
        for (path, kind) in [(&from, 3), (&to, 1), (&using, 2)] {
            client.file_changed(path, kind);
        }
        assert_eq!(
            fs::read_to_string(&using).unwrap(),
            format!("<?php\nnew App\\{used};\n")
        );
        from = to;
    }
    assert_eq!(fs::read_to_string(&from).unwrap(), class);
    assert_eq!(client.shown(), [""; 0]);
}

#[test]
fn renaming_tells_what_is_left() {
    let uses: String = (0..7).map(|_| "$x->run();\n").collect();
    let text =
        format!("<?php\nclass A extends Lost {{ function run() {{ $a = 1; $a; }} }}\n{uses}");
    let root = project("rename_left", &[("a.php", &text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &renames());
    let renamed = client.rename(&path, place(&text, "run()"), "go");
    let changes = &renamed["result"]["documentChanges"];
    assert_eq!(changes.as_array().unwrap().len(), 1);
    assert_eq!(changes[0]["edits"].as_array().unwrap().len(), 1);
    assert_eq!(
        client.shown(),
        [
            "同じ名前で、指すものが分からない 7 か所は変えていません: a.php:3、a.php:4、a.php:5、a.php:6、a.php:7、ほか 2 件\n\
          Lost が見つからないので、上書きの関係を確かめられませんでした"
        ]
    );
    // 残るものがなければ、何も見せない。`$` は、付けても付けなくてもよい。
    for name in ["$b", "b"] {
        let renamed = client.rename(&path, place(&text, "$a;"), name);
        let edits = &renamed["result"]["documentChanges"][0]["edits"];
        assert_eq!(edits.as_array().unwrap().len(), 2);
        assert_eq!(edits[0]["newText"], "b");
        assert_eq!(edits[0]["range"]["start"]["character"], 41);
    }
    assert_eq!(client.shown(), [""; 0]);
}

/// 相手の `locale` で文の言語が決まる。扱わない言語と、伝えられないときは英語。
#[test]
fn messages_follow_the_locale() {
    let uses = "$x->run();\n".repeat(7);
    let text =
        format!("<?php\nclass A extends Lost {{ function run() {{}} }}\nstrlen('');\n{uses}");
    let root = project("locale", &[("a.php", &text), ("b.php", "<?php\nf(1;\n")]);
    let path = root.join("a.php");
    let capabilities = json!({"window": {"workDoneProgress": true}});
    let english = [
        "Indexing workspace",
        "Expected `)`",
        "Not renamed because it is unclear what they refer to (7): \
         a.php:4, a.php:5, a.php:6, a.php:7, a.php:8, and 2 more\n\
         Overrides could not be checked because these were not found: Lost",
        "Cannot rename because strlen, which is outside the project, would also change \
         (a built-in PHP declaration)",
        "Class names and references were not updated for some files: \
         gone.php (the original file is not indexed)",
        "Unsupported request: a/b",
    ];
    let japanese = [
        "ワークスペースの索引を作成中",
        "`)` がありません",
        "同じ名前で、指すものが分からない 7 か所は変えていません: \
         a.php:4、a.php:5、a.php:6、a.php:7、a.php:8、ほか 2 件\n\
         Lost が見つからないので、上書きの関係を確かめられませんでした",
        "プロジェクトの外の strlen も変えることになるので変えられない（PHP の標準の宣言）",
        "クラスの名前と参照を変えていないファイルがあります: \
         gone.php（移す前のファイルが索引にない）",
        "扱わない要求: a/b",
    ];
    for (locale, expected) in [
        (None, english),
        (Some("fr-FR"), english),
        (Some("en-US"), english),
        (Some("ja"), japanese),
        (Some("ja-JP"), japanese),
    ] {
        let mut client = Client::start();
        client.initialize_in(locale, &root, &capabilities);
        let asked = client.receive();
        assert_eq!(asked["method"], "window/workDoneProgress/create");
        let reply = json!({"jsonrpc": "2.0", "id": asked["id"], "result": null});
        client.write(&reply.to_string());
        let report = client.request(
            "textDocument/diagnostic",
            &json!({"textDocument": {"uri": uri(&root.join("b.php"))}}),
        );
        assert_eq!(report["items"][0]["message"], expected[1]);
        let progress = client.others.iter().find_map(|sent| {
            let title = sent["params"]["value"]["title"].as_str();
            title.map(str::to_owned)
        });
        assert_eq!(progress.as_deref(), Some(expected[0]));
        client.shown();
        client.rename(&path, place(&text, "run()"), "go");
        assert_eq!(client.shown(), [expected[2]]);
        assert_eq!(client.refusal(&path, place(&text, "strlen")), expected[3]);
        client.will_rename(&[(&root.join("gone.php"), &root.join("new.php"))]);
        assert_eq!(client.shown(), [expected[4]]);
        let id = client.send("a/b", &json!({}));
        assert_eq!(client.response(id)["error"]["message"], expected[5]);
    }
}

#[test]
fn renaming_is_refused_with_a_reason() {
    let text = "<?php
namespace App\\Models;
use App\\Models\\Post as Article;
trait T { function run() {} }
class Post extends \\V { use T { run as go; } function __toString() { $this->go(); $x->run(); return self::class; } function mine() {} }
/** @param Article $a */ function f(Article $a) {}
strlen('');
";
    let vendor = "<?php class V { function outer() {} } (new V)->outer();";
    let root = project("refused", &[("a.php", text), ("vendor/v.php", vendor)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &renames());
    for (needle, skip, reason) in [
        (
            "go();",
            1,
            "go は App\\Models\\T::run の別の書き方なので、ここからは名前を変えられない",
        ),
        (
            "self::",
            0,
            "self は App\\Models\\Post の別の書き方なので、ここからは名前を変えられない",
        ),
        (
            "Article;",
            0,
            "Article は App\\Models\\Post の別の書き方なので、ここからは名前を変えられない",
        ),
        (
            "Article $a) {",
            0,
            "Article は App\\Models\\Post の別の書き方なので、ここからは名前を変えられない",
        ),
        (
            "Article $a */",
            0,
            "Article は App\\Models\\Post の別の書き方なので、ここからは名前を変えられない",
        ),
        ("Models\\Post", 0, "名前空間の名前は変えられない"),
        (
            "$this",
            0,
            "$this は、PHP が意味を決めている名前なので変えられない",
        ),
        (
            "run(); return",
            0,
            "run の指すものが分からないので変えられない",
        ),
        (
            "__toString",
            0,
            "__toString は、PHP が意味を決めている名前なので変えられない",
        ),
        (
            "strlen",
            0,
            "プロジェクトの外の strlen も変えることになるので変えられない（PHP の標準の宣言）",
        ),
    ] {
        let (line, column) = place(text, needle);
        assert_eq!(client.refusal(&path, (line, column + skip)), reason);
    }
    let outer = client.refusal(
        &root.join("vendor/v.php"),
        (0, vendor.find("outer").unwrap()),
    );
    assert!(
        outer.starts_with("プロジェクトの外の V::outer も"),
        "{outer}"
    );

    // 新しい名前で決まるもの。
    for (name, reason) in [
        ("1a", "1a は、PHP の名前として使えない"),
        ("run", "App\\Models\\T::run は、すでに使われている"),
    ] {
        let refused = client.rename(&path, place(text, "mine()"), name);
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.starts_with(reason), "{message}");
    }
    // 名前のない所では、始めさせない。
    assert_eq!(
        client.request("textDocument/prepareRename", &at(&path, 0, 0)),
        Value::Null
    );
    assert_eq!(client.shown(), [""; 0]);
}

#[test]
fn definitions_of_the_surrounding_class_and_names_in_docblocks() {
    let text = "<?php
namespace N;
class Base { const X = 1; function __construct() {} }
#[\\Attribute]
class Mark {}
/**
 * @method Base make()
 * @see Child::own()
 * @see Child::$all
 */
#[Mark]
class Child extends Base {
    /** @var Base[] about Mark */
    public $all;
    /** @param Mark $x @return self */
    function own($x): static { $this->all; new parent; self::X; new static; }
    function other(): self { return new class { function f(): self { return $this; } }; }
}
trait T { function f(): self { return $this; } }
new Base;
";
    let root = project("surrounding", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    for (needle, skip, expected) in [
        ("static {", 0, Some(11)),
        ("$this->all", 0, Some(11)),
        ("parent;", 0, Some(2)),
        ("self::X", 0, Some(11)),
        ("static;", 0, Some(11)),
        ("self { return new class", 0, Some(11)),
        // 無名クラスには、名前がない。
        ("self { return $this; } }; }", 0, None),
        ("$this; } }; }", 0, None),
        ("self { return $this; } }\n", 0, Some(18)),
        ("$this; } }\n", 0, Some(18)),
        // コンストラクターではなく、クラス。
        ("Base;", 0, Some(2)),
        ("Mark]", 0, Some(4)),
        ("Base make", 0, Some(2)),
        ("Child::own", 0, Some(11)),
        ("own()", 1, Some(15)),
        ("$all\n", 1, Some(13)),
        ("Base[]", 4, Some(2)),
        ("Mark $x", 0, Some(4)),
        // 実際の宣言のないメンバーと、文章の中の名前。
        ("make()", 0, None),
        ("Mark */", 0, None),
    ] {
        let (line, column) = place(text, needle);
        let expected: Vec<_> = expected
            .map(|line| ("a.php".to_owned(), line))
            .into_iter()
            .collect();
        assert_eq!(
            client.defined(&path, (line, column + skip)),
            expected,
            "{needle}"
        );
    }
    assert_eq!(
        client.hover(&path, place(text, "$this->all")),
        "$this: N\\Child"
    );
    assert_eq!(client.hover(&path, place(text, "Mark $x")), "class N\\Mark");
}

/// 実際の宣言がなくても、書いてある所には答えられる。どこで宣言しているかは分からないので、改名はしない。
#[test]
fn members_written_only_in_docblocks_are_shown() {
    let text = "<?php
/**
 * @see Date::addMonth()
 * @method $this addMonth(int $value = 1) 1 か月足す
 * @method static Date tomorrow(array $a = [1, (2)],
 *     $b = null)
 * @method int real()
 * @property int $year
 */
class Date { function real() {} }
class Later extends Date {}
/** @method static addMonth() */
class Other {}
function f(Later $a, Date|Other $b, Date|null $c) {
    $a->addMonth()->year;
    Date::tomorrow(); $a->real(); $b->addMonth(); $c?->addMonth(2);
}
";
    let root = project("documented", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    for (needle, line, hover) in [
        (
            "addMonth()->",
            3,
            "Date::addMonth(int $value = 1): static\n\n1 か月足す",
        ),
        ("year;", 7, "Date::$year: int"),
        (
            "tomorrow();",
            4,
            "Date::tomorrow(array $a = [1, (2)], $b = null): Date",
        ),
        (
            "addMonth(2)",
            3,
            "Date::addMonth(int $value = 1): static\n\n1 か月足す",
        ),
        ("real(); $b", 9, "Date::real(): int"),
    ] {
        let at = place(text, needle);
        assert_eq!(client.defined(&path, at), [("a.php".into(), line)]);
        assert_eq!(client.hover(&path, at), hover);
    }
    // どちらのものか決まらない。
    let unknown = place(text, "addMonth(); $c");
    assert_eq!(client.defined(&path, unknown), []);
    assert_eq!(client.hover(&path, unknown), "");
    let (line, column) = place(text, "year;");
    let asked = client.send("textDocument/prepareRename", &at(&path, line, column));
    assert_eq!(client.response(asked)["error"]["code"], REQUEST_FAILED);
}

#[test]
fn names_in_attributes_are_answered() {
    let text = "<?php
namespace N;
class Requirement { const ID = '[0-9]+'; }
#[\\Attribute]
class Route { function __construct(string $path, array $requirements = []) {} }
class Page {
    const HOME = '/';
    #[Route(self::HOME . '{id}', requirements: ['id' => Requirement::ID])]
    function show() { return Requirement::ID; }
}
";
    let root = project("attributes", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    for (needle, line) in [
        ("HOME .", 6),
        ("self::HOME", 5),
        ("ID])", 2),
        ("Requirement::ID]", 2),
    ] {
        let found = client.defined(&path, place(text, needle));
        assert_eq!(found, [("a.php".to_owned(), line)], "{needle}");
    }
    let constant = place(text, "ID])");
    assert_eq!(client.hover(&path, constant), "N\\Requirement::ID: string");
    let used = client.references(&path, constant, false);
    assert_eq!(used.len(), 2, "{used:?}");
    let (line, column) = constant;
    let highlights = client.request("textDocument/documentHighlight", &at(&path, line, column));
    assert_eq!(highlights.as_array().unwrap().len(), 3);
    let renamed = client.rename(&path, constant, "NUMBER");
    assert_eq!(renamed.to_string().matches("NUMBER").count(), 3);
}

/// 定義の場所の、パスと、そこから行の終わりまで。
fn pointed_texts(found: &Value) -> Vec<(PathBuf, String)> {
    let locations = found.as_array().unwrap().iter();
    let texts = locations.map(|location| {
        let path = location["uri"].as_str().unwrap().strip_prefix("file://");
        let path = PathBuf::from(path.unwrap());
        let start = &location["range"]["start"];
        let at = |key: &str| usize::try_from(start[key].as_u64().unwrap()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let line = text.lines().nth(at("line")).unwrap();
        (path, line[at("character")..].to_owned())
    });
    texts.collect()
}

#[test]
fn declarations_of_php_are_opened_as_files() {
    let text = "<?php
strlen('');
new ArrayObject;
(new RuntimeException)->getMessage();
JSON_THROW_ON_ERROR;
PDO::ATTR_ERRMODE;
new DOMDocument()->ownerDocument;
new Dom\\Element;
str_contains('', '');
new Stringable;
gone();
RoundingMode::HalfEven;
";
    let polyfill = "<?php
function str_contains() {}
class Stringable {}
";
    let root = project("php_files", &[("a.php", text), ("polyfill.php", polyfill)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    for (needle, file, expected) in [
        ("strlen", "Core/Core.php", "strlen(string $string): int"),
        ("ArrayObject", "SPL/SPL.php", "ArrayObject implements"),
        ("getMessage", "Core/Core_c.php", "getMessage(): string"),
        ("JSON_THROW", "json/json.php", "JSON_THROW_ON_ERROR'"),
        ("ATTR_ERRMODE", "PDO/PDO.php", "ATTR_ERRMODE = 3;"),
        ("ownerDocument", "dom/dom_c.php", "$ownerDocument;"),
        ("Element;", "dom/dom_n.php", "Element extends"),
        ("HalfEven", "standard/standard_10.php", "HalfEven;"),
        // プロジェクトの宣言があれば、そちらだけ。
        ("str_contains", "polyfill.php", "str_contains() {}"),
        ("Stringable", "polyfill.php", "Stringable {}"),
    ] {
        let found = pointed_texts(&client.definition(&path, place(text, needle)));
        let [(file_found, text_found)] = &found[..] else {
            panic!("{needle}: {found:?}");
        };
        assert!(file_found.ends_with(file), "{needle}: {file_found:?}");
        assert!(text_found.starts_with(expected), "{needle}: {text_found}");
    }
    assert_eq!(client.defined(&path, place(text, "gone")), []);

    // 開いても、宣言は二重にならない。
    let mut found = pointed_texts(&client.definition(&path, place(text, "getMessage")));
    let file = found.remove(0).0;
    let source = fs::read_to_string(&file).unwrap();
    client.did_open(&file, &source);
    let (line, column) = place(&source, "class ErrorException extends Exception");
    let places = [
        (&path, place(text, "getMessage")),
        (&file, place(&source, "getMessage()")),
        (
            &file,
            (line, column + "class ErrorException extends ".len()),
        ),
    ];
    for (path, place) in places {
        assert_eq!(client.definition(path, place).as_array().unwrap().len(), 1);
    }
    let candidates = client.request("textDocument/completion", &at(&path, 2, 15));
    let labels = candidates["items"].as_array().unwrap().iter();
    let same = labels.filter(|item| item["label"] == "ArrayObject");
    assert_eq!(same.count(), 1);

    // どの名前も、変えられない。
    for (needle, skip) in [
        ("class ErrorException", 6),
        ("getMessage()", 0),
        ("$message = ", 0),
    ] {
        let (line, column) = place(&source, needle);
        let reason = client.refusal(&file, (line, column + skip));
        assert!(reason.contains("PHP の標準の宣言"), "{needle}: {reason}");
    }
    client.did_close(&file);
    assert_eq!(
        client.hover(&path, place(text, "getMessage")),
        "Exception::getMessage(): string"
    );
}

const REPOSITORIES: &str = "<?php
interface Repository { function find(); }
interface UserRepository extends Repository {}
interface Unused { function none(); }
abstract class Base { function find() { return 1; } abstract function save(); }
trait Saves { function save() {} abstract function find(); private function own() {} }
class Users extends Base implements UserRepository { use Saves; }
class CachedUsers extends Users { function find() {} private function hidden() {} }
class Posts implements Repository { use Finds { look as find; } }
trait Finds { function look() {} }
enum Fixed implements Repository { case A; function find() {} }
class Hiding extends CachedUsers { function hidden() {} static function make() { return new static; } }
class Making extends Hiding { static function make() { parent::make(); static::make(); } }
";

/// 実装の、書かれている行の番号と、名前の列から後の 1 語。
fn implemented(client: &mut Client, path: &Path, place: (usize, usize)) -> Vec<String> {
    let found = client.request("textDocument/implementation", &at(path, place.0, place.1));
    let texts = pointed_texts(&found).into_iter().map(|(_, text)| text);
    let lines = found.as_array().unwrap().iter();
    lines
        .zip(texts)
        .map(|(location, text)| {
            let word = text.split(|c: char| !c.is_alphanumeric()).next().unwrap();
            format!("{} {word}", location["range"]["start"]["line"])
        })
        .collect()
}

#[test]
fn implementations_are_found_below() {
    let used = "<?php
class Service {
    function __construct(private UserRepository $users, private Repository $all, private Unused $unused) {}
    function run(Users|Posts $either, Base $base, ?Making $making) {
        $this->users->find();
        $this->all?->find();
        $this->unused->none();
        $either->find();
        $base->save();
        $making?->make();
        Hiding::make();
        $this->users->find(...);
        $this->gone->find();
        $making->hidden();
    }
}
";
    let root = project(
        "implementations",
        &[("a.php", REPOSITORIES), ("b.php", used)],
    );
    let (declared, using) = (root.join("a.php"), root.join("b.php"));
    let mut client = Client::open(&root, &json!({}));
    for (path, text, needle, skip, expected) in [
        // クラス。間のインターフェースは除き、間接のものを含める。
        (
            &declared,
            REPOSITORIES,
            "Repository {",
            0,
            "6 Users,7 CachedUsers,8 Posts,10 Fixed,11 Hiding,12 Making",
        ),
        (
            &declared,
            REPOSITORIES,
            "UserRepository extends",
            0,
            "6 Users,7 CachedUsers,11 Hiding,12 Making",
        ),
        (
            &declared,
            REPOSITORIES,
            "Base {",
            0,
            "6 Users,7 CachedUsers,11 Hiding,12 Making",
        ),
        (&declared, REPOSITORIES, "Finds {", 0, "8 Posts"),
        // 下に何もなければ、具体的なものだけが自分自身。
        (&declared, REPOSITORIES, "Posts implements", 0, "8 Posts"),
        (&declared, REPOSITORIES, "Unused {", 0, ""),
        // メソッド。継承した中身と、トレイトの別名を含める。
        (
            &declared,
            REPOSITORIES,
            "find();",
            0,
            "4 find,7 find,9 look,10 find",
        ),
        (&declared, REPOSITORIES, "none()", 0, ""),
        (&declared, REPOSITORIES, "find() { return", 0, "7 find"),
        (&declared, REPOSITORIES, "save(); }", 0, "5 save"),
        (
            &declared,
            REPOSITORIES,
            "abstract function find();",
            18,
            "4 find,7 find",
        ),
        (&declared, REPOSITORIES, "look() {}", 0, "9 look"),
        // `private` は上書きできない。
        (&declared, REPOSITORIES, "hidden() {} }", 0, "7 hidden"),
        (&declared, REPOSITORIES, "parent::make", 8, "11 make"),
        (&declared, REPOSITORIES, "static::make", 8, "12 make"),
        // 呼び出しでは、値の型より下だけ。
        (&using, used, "users->find();", 7, "4 find,7 find"),
        (&using, used, "find(...)", 0, "4 find,7 find"),
        (
            &using,
            used,
            "all?->find",
            6,
            "4 find,7 find,9 look,10 find",
        ),
        (&using, used, "unused->none", 8, ""),
        (&using, used, "base->save", 6, "5 save"),
        (&using, used, "making?->make", 9, "12 make"),
        (&using, used, "Hiding::make", 8, "11 make"),
        (&using, used, "Hiding::make", 0, "12 Making"),
        (&using, used, "this->users", 1, "1 Service"),
        // 分からないものと、実装のないもの。
        (&using, used, "either->find", 8, ""),
        (&using, used, "gone->find", 6, ""),
        (&using, used, "users->find();", 0, ""),
        (&using, used, "function run", 0, ""),
    ] {
        let (line, column) = place(text, needle);
        let found = implemented(&mut client, path, (line, column + skip));
        assert_eq!(found.join(","), expected, "{needle}");
    }
}

#[test]
fn implementations_are_at_their_current_places() {
    let root = project(
        "moved_implementations",
        &[
            ("a.php", "<?php\ninterface I { function m(); }\n"),
            ("b.php", "<?php\nclass B implements I { function m() {} }\n"),
        ],
    );
    let path = root.join("a.php");
    let mut client = Client::open(
        &root,
        &json!({"textDocument": {"implementation": {"linkSupport": true}}}),
    );
    client.hover(&path, (1, 10));
    // 知らせなしに変わったファイルも、いまの位置で答える。
    let text = "<?php\n\n\nclass B implements I { function m() {} }\n";
    fs::write(root.join("b.php"), text).unwrap();
    for (column, before) in [(10, "class "), (23, "class B implements I { function ")] {
        let found = client.request("textDocument/implementation", &at(&path, 1, column));
        let range = |line: usize, start: usize| {
            json!({
                "start": {"line": line, "character": start},
                "end": {"line": line, "character": start + 1},
            })
        };
        assert_eq!(
            found,
            json!([{
                "originSelectionRange": range(1, column),
                "targetUri": uri(&root.join("b.php")),
                "targetRange": range(3, before.len()),
                "targetSelectionRange": range(3, before.len()),
            }])
        );
    }
    // `definition` は宣言していないので、`Location` のまま。
    assert_eq!(client.defined(&path, (1, 10)), [("a.php".into(), 1)]);
}

#[test]
fn implementations_go_through_declarations_of_php() {
    let text = "<?php
class Items extends ArrayObject { function count(): int { return 0; } }
class Failed extends RuntimeException {}
function f(Countable $all, Throwable $error) { $all->count(); $error->getMessage(); }
";
    let root = project("php_implementations", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let mut ask = |needle: &str, skip: usize| {
        let (line, column) = place(text, needle);
        let params = at(&path, line, column + skip);
        pointed_texts(&client.request("textDocument/implementation", &params))
    };
    // プロジェクトのものが先。
    for (needle, skip, own, builtin) in [
        ("Countable", 0, "Items extends", "ArrayObject implements"),
        ("all->count", 5, "count(): int { return 0", "count()"),
        ("Throwable", 0, "Failed extends", "RuntimeException extends"),
    ] {
        let found = ask(needle, skip);
        assert!(
            found[0].0 == path && found[0].1.starts_with(own),
            "{found:?}"
        );
        let rest = &found[1..];
        assert!(rest.iter().all(|(file, _)| *file != path), "{found:?}");
        assert!(
            rest.iter().any(|(_, text)| text.starts_with(builtin)),
            "{found:?}"
        );
    }
    // 上書きのないものは、受け継いだ宣言だけ。
    let found = ask("error->getMessage", 7);
    assert!(!found.is_empty() && found.iter().all(|(_, text)| text.starts_with("getMessage")));
}

#[test]
fn long_searches_of_implementations_can_be_cancelled() {
    let classes: String = (0..3000)
        .map(|n| {
            format!(
                "class C{n} extends P{n} implements I {{}}\nclass P{n} {{ function m() {{}} }}\n"
            )
        })
        .collect();
    let text = format!("<?php\ninterface I {{ function m(); }}\n{classes}");
    let root = project("many_implementations", &[("a.php", &text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.hover(&path, (1, 10));
    let params = at(&path, 1, 23);
    let search = client.send("textDocument/implementation", &params);
    let cancelled = client.send("textDocument/implementation", &params);
    client.notify("$/cancelRequest", &json!({"id": cancelled}));
    assert_eq!(
        client.response(cancelled)["error"]["code"],
        REQUEST_CANCELLED
    );
    let found = client.response(search);
    assert_eq!(found["result"].as_array().unwrap().len(), 3000);
}

/// 検索に時間のかかるプロジェクト。どのファイルも `A::run` を 1 回使う。
fn heavy(name: &str, files: usize) -> PathBuf {
    let body = "$a = [1, 2, 3]; foreach ($a as $b) { $c = $b + 1; if ($c) { $a[] = $c; } }\n";
    let used = format!("<?php\n(new A)->run();\n{}", body.repeat(200));
    let names: Vec<String> = (0..files).map(|number| format!("u{number}.php")).collect();
    let mut sources = vec![("a.php", "<?php\nclass A { function run() {} }\n")];
    sources.extend(names.iter().map(|name| (&**name, &*used)));
    project(name, &sources)
}

#[test]
fn long_searches_do_not_delay_other_requests() {
    let root = heavy("long_search", 400);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.hover(&path, (1, 6));
    let mut params = at(&path, 1, 19);
    params["context"] = json!({"includeDeclaration": false});

    let search = client.send("textDocument/references", &params);
    // 応答のスレッドより多く頼んでも、詰まらない。
    let cancelled: Vec<i64> = (0..3)
        .map(|_| client.send("textDocument/references", &params))
        .collect();
    for id in &cancelled {
        client.notify("$/cancelRequest", &json!({"id": id}));
        assert_eq!(client.response(*id)["error"]["code"], REQUEST_CANCELLED);
    }
    assert_eq!(client.hover(&path, (1, 6)), "class A");
    assert_eq!(client.defined(&path, (1, 6)), [("a.php".into(), 1)]);
    assert!(
        client.others.iter().all(|message| message["id"] != search),
        "検索が先に終わった"
    );
    let found = client.response(search);
    assert_eq!(found["result"].as_array().unwrap().len(), 400);
}

#[test]
fn searches_follow_edits_made_while_they_run() {
    let root = heavy("edited_search", 200);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &renames());
    client.hover(&path, (1, 6));
    let mut params = at(&path, 1, 19);
    params["context"] = json!({"includeDeclaration": false});
    params["newName"] = json!("go");

    // ほかのファイルの変更は、答えに入れる。
    let search = client.send("textDocument/references", &params);
    let renaming = client.send("textDocument/rename", &params);
    client.did_open(&root.join("new.php"), "<?php\n(new A)->run(); $x->run();\n");
    let found = client.response(search);
    assert_eq!(found["result"].as_array().unwrap().len(), 202);
    let changes = client.response(renaming);
    let changes = changes["result"]["documentChanges"].as_array().unwrap();
    assert_eq!(changes.len(), 202);
    // 作り直しても、知らせるのは 1 回。
    assert_eq!(client.shown().len(), 1);

    // 尋ねたファイルの変更なら、尋ね直してもらう。
    let search = client.send("textDocument/rename", &params);
    client.did_open(&path, "<?php\n\nclass A { function run() {} }\n");
    assert_eq!(client.response(search)["error"]["code"], CONTENT_MODIFIED);
    assert_eq!(client.shown(), [""; 0]);
}

#[test]
fn a_file_that_disappeared_is_reported() {
    let root = project(
        "disappeared",
        &[("a.php", "<?php\nclass A {}\n"), ("b.php", "<?php new A;")],
    );
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.hover(&path, (1, 6));
    fs::remove_file(root.join("b.php")).unwrap();
    let mut params = at(&path, 1, 6);
    params["context"] = json!({"includeDeclaration": false});
    let id = client.send("textDocument/references", &params);
    let error = client.response(id)["error"].clone();
    assert_eq!(error["code"], REQUEST_FAILED);
    assert!(error["message"].as_str().unwrap().contains("b.php"));
}

/// 名前の位置から、指すもの。
#[derive(Default)]
struct Symbols(HashMap<usize, Symbol>);

impl Observer for Symbols {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        if let Some(symbol) = symbol {
            self.0.insert(range.start as usize, symbol.clone());
        }
    }
}

/// 索引にある、ソースのある宣言。
fn declared(index: &Index, symbol: &Symbol) -> Vec<Location> {
    let classes = |name: &str| index.classes(name).collect::<Vec<_>>();
    let found: Vec<(Option<&Path>, TextRange)> = match symbol {
        Symbol::Class(name) => classes(name).iter().map(|(p, c)| (*p, c.range)).collect(),
        Symbol::Function(name) => index.functions(name).map(|(p, f)| (p, f.range)).collect(),
        Symbol::GlobalConstant(name) => index.constants(name).map(|(p, c)| (p, c.range)).collect(),
        Symbol::Method { class, name } => (classes(class).iter())
            .filter_map(|(path, class)| {
                let mut methods = class.methods.iter();
                let method = methods.find(|m| m.name.eq_ignore_ascii_case(name))?;
                Some((*path, method.range))
            })
            .collect(),
        Symbol::Property { class, name } => (classes(class).iter())
            .filter_map(|(path, class)| {
                let property = class.properties.iter().find(|p| p.name == *name)?;
                Some((*path, property.range))
            })
            .collect(),
        Symbol::Constant { class, name } => (classes(class).iter())
            .filter_map(|(path, class)| {
                let constant = class.constants.iter().find(|c| c.name == *name)?;
                Some((*path, constant.range))
            })
            .collect(),
        Symbol::Variable(_) => Vec::new(),
    };
    let places = found.into_iter().filter_map(|(path, range)| {
        let path = path?.to_owned();
        Some(Location { path, range })
    });
    places.collect()
}

/// サンプルについて、ライブラリと同じ答えを返すこと。
#[test]
fn samples_have_the_same_answers_as_the_library() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let (mut searches, mut definitions) = (0, 0);
    for (sample, directories) in SAMPLES {
        let root = fixtures.join(sample);
        let index = index_directory(&root).unwrap();
        let cancelled = AtomicBool::new(false);
        let project = Project {
            index: &index,
            folders: &Folders::new([&root]),
            read: &|path| fs::read(path).ok(),
            cancelled: &cancelled,
        };
        let shown = |places: &[Location]| -> BTreeSet<(String, String)> {
            let places = places.iter().map(|place| {
                let source = fs::read(&place.path).unwrap();
                let before = &source[..place.range.start as usize];
                let line = before.iter().filter(|byte| **byte == b'\n').count();
                let start = before.iter().rposition(|byte| *byte == b'\n');
                let before = &before[start.map_or(0, |at| at + 1)..];
                let column = String::from_utf8_lossy(before).encode_utf16().count();
                (uri(&place.path), format!("{line}:{column}"))
            });
            places.collect()
        };
        let answered = |found: &Value| -> BTreeSet<(String, String)> {
            let found = found.as_array().unwrap().iter();
            found
                .map(|location| {
                    let uri = location["uri"].as_str().unwrap().to_owned();
                    (uri, start(&location["range"]))
                })
                .collect()
        };
        let mut client = Client::open(&root, &json!({}));
        for directory in directories {
            for path in php_files(&root.join(directory)).unwrap() {
                let source = fs::read_to_string(&path).unwrap();
                let arena = LocalArena::new();
                let mut symbols = Symbols::default();
                analyze(parse(&arena, source.as_bytes()), &index, &mut symbols);
                for annotation in annotations(&source, sample) {
                    let before = &source[..annotation.start];
                    let line = before.matches('\n').count();
                    let column = before.len() - before.rfind('\n').map_or(0, |at| at + 1);
                    let name = format!("{}:{} {}", path.display(), line + 1, annotation.value);
                    if annotation.kind == "decl" {
                        let symbol = parse_symbol(&index, annotation.value);
                        let expected = find(&project, &path, &symbol).unwrap();
                        let mut params = at(&path, line, column);
                        params["context"] = json!({"includeDeclaration": true});
                        let found = client.request("textDocument/references", &params);
                        let found = answered(&found);
                        let expected = shown(
                            &[expected.declarations, expected.references, expected.maybe].concat(),
                        );
                        // 引数でもあるプロパティでは、引数としての参照も加わる。
                        assert!(found.is_superset(&expected), "{name}");
                        if !source[annotation.start..].starts_with('$') {
                            assert_eq!(found, expected, "{name}");
                        }
                        searches += 1;
                    } else if annotation.kind == "def" && !annotation.value.starts_with('@') {
                        let symbol = symbols.0.get(&annotation.start);
                        let expected = symbol.map_or(Vec::new(), |symbol| declared(&index, symbol));
                        let expected: BTreeSet<_> = shown(&expected)
                            .into_iter()
                            .map(|(uri, place)| (uri, place.split(':').next().unwrap().to_owned()))
                            .collect();
                        let found: BTreeSet<_> =
                            answered(&client.definition(&path, (line, column)))
                                .into_iter()
                                .map(|(uri, place)| {
                                    (uri, place.split(':').next().unwrap().to_owned())
                                })
                                .collect();
                        if expected.is_empty() && symbol.is_some() {
                            // PHP の標準の宣言。
                            let mut files = found.iter().map(|(uri, _)| uri);
                            let is_php = |uri: &String| uri.contains("/tmp/php-taso-lsp/");
                            assert!(files.len() == 1 && files.all(is_php), "{name}: {found:?}");
                        } else {
                            assert_eq!(found, expected, "{name}");
                        }
                        definitions += 1;
                    }
                }
            }
        }
    }
    println!("参照 {searches} 件、定義 {definitions} 件");
    assert!(searches > 0 && definitions > 0);
}

/// Laravel Idea の生成物は、本物と同じ名前の、中身のないクラスを宣言する。
#[test]
fn generated_classes_do_not_hide_the_real_ones() {
    let generated = "<?php namespace Http { class Request {} }";
    let used = "<?php\nfunction f(Http\\Request $request) { $request->input(); }\n";
    let root = project(
        "generated",
        &[
            ("vendor/_laravel_idea/helper.php", generated),
            (
                "vendor/http/Request.php",
                "<?php\nnamespace Http;\nclass Request {\n    function input() {}\n}\n",
            ),
            ("a.php", used),
        ],
    );
    let mut client = Client::open(&root, &json!({}));
    let path = root.join("a.php");
    client.did_open(&path, used);
    let expected = [("Request.php".to_owned(), 3)];
    assert_eq!(client.defined(&path, place(used, "input")), expected);
    // 作り直されても、索引に入らない。
    let helper = root.join("vendor/_laravel_idea/helper.php");
    write_file(&helper, generated);
    client.file_changed(&helper, 2);
    client.file_changed(helper.parent().unwrap(), 1);
    assert_eq!(client.defined(&path, place(used, "input")), expected);
    assert_eq!(
        client.defined(&path, place(used, "Request")),
        [("Request.php".to_owned(), 2)]
    );
}

/// 大きなファイルの構文木に使ったメモリを、抱え続けない。
#[cfg(target_os = "macos")]
#[test]
fn memory_of_large_files_is_returned() {
    let widths = "1234=>1000,".repeat(100_000);
    let font = format!("<?php $cw = array({widths});");
    let names: Vec<_> = (0..12).map(|at| format!("font{at}.php")).collect();
    let files: Vec<_> = names.iter().map(|name| (&**name, &*font)).collect();
    let root = project("large", &files);
    let mut client = Client::open(&root, &json!({}));
    let path = root.join("a.php");
    client.did_open(&path, "<?php\nclass A {}\nnew A;\n");
    // 索引ができるまで待つ。
    client.defined(&path, (2, 4));
    let resident = Command::new("ps")
        .args(["-o", "rss=", "-p", &client.process.id().to_string()])
        .output()
        .unwrap();
    let resident = String::from_utf8(resident.stdout).unwrap();
    let megabytes = resident.trim().parse::<u64>().unwrap() / 1024;
    assert!(megabytes < 150, "{megabytes} MB");
}

impl Client {
    /// 誤りの `code` と、始まりと終わり（`行:列`）。
    fn diagnostics(&mut self, path: &Path) -> Vec<String> {
        let params = json!({"textDocument": {"uri": uri(path)}});
        let report = self.request("textDocument/diagnostic", &params);
        assert_eq!(report["kind"], "full");
        let items = report["items"].as_array().unwrap();
        let shown = items.iter().map(|item| {
            let place = |end: &str| {
                let at = &item["range"][end];
                format!("{}:{}", at["line"], at["character"])
            };
            let code = item["code"].as_str().unwrap();
            format!("{code} {}-{}", place("start"), place("end"))
        });
        shown.collect()
    }
}

#[test]
fn diagnostics_follow_edits() {
    let text = "<?php\nnamespace App;\nuse DateTime;\n/* あ */ new Gone; (new Known)->gone();\n";
    let known = "<?php\nnamespace App;\nclass Known {}\n";
    let root = project(
        "diagnostics",
        &[
            ("composer.json", "{}"),
            ("vendor/autoload.php", "<?php"),
            ("vendor/a/b/C.php", "<?php new Gone;"),
            ("src/A.php", text),
            ("src/Known.php", known),
            ("src/a.blade.php", "<?php new Gone;"),
        ],
    );
    let mut client = Client::open(&root, &json!({}));
    let path = root.join("src/A.php");
    client.did_open(&path, text);
    let gone = "undefined-class 3:12-3:16";
    let unused = "unused-import 2:0-2:13";
    let method = "undefined-method 3:31-3:35";
    assert_eq!(client.diagnostics(&path), [unused, gone, method]);

    // 保存していなくても、ほかのファイルの宣言を使う。
    let other = root.join("src/Known.php");
    client.did_open(&other, known);
    let whole = |text: &str| json!([{ "text": text }]);
    client.did_change(
        &other,
        &whole("<?php\nnamespace App;\nclass Known { function gone() {} }\nclass Gone {}"),
    );
    assert_eq!(client.diagnostics(&path), [unused]);
    client.did_change(&path, &whole("<?php\nnew Gone(;\nuse A;"));
    assert_eq!(client.diagnostics(&path).len(), 1);

    let params = json!({"textDocument": {"uri": uri(&other)}});
    let report = client.request("textDocument/diagnostic", &params);
    assert_eq!(report, json!({"kind": "full", "items": []}));
    for silent in ["vendor/a/b/C.php", "src/a.blade.php", "src/none.php"] {
        assert!(
            client.diagnostics(&root.join(silent)).is_empty(),
            "{silent}"
        );
    }
    let unsaved = json!({"textDocument": {"uri": "untitled:1"}});
    let report = client.request("textDocument/diagnostic", &unsaved);
    assert_eq!(report, json!({"kind": "full", "items": []}));
}

#[test]
fn diagnostics_are_described() {
    let text = "<?php use DateTime; (new Gone)->a;";
    let root = project(
        "described",
        &[
            ("composer.json", "{}"),
            ("vendor/autoload.php", "<?php"),
            ("src/A.php", text),
        ],
    );
    let mut client = Client::open(
        &root,
        &json!({"textDocument": {"diagnostic": {"tagSupport": {"valueSet": [1, 2]}}}}),
    );
    let params = json!({"textDocument": {"uri": uri(&root.join("src/A.php"))}});
    let report = client.request("textDocument/diagnostic", &params);
    let range = |start: usize, end: usize| {
        json!({
            "start": {"line": 0, "character": start},
            "end": {"line": 0, "character": end},
        })
    };
    assert_eq!(
        report["items"],
        json!([
            {
                "range": range(6, 19),
                "severity": 4,
                "code": "unused-import",
                "source": "php-taso-lsp",
                "message": "`DateTime` は使われていません",
                "tags": [1],
            },
            {
                "range": range(25, 29),
                "severity": 1,
                "code": "undefined-class",
                "source": "php-taso-lsp",
                "message": "クラス `Gone` が見つかりません",
            },
        ])
    );
}

/// 依存を入れていなければ、名前がないとは言えない。構文と `use` の誤りは分かる。
#[test]
fn names_are_not_reported_without_the_dependencies() {
    let text = "<?php\nuse DateTime;\nnew Gone;\n";
    let root = project(
        "not_installed",
        &[("composer.json", "{}"), ("src/A.php", text)],
    );
    let mut client = Client::open(&root, &json!({}));
    let found = client.diagnostics(&root.join("src/A.php"));
    assert_eq!(found, ["unused-import 1:0-1:13"]);
}

const REFRESH: &str = "workspace/diagnostic/refresh";

/// 色分けと、コードの間に見せるものも、診断と同じときに尋ね直してもらう。
#[test]
fn only_the_features_a_client_refreshes_are_asked_again() {
    for (feature, method) in [
        ("semanticTokens", "workspace/semanticTokens/refresh"),
        ("inlayHint", "workspace/inlayHint/refresh"),
    ] {
        let root = project(&format!("refreshed_{feature}"), &[("a.php", "<?php\n")]);
        let path = root.join("a.php");
        let mut client = Client::open(
            &root,
            &json!({"workspace": {feature: {"refreshSupport": true}}}),
        );
        for text in ["<?php\nclass A {}\n", "<?php\nclass B {}\n"] {
            // 初めは、索引ができたとき。
            client.diagnostics(&path);
            let asked = std::mem::take(&mut client.others);
            let [message] = &asked[..] else {
                panic!("{asked:?}");
            };
            assert_eq!(message["method"], method);
            assert!(message.get("params").is_none(), "{message}");
            client.accept(&message["id"]);
            write_file(&path, text);
            client.file_changed(&path, 2);
        }
    }
}

/// 相手の知っている種類と修飾だけの宣言。
fn tokens_capabilities(encoding: &str) -> Value {
    json!({
        "general": {"positionEncodings": [encoding]},
        "textDocument": {"semanticTokens": {
            "requests": {"full": {"delta": true}, "range": true},
            "tokenTypes": ["keyword", "variable", "class", "function"],
            "tokenModifiers": ["defaultLibrary", "declaration"],
            "formats": ["relative"],
        }},
    })
}

#[test]
fn tokens_use_the_legend_of_the_client() {
    let text = "<?php\n/* 😀 */ $a = '😀'; strlen($a);\nclass 店 { public $b; }\nnew 店;\n";
    let root = project("tokens", &[("a.php", text)]);
    let path = root.join("a.php");
    // 絵文字は UTF-16 で 2、UTF-8 で 4。`店` は 1 と 3。
    for (encoding, first, call, name) in [("utf-16", 9, 13, 1), ("utf-8", 11, 15, 3)] {
        let mut client = Client::start();
        let result = client.initialize(&root, &tokens_capabilities(encoding));
        // 凡例は、こちらの順で、相手の知っているものだけ。
        assert_eq!(
            result["capabilities"]["semanticTokensProvider"],
            json!({
                "legend": {
                    "tokenTypes": ["class", "function", "variable"],
                    "tokenModifiers": ["declaration", "defaultLibrary"],
                },
                "range": true,
                "full": true,
            })
        );
        client.notify("initialized", &json!({}));
        let document = json!({"uri": uri(&path)});
        let full = client.request(
            "textDocument/semanticTokens/full",
            &json!({"textDocument": document}),
        );
        #[rustfmt::skip]
        let expected = json!([
            1, first, 2, 2, 1,
            0, call - 2, 6, 1, 2,
            0, 7, 2, 2, 0,
            1, 6, name, 0, 1,
            1, 4, name, 0, 0,
        ]);
        assert_eq!(full, json!({"data": expected}), "{encoding}");

        // 範囲に少しでも入るもの。最初の行は、ファイルの始まりから数える。
        let range = json!({
            "start": {"line": 2, "character": 6},
            "end": {"line": 3, "character": 0},
        });
        let part = client.request(
            "textDocument/semanticTokens/range",
            &json!({"textDocument": document, "range": range}),
        );
        assert_eq!(part, json!({"data": [2, 6, name, 0, 1]}), "{encoding}");
    }
}

/// 全体の色分けは、途中で編集されたら、いまの内容で答える。範囲を尋ねるものは、前の内容の位置なので断る。
#[test]
fn whole_tokens_asked_before_an_edit_are_those_of_the_edited_text() {
    let root = laravel();
    let path = root.join("app/Edited.php");
    let mut client = Client::open(&root, &tokens_capabilities("utf-16"));
    let document = json!({"uri": uri(&path)});
    let range = json!({
        "start": {"line": 0, "character": 0},
        "end": {"line": 9, "character": 0},
    });
    let ranged = json!({"textDocument": document, "range": range});
    // 索引ができるまでの間に、続けて送る。
    client.did_open(&path, "<?php\n$a;\n");
    let full = client.send(
        "textDocument/semanticTokens/full",
        &json!({"textDocument": document}),
    );
    let part = client.send("textDocument/semanticTokens/range", &ranged);
    let hints = client.send("textDocument/inlayHint", &ranged);
    client.did_change(&path, &json!([{"text": "<?php\n\n\n$abc;\n"}]));

    let answer = client.response(full);
    assert_eq!(answer["result"]["data"], json!([3, 0, 4, 2, 0]), "{answer}");
    for asked in [part, hints] {
        assert_eq!(client.response(asked)["error"]["code"], CONTENT_MODIFIED);
    }
}

/// 使えるものを宣言していない相手には、色分けを知らせず、尋ねられても断る。
#[test]
fn tokens_are_not_offered_to_clients_that_cannot_use_them() {
    let root = project("no_tokens", &[("a.php", "<?php\n")]);
    for (name, value) in [
        ("formats", json!([])),
        ("tokenTypes", json!(["keyword"])),
        ("requests", json!({"full": false})),
    ] {
        let mut capabilities = tokens_capabilities("utf-16");
        capabilities["textDocument"]["semanticTokens"][name] = value;
        let mut client = Client::start();
        let result = client.initialize(&root, &capabilities);
        let announced = &result["capabilities"]["semanticTokensProvider"];
        assert!(announced.is_null(), "{name}: {announced}");
        client.notify("initialized", &json!({}));
        let params = json!({"textDocument": {"uri": uri(&root.join("a.php"))}});
        let asked = client.send("textDocument/semanticTokens/full", &params);
        assert_eq!(client.response(asked)["error"]["code"], -32601, "{name}");
    }
}

#[test]
fn hints_are_placed_in_the_asked_range() {
    let text = "<?php\n/* 😀 */ str_replace('a', '😀', $s);\n\
        function f() { return [[new DateTimeImmutable, new DateTime, 1, 'a', null]]; }\n\
        str_replace('a', 'b', $s);\n";
    let root = project("hints", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let hints = client.request(
        "textDocument/inlayHint",
        &json!({
            "textDocument": {"uri": uri(&path)},
            "range": {
                "start": {"line": 1, "character": 0},
                "end": {"line": 3, "character": 0},
            },
        }),
    );
    let name = |column: u32, label: &str| {
        json!({
            "position": {"line": 1, "character": column},
            "label": label,
            "kind": 2,
            "paddingRight": true,
        })
    };
    let hints = hints.as_array().unwrap();
    assert_eq!(
        hints[..3],
        [
            name(21, "search:"),
            name(26, "replace:"),
            name(32, "subject:")
        ]
    );
    let [returned] = &hints[3..] else {
        panic!("{hints:?}");
    };
    assert_eq!(returned["position"], json!({"line": 2, "character": 12}));
    assert_eq!(returned["kind"], 1);
    let (label, whole) = (&returned["label"], &returned["tooltip"]);
    assert!(label.as_str().unwrap().ends_with('…'), "{label}");
    assert!(whole.as_str().unwrap().contains("DateTime|"), "{whole}");
}

impl Client {
    /// 索引の変更が済むまで待ち、それまでに届いた、診断を尋ね直す頼みの番号をすべて取り出す。
    fn refreshes(&mut self, path: &Path) -> Vec<Value> {
        self.diagnostics(path);
        let asked = self.others.extract_if(.., |m| m["method"] == REFRESH);
        asked
            .map(|message| {
                assert!(message.get("params").is_none(), "{message}");
                message["id"].clone()
            })
            .collect()
    }

    fn accept(&mut self, id: &Value) {
        self.write(&json!({"jsonrpc": "2.0", "id": id, "result": null}).to_string());
    }
}

#[test]
fn diagnostics_are_refreshed_when_the_index_changes() {
    let root = project("refreshed", &[("a.php", "<?php\n"), ("b.php", "<?php\n")]);
    let (open, other) = (root.join("a.php"), root.join("b.php"));
    let capabilities = json!({"workspace": {"diagnostics": {"refreshSupport": true}}});
    let mut client = Client::open(&root, &capabilities);
    // 索引ができたとき。
    let first = client.refreshes(&open);
    assert_eq!(first.len(), 1);

    // 答えを待つ間の変更は、答えの後に 1 度だけ頼む。
    for class in ["A", "B", "C"] {
        write_file(&other, &format!("<?php\nclass {class} {{}}\n"));
        client.file_changed(&other, 2);
        assert!(client.refreshes(&open).is_empty(), "{class}");
    }
    client.accept(&first[0]);
    let second = client.refreshes(&open);
    assert_eq!(second.len(), 1);
    client.accept(&second[0]);
    assert!(client.refreshes(&open).is_empty());

    // 索引に入るものが変わらない知らせ。
    client.file_changed(&other, 2);
    client.file_changed(&root, 1);
    client.file_changed(&root.join("none.php"), 3);
    write_file(&root.join("note.txt"), "class D {}");
    client.file_changed(&root.join("note.txt"), 1);
    assert!(client.refreshes(&open).is_empty());

    // 開いたファイルの編集と、その保存。
    let text = "<?php\nclass E {}\n";
    client.did_open(&open, "<?php\n");
    client.did_change(&open, &json!([{ "text": text }]));
    write_file(&open, text);
    client.file_changed(&open, 2);
    client.did_close(&open);
    assert!(client.refreshes(&open).is_empty());

    // 断られても、次の変更でまた頼む。
    for (kind, change) in [(3, None), (1, Some("<?php\nclass F {}\n"))] {
        match change {
            Some(text) => write_file(&other, text),
            None => fs::remove_file(&other).unwrap(),
        }
        client.file_changed(&other, kind);
        let asked = client.refreshes(&open);
        assert_eq!(asked.len(), 1, "{kind}");
        let refused = json!({"code": -32603, "message": "no"});
        client.write(&json!({"jsonrpc": "2.0", "id": asked[0], "error": refused}).to_string());
    }
}

#[test]
fn clients_that_do_not_refresh_are_not_asked() {
    for (name, workspace) in [
        ("none", json!({})),
        ("refused", json!({"diagnostics": {"refreshSupport": false}})),
    ] {
        let root = project(&format!("unrefreshed_{name}"), &[("a.php", "<?php\n")]);
        let path = root.join("a.php");
        let mut client = Client::open(&root, &json!({"workspace": workspace}));
        assert!(client.refreshes(&path).is_empty(), "{name}");
        // 頼んでいないことへの応答。
        client.accept(&json!(format!("php-taso-lsp/{REFRESH}")));
        write_file(&path, "<?php\nclass A {}\n");
        client.file_changed(&path, 2);
        assert!(client.refreshes(&path).is_empty(), "{name}");
    }
}

/// 診断は位置を尋ねないので、途中で編集されたら、いまの内容で答える。
#[test]
fn diagnostics_asked_before_an_edit_are_those_of_the_edited_text() {
    let root = laravel();
    let path = root.join("app/Edited.php");
    let mut client = Client::open(&root, &json!({}));
    let params = json!({"textDocument": {"uri": uri(&path)}});
    // 索引ができるまでの間に、続けて送る。
    client.did_open(&path, "<?php\nuse A;\n");
    let asked = client.send("textDocument/diagnostic", &params);
    let cancelled = client.send("textDocument/diagnostic", &params);
    client.notify("$/cancelRequest", &json!({"id": cancelled}));
    client.did_change(&path, &json!([{"text": "<?php\n\n\nuse A;\n"}]));

    let report = client.response(asked);
    let items = report["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{report}");
    assert_eq!(items[0]["range"]["start"]["line"], 3);
    let error = client.response(cancelled);
    assert_eq!(error["error"]["code"], REQUEST_CANCELLED);
}

/// 開いたコードの中の文字で、ホバーのコードの囲みを抜けられない。
#[test]
fn hovers_stay_inside_the_code_block() {
    let source = "<?php
/** @method int a(string $x = '
 * ```
 * [link](https://example.com)') */
class A { const C = '
```
[link](https://example.com)'; function m($p = '
```
[link](https://example.com)') {} }
(new A)->a(); A::C; (new A)->m();
";
    let root = project("fences", &[("a.php", source)]);
    let path = root.join("a.php");
    let capabilities = json!({"textDocument": {"hover": {"contentFormat": ["markdown"]}}});
    let mut client = Client::open(&root, &capabilities);
    client.did_open(&path, source);
    for column in [9, 17, 30] {
        let hover = client.hover(&path, (9, column));
        let lines: Vec<_> = hover.lines().collect();
        assert!(
            matches!(lines[..], ["```php", line, "```"] if !line.starts_with("```")),
            "{column}: {hover}"
        );
    }
}

#[test]
fn hovers_show_descriptions() {
    let source = "<?php
/**
 * 記事。
 *
 * @property int $views 見られた数
 * @method static self make(int $a) 新しく作る
 * @method void bare()
 */
class A {
    /**
     * 公開する。
     * 戻せない。
     *
     * @return void
     */
    function publish() {}
}
$a = new A; $a->views; A::make(1); $a->publish(); $a->bare();
";
    let root = project("descriptions", &[("a.php", source)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, source);
    for (needle, hover) in [
        ("new A", "class A\n\n記事。"),
        ("$a->views", "A::$views: int\n\n見られた数"),
        ("A::make", "A::make(int $a): A\n\n新しく作る"),
        (
            "$a->publish",
            "A::publish(): void\n\n公開する。\n戻せない。",
        ),
        ("$a->bare", "A::bare(): void"),
    ] {
        let line = source.lines().last().unwrap();
        let column = line.find(needle).unwrap() + needle.len() - 1;
        assert_eq!(client.hover(&path, (17, column)), hover);
    }
}

#[test]
fn templates_are_answered_at_their_own_places() {
    let text = "\
<p>あ {{ $post = new App\\Post }}</p>
@if($post->title())
    😀{{ $post->title() }}
@endif
";
    let root = project(
        "templates",
        &[
            (
                "app/Post.php",
                "<?php\nnamespace App;\nclass Post { function title(): string {} }\n",
            ),
            ("resources/views/a.blade.php", text),
        ],
    );
    let class = root.join("app/Post.php");
    let template = root.join("resources/views/a.blade.php");
    let mut client = Client::open(&root, &renames());
    let title = place(text, "title() }}");
    assert_eq!(client.defined(&template, title).len(), 1);
    assert!(client.hover(&template, title).contains("title(): string"));
    assert_eq!(client.references(&class, (2, 23), false).len(), 2);
    let highlights = client.request("textDocument/documentHighlight", &at(&template, 1, 5));
    assert_eq!(highlights.as_array().unwrap().len(), 3, "{highlights}");

    let edited = text.replace("title() }}", "ti }}");
    client.did_open(&template, &edited);
    let (line, column) = place(&edited, "ti }}");
    // `place` はバイトで数える。絵文字は、UTF-8 で 4、UTF-16 で 2。
    let column = column - 2;
    let found = client.request("textDocument/completion", &at(&template, line, column + 2));
    let item = &found["items"][0];
    assert_eq!(item["label"], "title", "{found}");
    assert_eq!(
        item["textEdit"]["range"]["start"],
        json!({"line": line, "character": column})
    );
    assert_eq!(client.diagnostics(&template), [""; 0]);
    let answer = client.rename(&class, (2, 23), "heading");
    let changes = answer["result"]["documentChanges"].to_string();
    assert_eq!(changes.matches("\"heading\"").count(), 2, "{answer}");
}

#[test]
fn names_in_strings_lead_to_their_files() {
    let page = "@include('parts.menu')\n<x-card />\n";
    let root = project(
        "names-in-strings",
        &[
            ("bootstrap/app.php", "<?php\n"),
            (
                "vendor/laravel.php",
                "<?php\nnamespace Illuminate\\Foundation;\nclass Application {}\n",
            ),
            ("resources/views/page.blade.php", page),
            ("resources/views/parts/menu.blade.php", "menu"),
            (
                "resources/views/components/card.blade.php",
                "@props(['userName' => 1, 'title'])",
            ),
            (
                "app/a.php",
                "<?php\nfunction view($name) {}\nview('gone');\n",
            ),
        ],
    );
    let template = root.join("resources/views/page.blade.php");
    let mut client = Client::open(&root, &renames());
    let menu = client.defined(&template, (0, 12));
    assert_eq!(menu, [("menu.blade.php".to_owned(), 0)]);
    let card = client.defined(&template, (1, 5));
    assert_eq!(card, [("card.blade.php".to_owned(), 0)]);
    let code = root.join("app/a.php");
    assert_eq!(client.diagnostics(&code), ["undefined-view 2:6-2:10"]);

    let complete = |client: &mut Client, line, character| {
        let found = client.request("textDocument/completion", &at(&template, line, character));
        let items = found["items"].as_array().unwrap().clone();
        items
            .into_iter()
            .map(|item| item["label"].clone())
            .collect::<Vec<_>>()
    };
    client.did_open(&template, "@include('pa')\n<x-c />\n");
    assert_eq!(complete(&mut client, 0, 12), ["page", "parts.menu"]);
    assert_eq!(complete(&mut client, 1, 4), ["x-card"]);
    client.did_open(&template, "<x-card :user-n=\"1\"></x-card>\n@incl");
    assert_eq!(complete(&mut client, 0, 15), ["user-name"]);
    assert_eq!(complete(&mut client, 1, 5).len(), 6);
    let closing = client.defined(&template, (0, 26));
    assert_eq!(closing, [("card.blade.php".to_owned(), 0)]);
}

/// 範囲を選んで、コードアクションを尋ねる。`context` に診断がなければ、ないものとする。
fn code_actions(
    client: &mut Client,
    path: &Path,
    text: &str,
    needle: &str,
    context: &Value,
) -> Value {
    let (line, character) = place(text, needle);
    let mut context = context.clone();
    if context["diagnostics"].is_null() {
        context["diagnostics"] = json!([]);
    }
    client.request(
        "textDocument/codeAction",
        &json!({
            "textDocument": {"uri": uri(path)},
            "range": {
                "start": {"line": line, "character": character},
                "end": {"line": line, "character": character},
            },
            "context": context,
        }),
    )
}

fn kinds_and_titles(actions: &Value) -> Vec<(&str, &str)> {
    let actions = actions.as_array().unwrap().iter();
    actions
        .map(|action| {
            (
                action["kind"].as_str().unwrap(),
                action["title"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn code_actions_follow_the_client() {
    let composer = r#"{"autoload": {"psr-4": {"App\\": "app/"}}}"#;
    let text =
        "<?php\nnamespace App;\n\nuse Lib\\Gone;\nuse Lib\\Left;\n\nclass A implements Shape {}\n";
    let root = project(
        "code-actions",
        &[
            ("composer.json", composer),
            ("vendor/autoload.php", "<?php\n"),
            (
                "vendor/lib/Shape.php",
                "<?php\nnamespace Lib;\ninterface Shape { public function area(Shape $a): int; }\n",
            ),
            ("app/A.php", text),
        ],
    );
    let path = root.join("app/A.php");
    let literal = json!({"codeActionKind": {"valueSet": ["quickfix"]}});
    let open = |action: Value, edit: Value| {
        let capabilities = json!({
            "textDocument": {"codeAction": action},
            "workspace": {"workspaceEdit": edit},
        });
        let mut client = Client::start();
        let result = client.initialize(&root, &capabilities);
        (client, result["capabilities"]["codeActionProvider"].clone())
    };

    let (mut client, announced) = open(
        json!({"codeActionLiteralSupport": literal, "isPreferredSupport": true}),
        json!({"documentChanges": true}),
    );
    assert_eq!(
        announced,
        json!({"codeActionKinds": ["quickfix", "source.organizeImports"]})
    );
    client.did_open(&path, text);
    let report = client.request(
        "textDocument/diagnostic",
        &json!({"textDocument": {"uri": uri(&path)}}),
    );
    let diagnostics = &report["items"];
    assert_eq!(diagnostics.as_array().unwrap().len(), 3, "{report}");

    let found = code_actions(
        &mut client,
        &path,
        text,
        "Shape",
        &json!({"diagnostics": diagnostics}),
    );
    assert_eq!(
        kinds_and_titles(&found),
        [("quickfix", "`use Lib\\Shape` を追加")]
    );
    assert_eq!(found[0]["isPreferred"], true);
    let fixed = found[0]["diagnostics"].as_array().unwrap();
    assert_eq!(fixed.len(), 1);
    assert_eq!(fixed[0]["code"], "undefined-class");
    let change = &found[0]["edit"]["documentChanges"][0];
    assert_eq!(
        change["textDocument"],
        json!({"uri": uri(&path), "version": 1})
    );
    assert_eq!(change["edits"][0]["newText"], "\nuse Lib\\Shape;");

    // 使っていない `use` の上では、1 つずつとすべての両方。
    let on_use = |client: &mut Client, only: Value| {
        let context = json!({"diagnostics": diagnostics, "only": only});
        code_actions(client, &path, text, "Lib\\Gone", &context)
    };
    let remove = ("quickfix", "使っていない `use Lib\\Gone` を削除");
    let organize = ("source.organizeImports", "使っていない `use` をすべて削除");
    let found = code_actions(&mut client, &path, text, "Lib\\Gone", &json!({}));
    assert_eq!(kinds_and_titles(&found), [remove, organize]);
    assert!(found[0].get("diagnostics").is_none());
    let found = on_use(&mut client, json!(["quickfix"]));
    assert_eq!(kinds_and_titles(&found), [remove]);
    for only in ["source", "source.organizeImports"] {
        let found = on_use(&mut client, json!([only]));
        assert_eq!(kinds_and_titles(&found), [organize]);
        assert_eq!(found[0]["diagnostics"].as_array().unwrap().len(), 2);
        assert!(found[0].get("isPreferred").is_none());
    }
    for only in [json!(["refactor"]), json!([]), json!(["source.organize"])] {
        assert_eq!(on_use(&mut client, only), json!([]));
    }
    // 全体への提案は、はっきり求めれば、どこからでも出す。
    let everywhere = json!({"only": ["source.organizeImports"]});
    let found = code_actions(&mut client, &path, text, "class", &everywhere);
    assert_eq!(kinds_and_titles(&found), [organize]);

    // 保存していない内容から答える。
    let edited = text.replace("implements Shape", "implements \\Lib\\Shape");
    client.did_change(&path, &json!([{"text": edited}]));
    let found = code_actions(&mut client, &path, &edited, "class", &json!({}));
    assert_eq!(
        kinds_and_titles(&found),
        [("quickfix", "未実装のメソッド `area` を追加")]
    );
    client.finish();

    // 受け取れない項目は書かない。
    let (mut client, _) = open(json!({"codeActionLiteralSupport": literal}), json!({}));
    let found = code_actions(&mut client, &path, text, "Shape", &json!({}));
    assert!(found[0].get("isPreferred").is_none());
    assert!(found[0]["edit"]["changes"].is_object(), "{found}");
    client.finish();

    // `CodeAction` を受け取れない相手には、扱うと言わない。
    let (mut client, announced) = open(json!({}), json!({}));
    assert_eq!(announced, Value::Null);
    client.finish();
}

/// 種類と範囲を付けた、宣言の名前。
fn symbol_lines(symbols: &Value, depth: usize, lines: &mut Vec<String>) {
    for symbol in symbols.as_array().into_iter().flatten() {
        let written = |range: &Value| {
            let at = |end: &str| format!("{}:{}", range[end]["line"], range[end]["character"]);
            format!("{}-{}", at("start"), at("end"))
        };
        let name = symbol["name"].as_str().unwrap();
        let place = match symbol.get("location") {
            Some(location) => {
                let container = symbol["containerName"].as_str().unwrap_or("-");
                format!("{} in {container}", written(&location["range"]))
            }
            None => {
                let range = written(&symbol["range"]);
                format!("{range} name {}", written(&symbol["selectionRange"]))
            }
        };
        let indent = "  ".repeat(depth);
        lines.push(format!("{indent}{name} {} {place}", symbol["kind"]));
        symbol_lines(&symbol["children"], depth + 1, lines);
    }
}

const OUTLINED: &str = "<?php
namespace App;
/** あ😀 */ enum Suit { case Hearts; }
class Post {
    function __construct(private $id) {}
}
";

#[test]
fn outlines_are_nested_only_for_clients_that_accept_it() {
    let root = project("outline", &[]);
    let path = root.join("a.php");
    let params = json!({"textDocument": {"uri": uri(&path)}});
    let outline = |support: Value| {
        let mut client = Client::open(&root, &json!({"textDocument": {"documentSymbol": support}}));
        client.did_open(&path, OUTLINED);
        let mut lines = Vec::new();
        let symbols = client.request("textDocument/documentSymbol", &params);
        symbol_lines(&symbols, 0, &mut lines);
        lines
    };
    assert_eq!(
        outline(json!({
            "hierarchicalDocumentSymbolSupport": true, "symbolKind": {"valueSet": [1, 22]},
        })),
        [
            "App 3 1:0-5:1 name 1:10-1:13",
            "  Suit 10 2:0-2:37 name 2:16-2:20",
            "    Hearts 22 2:23-2:35 name 2:28-2:34",
            "  Post 5 3:0-5:1 name 3:6-3:10",
            "    __construct 9 4:4-4:40 name 4:13-4:24",
            "    $id 7 4:25-4:36 name 4:33-4:36",
        ]
    );
    assert_eq!(
        outline(json!({})),
        [
            "App 3 1:0-5:1 in -",
            "Suit 10 2:0-2:37 in App",
            "Hearts 14 2:23-2:35 in Suit",
            "Post 5 3:0-5:1 in App",
            "__construct 9 4:4-4:40 in Post",
            "$id 7 4:25-4:36 in Post",
        ]
    );
}

#[test]
fn outlines_follow_edits_and_need_no_open_file() {
    let root = project("outline_edited", &[("closed.php", "<?php class Closed {}")]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    let document = |path: &Path| json!({"textDocument": {"uri": uri(path)}});
    let method = "textDocument/documentSymbol";

    // 尋ねた後の編集では断らず、新しい内容で答える。
    client.did_open(&path, "<?php class Before {}");
    let asked = client.send(method, &document(&path));
    client.did_change(&path, &json!([{"text": "<?php class After {}"}]));
    let found = client.response(asked);
    let name = &found["result"][0]["name"];
    // 編集が届く前に、答え終わっていることもある。
    assert!(name == "After" || name == "Before", "{found}");
    let found = client.request(method, &document(&path));
    assert_eq!(found[0]["name"], "After");

    let found = client.request(method, &document(&root.join("closed.php")));
    assert_eq!(found[0]["name"], "Closed");
    assert_eq!(
        client.request(method, &document(&root.join("none.php"))),
        json!([])
    );
    let blade = root.join("resources/views/a.blade.php");
    client.did_open(&blade, "<p>@if($a) {{ $a }} @endif</p>");
    assert_eq!(client.request(method, &document(&blade)), json!([]));
    let unsaved = json!({"textDocument": {"uri": "untitled:a"}});
    assert_eq!(client.request(method, &unsaved), Value::Null);
}

#[test]
fn large_and_deep_outlines_are_answered() {
    let root = project("outline_large", &[]);
    let path = root.join("a.php");
    let nests = json!({"textDocument": {
        "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
    }});
    let mut client = Client::open(&root, &nests);
    let params = json!({"textDocument": {"uri": uri(&path)}});
    // 1 行に並んでも、位置を数え直さない。
    client.did_open(
        &path,
        &format!("<?php {}", "function あ() {} ".repeat(50_000)),
    );
    let found = client.request("textDocument/documentSymbol", &params);
    assert_eq!(found.as_array().unwrap().len(), 50_000);
    assert_eq!(
        found[49_999]["range"]["end"]["character"],
        6 + 50_000 * 16 - 1
    );

    client.did_change(
        &path,
        &json!([{"text": format!("<?php {}", "function a() { ".repeat(10_000))}]),
    );
    let found = client.send("textDocument/documentSymbol", &params);
    // 相手の側で読める深さとは限らないので、サーバーが続いていることだけを確かめる。
    client.did_change(&path, &json!([{"text": "<?php class A {}"}]));
    client.response(found);
}

#[test]
fn symbols_are_found_in_the_whole_project() {
    let root = project(
        "symbols",
        &[
            (
                "src/Post.php",
                "<?php\nnamespace App;\nclass Post { public $postId; }\n",
            ),
            (
                "src/Moved.php",
                "<?php\nclass PostMoved {}\nclass PostGone {}\n",
            ),
            (
                "vendor/a/Post.php",
                "<?php\nnamespace Lib;\nclass Post {}\n",
            ),
        ],
    );
    let mut client = Client::open(&root, &json!({}));
    let search = |client: &mut Client, query: &str| {
        let found = client.request("workspace/symbol", &json!({"query": query}));
        let mut lines = Vec::new();
        symbol_lines(&found, 0, &mut lines);
        lines
    };
    assert_eq!(
        search(&mut client, "post"),
        [
            "$postId 7 2:20-2:27 in App\\Post",
            "Post 5 2:6-2:10 in App",
            "PostGone 5 2:6-2:14 in -",
            "PostMoved 5 1:6-1:15 in -",
            "Post 5 2:6-2:10 in Lib",
        ]
    );
    // PHP の標準の宣言は含まない。
    assert_eq!(search(&mut client, "ArrayObject"), [""; 0]);

    // 知らされていないディスクの変更でも、いまの位置を答え、もうないものは答えない。
    write_file(
        &root.join("src/Moved.php"),
        "<?php\n\n\n/* あ */ class PostMoved {}\n",
    );
    assert_eq!(
        search(&mut client, "postmoved"),
        ["PostMoved 5 3:14-3:23 in -"]
    );
    assert_eq!(search(&mut client, "postgone"), [""; 0]);

    // 開いたファイルでは、編集中の内容。
    client.did_open(&root.join("src/Post.php"), "<?php\n\nclass Entry {}\n");
    assert_eq!(search(&mut client, "entry"), ["Entry 5 2:6-2:11 in -"]);
    assert_eq!(search(&mut client, "postid"), [""; 0]);
}

#[test]
fn symbol_searches_can_be_cancelled() {
    let mut client = Client::open(&laravel(), &json!({}));
    // 索引ができるのを待っている間に取り消す。
    let asked = client.send("workspace/symbol", &json!({"query": "a"}));
    client.notify("$/cancelRequest", &json!({"id": asked}));
    assert_eq!(client.response(asked)["error"]["code"], REQUEST_CANCELLED);
    let found = client.request("workspace/symbol", &json!({"query": "a"}));
    let files = found.as_array().unwrap().iter();
    let is_outside = files.map(|symbol| {
        let uri = symbol["location"]["uri"].as_str().unwrap();
        uri.contains("/vendor/")
    });
    let is_outside: Vec<bool> = is_outside.collect();
    assert!(is_outside.is_sorted());
    // 選んだものは、どれもいまの内容にある。
    let index = index_directory(&laravel()).unwrap();
    let project = Project {
        index: &index,
        folders: &Folders::new([laravel()]),
        read: &|_| None,
        cancelled: &AtomicBool::new(false),
    };
    assert_eq!(is_outside.len(), select(&project, "a").unwrap().len());
    assert_eq!(is_outside.iter().filter(|outside| **outside).count(), 100);
}

/// 列の分かる `Item` のある、最小の Laravel のアプリ。
fn project_with_columns(name: &str, model: &str) -> PathBuf {
    let framework = "<?php
namespace Illuminate\\Foundation { class Application {} }
namespace Illuminate\\Database\\Eloquent { class Model { public function getOriginal($key = null) {} } }
namespace Illuminate\\Database\\Migrations { class Migration {} }
namespace Illuminate\\Database\\Schema { class Blueprint {} }
namespace Illuminate\\Support\\Facades { class Schema {} }
";
    let migration = "<?php
use Illuminate\\Database\\Migrations\\Migration;
use Illuminate\\Database\\Schema\\Blueprint;
use Illuminate\\Support\\Facades\\Schema;
return new class extends Migration {
    public function up(): void {
        Schema::create('items', function (Blueprint $table) {
            $table->string('name');
            $table->decimal('price');
            $table->string('slug');
            $table->string('note');
        });
    }
};
";
    project(
        name,
        &[
            ("framework.php", framework),
            ("database/migrations/2026_01_01_000000_items.php", migration),
            ("app/Item.php", model),
        ],
    )
}

#[test]
fn definitions_of_columns_lead_to_their_models() {
    let model = "<?php
/**
 * @property string $note
 */
class Item extends \\Illuminate\\Database\\Eloquent\\Model {
    public function getSlugAttribute(): string {}
}
";
    let root = project_with_columns("column-definitions", model);
    let user = root.join("use.php");
    let text = "<?php\n$x = new Item;\n$x->name;\n$x->price;\n$x->slug;\n$x->note;\n$x->nothing;\n";
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&user, text);
    let mut found = |needle: &str| {
        let (line, column) = place(text, needle);
        pointed_texts(&client.definition(&user, (line, column + "$x->".len())))
    };
    let at = |text: &str| vec![(root.join("app/Item.php"), text.to_owned())];
    // 期待は、位置から行の終わりまで。
    let class = "Item extends \\Illuminate\\Database\\Eloquent\\Model {";
    assert_eq!(found("$x->name"), at(class));
    assert_eq!(found("$x->price"), at(class));
    assert_eq!(found("$x->slug"), at("getSlugAttribute(): string {}"));
    assert_eq!(found("$x->nothing"), []);
    // `@property` は、書いてある行。
    let (line, column) = place(text, "$x->note");
    let note = client.defined(&user, (line, column + "$x->".len()));
    assert_eq!(note, [("Item.php".to_owned(), 2)]);
}

#[test]
fn columns_are_completed_in_strings_opened_by_a_quote() {
    let model = "<?php\nclass Item extends \\Illuminate\\Database\\Eloquent\\Model {}\n";
    let root = project_with_columns("column-completion", model);
    let user = root.join("use.php");
    let text = "<?php\n(new Item)->getOriginal('');\n$text = '';\n";
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&user, text);
    let mut labels = |needle: &str| -> Vec<Value> {
        let (line, column) = place(text, needle);
        let mut params = at(&user, line, column + 1);
        params["context"] = json!({"triggerKind": 2, "triggerCharacter": "'"});
        let list = client.request("textDocument/completion", &params);
        let items = list["items"].as_array().unwrap();
        items.iter().map(|item| item["label"].clone()).collect()
    };
    assert_eq!(labels("'')"), ["name", "price", "slug", "note"]);
    assert_eq!(labels("';"), [""; 0]);
}

/// 列は、書き出した構造の `items` から分かる。
#[test]
fn hovers_show_columns_of_models() {
    let framework = "<?php\nnamespace Illuminate\\Foundation { class Application {} }
namespace Illuminate\\Database\\Eloquent { class Model { protected $hidden = []; } }\n";
    let model = "<?php
/** @property int $a 説明 */
class Item extends \\Illuminate\\Database\\Eloquent\\Model {
    function f() { return $this->hidden; }
}
";
    let dump = "CREATE TABLE `items` (
  `title` varchar(255), `price` decimal(8,2), `a` varchar(255), `hidden` varchar(255)
);\n";
    let root = project(
        "column-hovers",
        &[
            ("framework.php", framework),
            ("Item.php", model),
            ("database/schema/mysql-schema.sql", dump),
        ],
    );
    let user = root.join("use.php");
    let text = "<?php\n$x = new Item;\n$x->title;\n$x->price;\n$x->a;\n$x->hidden;\n";
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&user, text);
    for (needle, hover) in [
        ("title", "Item::$title: ?string"),
        ("price", "Item::$price"),
        ("a;", "Item::$a: int\n\n説明"),
        ("hidden", "Item::$hidden: ?string"),
    ] {
        assert_eq!(client.hover(&user, place(text, needle)), hover, "{needle}");
    }
    // 定義は、見えない `$hidden` でなく、列を持つモデル。
    let defined = client.defined(&user, place(text, "hidden"));
    assert_eq!(defined, [("Item.php".into(), 2)]);
    // モデルの中からは、宣言のプロパティ。
    let path = root.join("Item.php");
    client.did_open(&path, model);
    let hover = client.hover(&path, place(model, "hidden;"));
    assert!(
        hover.starts_with("Illuminate\\Database\\Eloquent\\Model::$hidden"),
        "{hover}"
    );

    let capabilities = json!({"textDocument": {"hover": {"contentFormat": ["markdown"]}}});
    let mut client = Client::open(&root, &capabilities);
    client.did_open(&user, text);
    assert_eq!(
        client.hover(&user, place(text, "title")),
        "```php\nItem::$title: ?string\n```"
    );
}

/// ディスクにない試しのコードの `before` の後の名前の位置。
fn after(text: &str, before: &str, name: &str) -> (usize, usize) {
    let (line, column) = place(text, &format!("{before}{name}"));
    (line, column + before.len())
}

#[test]
fn columns_in_strings_are_answered_like_properties() {
    let root = laravel();
    let text = "<?php
use App\\Models\\Post;
use App\\Models\\User;
$post = new Post;
$post->title;
$post->status;
$user = new User;
$user->name;
Post::query()->where('title', 'a');
Post::query()->orderBy('slug');
Post::create(['body' => 'a']);
Post::query()->where([['user_id', '=', 'a']]);
Post::with('author:id,name');
Post::query()->where('posts.title', 'a');
";
    let tried = root.join("app/Tried.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&tried, text);
    let post = root.join("app/Models/Post.php");
    let model = fs::read_to_string(&post).unwrap();
    client.did_open(&post, &model);

    let post_class = (post.clone(), "Post extends Model implements Publishable");
    let user_class = (
        root.join("app/Models/User.php"),
        "User extends Authenticatable",
    );
    let title = client.hover(&tried, after(text, "$post->", "title"));
    assert_eq!(title, "App\\Models\\Post::$title: ?string");
    let status = client.hover(&tried, after(text, "$post->", "status"));
    let name = client.hover(&tried, after(text, "$user->", "name"));
    assert_eq!(name, "App\\Models\\User::$name: ?string");
    for (path, source, before, column, hover, (file, declaration)) in [
        (&tried, text, "where('", "title", &*title, &post_class),
        (
            &tried,
            text,
            "orderBy('",
            "slug",
            "App\\Models\\Post::$slug: ?string",
            &post_class,
        ),
        (
            &tried,
            text,
            "create(['",
            "body",
            "App\\Models\\Post::$body: ?string",
            &post_class,
        ),
        (
            &tried,
            text,
            "where([['",
            "user_id",
            "App\\Models\\Post::$user_id: ?int",
            &post_class,
        ),
        (&tried, text, "with('author:id,", "name", &name, &user_class),
        (&tried, text, "where('posts.", "title", &title, &post_class),
        (
            &post,
            &model,
            "$fillable = ['",
            "title",
            &title,
            &post_class,
        ),
        (&post, &model, "return ['", "status", &status, &post_class),
    ] {
        let at = after(source, before, column);
        assert_eq!(client.hover(path, at), hover, "{before}{column}");
        assert_eq!(
            pointed_texts(&client.definition(path, at)),
            [(file.clone(), (*declaration).to_owned())],
            "{before}{column}"
        );
    }

    // 表の名前を書いた文字列は、列の部分だけを指す。
    let (line, column) = after(text, "where('posts.", "title");
    let hover = client.request("textDocument/hover", &at(&tried, line, column));
    assert_eq!(
        hover["range"],
        json!({
            "start": {"line": line, "character": column},
            "end": {"line": line, "character": column + "title".len()},
        })
    );
}

/// 本物の `posts` に列を足すマイグレーションと、そのモデルを、ディスクに置かずに開く。
fn open_tried_model(client: &mut Client, root: &Path) -> (PathBuf, &'static str) {
    let migration = "<?php
use Illuminate\\Database\\Migrations\\Migration;
use Illuminate\\Database\\Schema\\Blueprint;
use Illuminate\\Support\\Facades\\Schema;
return new class extends Migration {
    public function up(): void {
        Schema::table('posts', function (Blueprint $table) {
            $table->decimal('price');
            $table->string('hidden');
            $table->string('timestamps');
        });
    }
};
";
    let model = "<?php
namespace App\\Models;
/**
 * @property int $title 説明
 */
class Tried extends \\Illuminate\\Database\\Eloquent\\Model {
    protected $table = 'posts';
    protected $hidden = ['body'];
    public function getSlugAttribute(): string { return ''; }
    protected function casts(): array { return ['status' => 'integer']; }
}
";
    client.did_open(
        &root.join("database/migrations/2026_02_01_000000_tried.php"),
        migration,
    );
    let path = root.join("app/Models/Tried.php");
    client.did_open(&path, model);
    (path, model)
}

#[test]
fn columns_in_strings_follow_accessors_docblocks_and_hidden_declarations() {
    let root = laravel();
    let mut client = Client::open(&root, &json!({}));
    let (model_path, model) = open_tried_model(&mut client, &root);
    let text = "<?php
use App\\Models\\Tried;
$tried = new Tried;
$tried->slug;
$tried->title;
$tried->price;
Tried::query()->where('slug', 'a');
Tried::query()->where('title', 'a');
Tried::query()->where('price', 'a');
Tried::query()->where('hidden', 'a');
Tried::query()->where('timestamps', 'a');
";
    let path = root.join("app/Tried.php");
    client.did_open(&path, text);

    // アクセサー、`@property`、型の決まらない列は、`->` で読むのと同じ。
    for column in ["slug", "title", "price"] {
        let property = after(text, "$tried->", column);
        let string = after(text, "where('", column);
        let hover = client.hover(&path, property);
        assert_eq!(client.hover(&path, string), hover, "{column}");
        let defined = client.definition(&path, property);
        assert_eq!(client.definition(&path, string), defined, "{column}");
    }
    let line = |needle: &str| place(model, needle).0 as u64;
    let class = line("class Tried");
    for (column, hover, declared) in [
        (
            "title",
            "App\\Models\\Tried::$title: int\n\n説明",
            line("@property"),
        ),
        ("price", "App\\Models\\Tried::$price", class),
        // 同じ名前の宣言されたプロパティがあっても、列。
        ("hidden", "App\\Models\\Tried::$hidden: ?string", class),
        (
            "timestamps",
            "App\\Models\\Tried::$timestamps: ?string",
            class,
        ),
    ] {
        let at = after(text, "where('", column);
        assert_eq!(client.hover(&path, at), hover, "{column}");
        let defined = client.defined(&path, at);
        assert_eq!(defined, [("Tried.php".to_owned(), declared)], "{column}");
    }
    let slug = after(text, "where('", "slug");
    let hover = client.hover(&path, slug);
    assert!(hover.contains("getSlugAttribute"), "{hover}");
    let defined = client.defined(&path, slug);
    assert_eq!(
        defined,
        [("Tried.php".to_owned(), line("getSlugAttribute"))]
    );

    // モデルの中の `$hidden` と `casts()` のキー。
    for (before, column, hover) in [
        ("$hidden = ['", "body", "App\\Models\\Tried::$body: ?string"),
        ("return ['", "status", "App\\Models\\Tried::$status: ?int"),
    ] {
        let at = after(model, before, column);
        assert_eq!(client.hover(&model_path, at), hover, "{column}");
        let defined = client.defined(&model_path, at);
        assert_eq!(defined, [("Tried.php".to_owned(), class)], "{column}");
    }
}

#[test]
fn strings_that_are_not_columns_have_no_answer() {
    let root = laravel();
    let text = "<?php
use App\\Models\\Post;
Post::query()->where('nothing', 'a');
Post::query()->where('titl', 'a');
Post::query()->where('author', 'a');
Post::query()->where('users.title', 'a');
Post::query()->where('posts.title', 'a');
Post::query()->orderBy('');
";
    let path = root.join("app/Tried.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, text);
    for (before, name) in [
        ("where('", "nothing"),
        // 書きかけの名前。
        ("where('", "titl'"),
        // 関係の名前は、列ではない。
        ("where('", "author"),
        ("where('users.", "title"),
        // 表の名前の部分。
        ("where('", "posts."),
        ("orderBy('", "'"),
    ] {
        let at = after(text, before, name);
        assert_eq!(client.hover(&path, at), "", "{before}{name}");
        assert_eq!(client.definition(&path, at), json!([]), "{before}{name}");
    }
}

#[test]
fn columns_in_strings_are_not_referenced_or_renamed() {
    let root = laravel();
    let mut client = Client::open(&root, &renames());
    open_tried_model(&mut client, &root);
    let text = "<?php
use App\\Models\\Post;
use App\\Models\\Tried;
Post::query()->where('title', 'a');
Post::query()->where('posts.body', 'a');
Tried::query()->where('slug', 'a');
Tried::query()->where('title', 'a');
";
    let path = root.join("app/Tried.php");
    client.did_open(&path, text);
    for (before, name) in [
        ("Post::query()->where('", "title"),
        ("where('posts.", "body"),
        // アクセサーと `@property` のある列。
        ("Tried::query()->where('", "slug"),
        ("Tried::query()->where('", "title"),
    ] {
        let asked = after(text, before, name);
        let found = client.references(&path, asked, true);
        assert_eq!(found, [""; 0], "{before}");
        let id = client.send("textDocument/prepareRename", &at(&path, asked.0, asked.1));
        let prepared = client.response(id);
        assert!(prepared["result"].is_null(), "{before}: {prepared}");
        let renamed = client.rename(&path, asked, "renamed");
        assert!(renamed["error"].is_object(), "{before}: {renamed}");
    }
}

#[test]
fn definitions_in_strings_lead_to_keys_columns_and_relations() {
    let root = laravel();
    let mut client = Client::open(&root, &json!({}));
    // ルートとビューはサンプルにないので、保存していない文書で足す。
    let routes = "<?php
use Illuminate\\Support\\Facades\\Route;
Route::get('/', fn () => 1)->name('tried.home');
";
    client.did_open(&root.join("routes/web.php"), routes);
    client.did_open(&root.join("resources/views/tried/page.blade.php"), "page\n");
    let text = "<?php
use App\\Models\\Post;
config('app.name');
route('tried.home');
view('tried.page');
Post::query()->where('title', 'a');
Post::query()->with('author');
$text = 'just text';
define('TRIED_LIMIT', 1);
";
    let path = root.join("app/Tried.php");
    client.did_open(&path, text);

    let config = root.join("vendor/laravel/framework/config/app.php");
    let config = fs::read_to_string(config).unwrap();
    let post = fs::read_to_string(root.join("app/Models/Post.php")).unwrap();
    let line = |text: &str, needle: &str| place(text, needle).0 as u64;
    for (before, name, file, declared) in [
        (
            "config('",
            "app.name",
            "app.php",
            line(&config, "'name' =>"),
        ),
        (
            "route('",
            "tried.home",
            "web.php",
            line(routes, "tried.home"),
        ),
        ("view('", "tried.page", "page.blade.php", 0),
        (
            "where('",
            "title",
            "Post.php",
            line(&post, "class Post extends"),
        ),
        (
            "with('",
            "author",
            "Post.php",
            line(&post, "function author"),
        ),
        (
            "define('",
            "TRIED_LIMIT",
            "Tried.php",
            line(text, "define("),
        ),
    ] {
        let found = client.defined(&path, after(text, before, name));
        assert_eq!(found, [(file.to_owned(), declared)], "{before}{name}");
    }
    let at = after(text, "$text = '", "just");
    assert_eq!(client.definition(&path, at), json!([]));
}

#[test]
fn definitions_on_component_names_lead_to_their_templates() {
    let root = laravel();
    let mut client = Client::open(&root, &json!({}));
    let component = root.join("resources/views/components/tried-card.blade.php");
    client.did_open(&component, "card\n");
    let text = "<div>\n<x-tried-card title=\"a\" />\n<x-tried-card>b</x-tried-card>\n</div>\n";
    let page = root.join("resources/views/tried.blade.php");
    client.did_open(&page, text);
    for line in [1, 2] {
        let found = client.defined(&page, (line, "<x-".len()));
        assert_eq!(found, [("tried-card.blade.php".to_owned(), 0)], "{line}");
    }
}
