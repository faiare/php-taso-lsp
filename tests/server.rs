//! 実際の実行ファイルを起動し、標準入出力で話して確かめる。

use std::fmt::Write as _;
use std::io::{BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use std::{fs, thread};

use serde_json::{Value, json};

const REQUEST_CANCELLED: i64 = -32800;
const CONTENT_MODIFIED: i64 = -32801;

/// 言語サーバーの相手。
struct Client {
    process: Child,
    input: ChildStdin,
    incoming: Receiver<Value>,
    /// 応答を待つ間に届いた、ほかのメッセージ。
    others: Vec<Value>,
    last_id: i64,
}

impl Client {
    fn start() -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_php-taso-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = process.stdin.take().unwrap();
        let mut output = BufReader::new(process.stdout.take().unwrap());
        let (sender, incoming) = channel();
        thread::spawn(move || {
            while let Some(message) = read(&mut output) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        Self {
            process,
            input,
            incoming,
            others: Vec::new(),
            last_id: 0,
        }
    }

    /// `root` を開いて、`initialize` を済ませる。
    fn open(root: &Path, capabilities: &Value) -> Self {
        let mut client = Self::start();
        client.initialize(root, capabilities);
        client
    }

    fn initialize(&mut self, root: &Path, capabilities: &Value) -> Value {
        let result = self.request(
            "initialize",
            &json!({
                "processId": null,
                "rootUri": uri(root),
                "workspaceFolders": [{"uri": uri(root), "name": "test"}],
                "capabilities": capabilities,
            }),
        );
        self.notify("initialized", &json!({}));
        result
    }

    fn write(&mut self, body: &str) {
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: &Value) {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string());
    }

    /// 要求を送り、番号を返す。
    fn send(&mut self, method: &str, params: &Value) -> i64 {
        self.last_id += 1;
        let id = self.last_id;
        self.write(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        id
    }

    fn receive(&mut self) -> Value {
        self.incoming
            .recv_timeout(Duration::from_secs(60))
            .expect("サーバーが応えない")
    }

    /// `id` への応答の全体。
    fn response(&mut self, id: i64) -> Value {
        loop {
            let message = self.receive();
            if message["id"] == id && message.get("method").is_none() {
                return message;
            }
            self.others.push(message);
        }
    }

    fn request(&mut self, method: &str, params: &Value) -> Value {
        let id = self.send(method, params);
        let response = self.response(id);
        assert!(response.get("error").is_none(), "{method}: {response}");
        response["result"].clone()
    }

    fn did_open(&mut self, path: &Path, text: &str) {
        self.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {
                "uri": uri(path), "languageId": "php", "version": 1, "text": text
            }}),
        );
    }

    fn did_change(&mut self, path: &Path, changes: &Value) {
        self.notify(
            "textDocument/didChange",
            &json!({
                "textDocument": {"uri": uri(path), "version": 2},
                "contentChanges": changes,
            }),
        );
    }

    fn did_close(&mut self, path: &Path) {
        self.notify(
            "textDocument/didClose",
            &json!({"textDocument": {"uri": uri(path)}}),
        );
    }

    /// `kind` は、作成が 1、変更が 2、削除が 3。
    fn file_changed(&mut self, path: &Path, kind: u32) {
        self.notify(
            "workspace/didChangeWatchedFiles",
            &json!({"changes": [{"uri": uri(path), "type": kind}]}),
        );
    }

    fn definition(&mut self, path: &Path, (line, column): (usize, usize)) -> Value {
        self.request("textDocument/definition", &at(path, line, column))
    }

    /// 定義の、ファイルの名前と行。
    fn defined(&mut self, path: &Path, place: (usize, usize)) -> Vec<(String, u64)> {
        let found = self.definition(path, place);
        let mut places: Vec<_> = found
            .as_array()
            .unwrap()
            .iter()
            .map(|location| {
                let uri = location["uri"].as_str().unwrap();
                let name = uri.rsplit('/').next().unwrap().to_owned();
                (name, location["range"]["start"]["line"].as_u64().unwrap())
            })
            .collect();
        places.sort();
        places
    }

    /// ホバーの文。なければ空。
    fn hover(&mut self, path: &Path, (line, column): (usize, usize)) -> String {
        let hover = self.request("textDocument/hover", &at(path, line, column));
        hover["contents"]["value"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn exit_code(&mut self) -> Option<i32> {
        for _ in 0..500 {
            if let Some(status) = self.process.try_wait().unwrap() {
                return status.code();
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("サーバーが終わらない");
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.process.kill().ok();
        self.process.wait().ok();
    }
}

fn read(output: &mut impl std::io::BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if output.read_line(&mut line).ok()? == 0 {
            return None;
        }
        match line.trim_end() {
            "" => break,
            header => length = header.strip_prefix("Content-Length: ")?.parse().ok()?,
        }
    }
    let mut body = vec![0; length];
    output.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Taso Code と同じ書き方の URI。
fn uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for byte in path.to_str().unwrap().bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").unwrap();
        }
    }
    uri
}

fn at(path: &Path, line: usize, column: usize) -> Value {
    json!({
        "textDocument": {"uri": uri(path)},
        "position": {"line": line, "character": column},
    })
}

/// `text` の中の `needle` の先頭（ASCII だけの行で使う）。
fn place(text: &str, needle: &str) -> (usize, usize) {
    let offset = text.find(needle).unwrap_or_else(|| panic!("{needle}"));
    let before = &text[..offset];
    let line = before.matches('\n').count();
    (line, offset - before.rfind('\n').map_or(0, |at| at + 1))
}

/// `files` だけのプロジェクト。
fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("server")
        .join(name);
    fs::remove_dir_all(&root).ok();
    fs::create_dir_all(&root).unwrap();
    for (name, text) in files {
        write_file(&root.join(name), text);
    }
    root
}

fn write_file(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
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
                "hoverProvider": true,
                "completionProvider": {
                    "resolveProvider": true,
                    "triggerCharacters": [">", ":", "$", "\\", "@"],
                },
                "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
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
fn declarations_of_php_itself_have_hovers_but_no_place() {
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
        if needle != "$n" {
            assert_eq!(client.definition(&path, place), json!([]), "{needle}");
        }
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
        ("LIMIT", 0, "N\\LIMIT: int", Some(3)),
        ("NAME", 0, "N\\NAME: string", Some(4)),
        ("A::SIZE", 3, "N\\A::SIZE: float", Some(5)),
        ("A::TOTAL", 3, "N\\A::TOTAL: int", Some(5)),
        ("-A::SIZE", 4, "N\\A::SIZE: float", Some(5)),
        ("PHP_VERSION", 0, "PHP_VERSION: string", None),
    ] {
        let place = (6, line.find(needle).unwrap() + skip);
        assert_eq!(client.hover(&path, place), hover, "{needle}");
        let target: Vec<_> = target
            .map(|line| ("a.php".to_owned(), line))
            .into_iter()
            .collect();
        assert_eq!(client.defined(&path, place), target, "{needle}");
    }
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
    let mut client = Client::open(&root, &json!({}));
    let path = root.join("use.php");
    // 絵文字は、UTF-16 で 2 文字。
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
    assert_eq!(list["isIncomplete"], false);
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
fn comments_blanks_and_strings_have_no_answer() {
    let text = "<?php\nclass A {}\n// A\n/** @var A */\n$s = 'A' . \"A\";\n\n";
    let root = project("no_names", &[("a.php", text)]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, text);
    for place in [
        (2, 3),
        (3, 9),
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
        ("textDocument/completion", json!({}), -32601),
    ] {
        let id = client.send(method, &params);
        assert_eq!(client.response(id)["error"]["code"], code, "{method}");
    }

    // 書きかけのコード、深い入れ子、長い連結。
    let nested = format!("<?php\n$x = {}1;", "(".repeat(5000));
    let chained = format!("<?php\n$x = 'a'{};", " . 'a'".repeat(300));
    let brackets = "<?php\n".to_owned() + &"[{(".repeat(300);
    for text in [
        "<?php\nclass { function ( { $a->",
        "<?php\n$a = new ; $a->; A::; fn(",
        &nested,
        &chained,
        &brackets,
        "\0\0\0",
        "",
    ] {
        client.did_change(&path, &json!([{"text": text}]));
        client.did_open(&path, text);
        for column in [0, 1, 6, 21, 26] {
            client.definition(&path, (1, column));
            client.hover(&path, (1, column));
        }
    }
    client.did_change(&path, &json!([{"text": "<?php\nclass A {}\nnew A;\n"}]));
    assert_eq!(client.defined(&path, (2, 4)), [("a.php".into(), 1)]);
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
        assert_eq!(reports[0]["title"], "Indexing workspace");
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
