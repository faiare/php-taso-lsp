//! 保存していない文書と、複数の作業フォルダー。実行ファイルを起動し、標準入出力で話して確かめる。

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use taso_lsp_testing::client::{at, place, uri, write_file};

use client::{Client, project};

#[allow(dead_code, reason = "一部の項目だけを使う")]
mod client;

const REQUEST_FAILED: i64 = -32803;

const POST: &str = "<?php
namespace App;

class Post
{
    public function send(string $to): bool { return $to !== ''; }
}
";

const COMPOSER: &str = r#"{"autoload": {"psr-4": {"App\\": "app/"}}}"#;

/// 位置を尋ねる要求。`needle` の先頭から `shift` 文字後ろ。
fn ask(
    client: &mut Client,
    method: &str,
    (path, text): (&Path, &str),
    needle: &str,
    shift: usize,
) -> Value {
    client.request(method, &asked(method, (path, text), needle, shift))
}

fn asked(method: &str, (path, text): (&Path, &str), needle: &str, shift: usize) -> Value {
    let (line, column) = place(text, needle);
    let mut params = at(path, line, column + shift);
    if method == "textDocument/references" {
        params["context"] = json!({"includeDeclaration": true});
    }
    params
}

/// 場所それぞれの、URI と行。
fn places(found: &Value) -> Vec<(String, u64)> {
    let found = found.as_array().unwrap().iter();
    let mut places: Vec<_> = found
        .map(|place| {
            let uri = place["uri"].as_str().unwrap().to_owned();
            (uri, place["range"]["start"]["line"].as_u64().unwrap())
        })
        .collect();
    places.sort();
    places
}

fn codes(client: &mut Client, path: &Path) -> Vec<String> {
    let document = json!({"textDocument": {"uri": uri(path)}});
    let report = client.request("textDocument/diagnostic", &document);
    let items = report["items"].as_array().unwrap().iter();
    items
        .map(|item| item["code"].as_str().unwrap().to_owned())
        .collect()
}

fn labels(list: &Value) -> Vec<&str> {
    let items = list["items"].as_array().into_iter().flatten();
    items.map(|item| item["label"].as_str().unwrap()).collect()
}

/// 足し引きを受け取る相手として、`folders` を開く。
fn open(folders: &[&Path], mut capabilities: Value) -> Client {
    capabilities["workspace"]["workspaceFolders"] = json!(true);
    let mut client = Client::start();
    let result = client.request(
        "initialize",
        &json!({
            "processId": null,
            "rootUri": folders.first().map(|folder| uri(folder)),
            "workspaceFolders": listed(folders),
            "capabilities": capabilities,
        }),
    );
    assert_eq!(
        result["capabilities"]["workspace"]["workspaceFolders"],
        json!({"supported": true, "changeNotifications": true})
    );
    client.notify("initialized", &json!({}));
    client
}

fn listed(folders: &[&Path]) -> Value {
    let folders = folders.iter();
    folders
        .map(|folder| json!({"uri": uri(folder), "name": "a"}))
        .collect()
}

fn change_folders(client: &mut Client, removed: &[&Path], added: &[&Path]) {
    client.notify(
        "workspace/didChangeWorkspaceFolders",
        &json!({"event": {"removed": listed(removed), "added": listed(added)}}),
    );
}

/// 編集するファイルの URI。
fn edited(edit: &Value) -> Vec<&str> {
    let changes = edit["changes"].as_object().unwrap();
    let mut files: Vec<&str> = changes.keys().map(String::as_str).collect();
    files.sort_unstable();
    files
}

const DRAFT: &str = "<?php
use App\\Post;

class Draft { public int $size = 1; }

function first(Draft $draft): int { return $draft->size; }

$post = new Post();
$post->send('a');
$draft = new Draft();
echo $draft->size, first($draft);
";

/// どの要求にも、文書の中のものとプロジェクトのものの両方を答える。
#[test]
fn unsaved_documents_are_answered() {
    let root = project(
        "unsaved",
        &[("composer.json", COMPOSER), ("app/Post.php", POST)],
    );
    let post = uri(&root.join("app/Post.php"));
    for name in [
        "untitled:Untitled-1",
        "untitled:/new%20one/vendor/a.php",
        "memo://x/a?b#c",
    ] {
        let path = Path::new(name);
        let mut client = Client::open(&root, &json!({}));
        client.did_open(path, DRAFT);
        let here = (path, DRAFT);
        let own = |lines: &[u64]| {
            lines
                .iter()
                .map(|line| (name.to_owned(), *line))
                .collect::<Vec<_>>()
        };

        let mut get = |method: &str, needle: &str, shift| {
            ask(
                &mut client,
                &format!("textDocument/{method}"),
                here,
                needle,
                shift,
            )
        };
        assert_eq!(places(&get("definition", "size, first", 0)), own(&[3]));
        assert_eq!(places(&get("definition", "Post()", 0)), [(post.clone(), 3)]);
        assert_eq!(places(&get("definition", "send(", 0)), [(post.clone(), 5)]);
        // 下に実装のない、具体的なもの。
        assert_eq!(
            places(&get("implementation", "Draft { public", 0)),
            own(&[3])
        );
        assert_eq!(
            places(&get("implementation", "send(", 0)),
            [(post.clone(), 5)]
        );
        let hover = get("hover", "send(", 0);
        assert_eq!(
            hover["contents"]["value"],
            "App\\Post::send(string $to): bool"
        );
        assert_eq!(
            places(&get("references", "size, first", 0)),
            own(&[3, 5, 10])
        );
        let mut all = vec![(post.clone(), 3)];
        all.extend(own(&[1, 7]));
        all.sort();
        assert_eq!(places(&get("references", "Post()", 0)), all);
        assert_eq!(
            get("documentHighlight", "$draft = ", 1)
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let help = get("signatureHelp", "'a'", 0);
        assert_eq!(
            help["signatures"][0]["label"],
            "App\\Post::send(string $to): bool"
        );
        assert_eq!(labels(&get("completion", "send(", 0)), ["send"]);
        assert_eq!(labels(&get("completion", "size, first", 0)), ["size"]);
        assert!(codes(&mut client, path).is_empty());

        // プロジェクトのファイルから探しても、開いている間は見つかる。
        let found = ask(
            &mut client,
            "textDocument/references",
            (&root.join("app/Post.php"), POST),
            "Post\n",
            0,
        );
        assert_eq!(places(&found), all);
    }
}

/// 色分けとヒントも、プロジェクトの宣言を使って答える。Blade かは、開いたときの言語で決まる。
#[test]
fn unsaved_documents_have_tokens_and_hints() {
    let root = project(
        "unsaved_tokens",
        &[
            ("composer.json", COMPOSER),
            ("app/Post.php", POST),
            (
                "app/pair.php",
                "<?php\nfunction pair(int $first, int $second) {}\n",
            ),
        ],
    );
    let capabilities = json!({"textDocument": {"semanticTokens": {
        "requests": {"full": true, "range": true},
        "tokenTypes": ["class", "function", "method", "variable"],
        "tokenModifiers": [],
        "formats": ["relative"],
    }}});
    let mut client = Client::open(&root, &capabilities);
    let php = "<?php\n$post = new App\\Post; $post->send('a');\npair(1, 2);\n";
    let blade = "\n{{ $post }}\n{{ pair(1, 2) }}\n";
    for (name, language, text, tokens, columns) in [
        (
            "untitled:Untitled-1",
            "php",
            php,
            json!([
                1, 0, 5, 3, 0, 0, 16, 4, 0, 0, 0, 6, 5, 3, 0, 0, 7, 4, 2, 0, 1, 0, 4, 1, 0
            ]),
            [5, 8],
        ),
        (
            "memo://x/a?b#c",
            "blade",
            blade,
            json!([1, 3, 5, 3, 0, 1, 3, 4, 1, 0]),
            [8, 11],
        ),
    ] {
        client.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {
                "uri": name, "languageId": language, "version": 1, "text": text,
            }}),
        );
        let document = json!({"uri": name});
        let full = client.request(
            "textDocument/semanticTokens/full",
            &json!({"textDocument": document}),
        );
        assert_eq!(full["data"], tokens, "{name}");
        let range = json!({
            "start": {"line": 2, "character": 0},
            "end": {"line": 3, "character": 0},
        });
        let asked = json!({"textDocument": document, "range": range});
        let part = client.request("textDocument/semanticTokens/range", &asked);
        assert_eq!(part["data"].as_array().unwrap().len(), 5, "{name}");
        let hints = client.request("textDocument/inlayHint", &asked);
        let hints = hints.as_array().unwrap().iter();
        let shown: Vec<_> = hints
            .map(|hint| (&hint["label"], &hint["position"]))
            .collect();
        let at = |column: u32| json!({"line": 2, "character": column});
        assert_eq!(
            shown,
            [
                (&json!("first:"), &at(columns[0])),
                (&json!("second:"), &at(columns[1])),
            ],
            "{name}"
        );
    }
}

#[test]
fn unsaved_documents_follow_edits_until_they_are_closed() {
    let root = project("unsaved_edits", &[("app/Post.php", POST)]);
    let path = Path::new("untitled:Untitled-1");
    let mut client = Client::open(&root, &json!({}));
    let hover =
        |client: &mut Client, line| client.request("textDocument/hover", &at(path, line, 5));
    assert_eq!(hover(&mut client, 1), Value::Null);

    client.did_open(path, "<?php\nnew Draft;\n");
    let insertion =
        json!({"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 0}});
    client.did_change(
        path,
        &json!([{"range": insertion, "text": "class Draft {}\n"}]),
    );
    assert_eq!(hover(&mut client, 2)["contents"]["value"], "class Draft");
    client.did_change(
        path,
        &json!([{"text": "<?php\nfunction f() { return $none; }\n"}]),
    );
    assert_eq!(codes(&mut client, path), ["undefined-variable"]);
    client.did_change(path, &json!([{"text": "<?php\nclass {\n"}]));
    assert_eq!(codes(&mut client, path), ["syntax"]);
    client.did_change(path, &json!([{"text": "<?php\nclass Draft {}\n"}]));

    // 閉じると、宣言も消える。
    let other = root.join("app/Other.php");
    let text = "<?php\nnew \\Draft;\n";
    client.did_open(&other, text);
    assert_eq!(client.defined(&other, (1, 6)).len(), 1);
    client.did_close(path);
    assert_eq!(client.defined(&other, (1, 6)), []);
    assert_eq!(hover(&mut client, 1), Value::Null);
    assert!(codes(&mut client, path).is_empty());
}

/// `file:` でない文書の書き方は、URI でなく `languageId` で決まる。
#[test]
fn the_language_of_unsaved_documents_is_declared() {
    let root = project("unsaved_languages", &[("app/Post.php", POST)]);
    let mut client = Client::open(&root, &json!({}));
    let template = "<p>{{ (new App\\Post)->send('a') }}</p>\n";
    let place = place(template, "send");
    let blade = Path::new("untitled:Untitled-1");
    client.did_open_as("blade", blade, template);
    assert_eq!(
        client.hover(blade, place),
        "App\\Post::send(string $to): bool"
    );

    let php = Path::new("untitled:a.blade.php");
    client.did_open(php, template);
    assert_eq!(client.hover(php, place), "");

    for language in ["plaintext", "PHP", ""] {
        let path = PathBuf::from(format!("untitled:{language}.php"));
        client.did_open_as(language, &path, POST);
        assert_eq!(client.hover(&path, (3, 7)), "", "{language}");
        let id = client.send("textDocument/completion", &at(&path, 3, 7));
        assert_eq!(client.response(id)["result"], Value::Null);
    }

    // 言語を変えると、閉じて開き直してくる。
    client.did_close(blade);
    client.did_open(blade, POST);
    assert_eq!(client.hover(blade, (3, 7)), "class App\\Post");
}

/// 保存していない文書も編集するが、ファイルの名前は変えない。
#[test]
fn renaming_in_unsaved_documents_does_not_rename_files() {
    let files = [("composer.json", COMPOSER), ("app/Post.php", POST)];
    let root = project("unsaved_rename", &files);
    let accepts = json!({"workspace": {"workspaceEdit": {
        "documentChanges": true, "resourceOperations": ["rename"],
    }}});
    let mut client = Client::open(&root, &accepts);
    let draft = Path::new("untitled:Draft.php");
    client.did_open(draft, DRAFT);
    // ディスクにないファイル。
    let unsaved = root.join("app/Unsaved.php");
    let text = "<?php\nnamespace App;\nclass Unsaved {}\n";
    client.did_open(&unsaved, text);

    let mut rename = |(path, text), needle: &str| {
        let mut params = asked("textDocument/rename", (path, text), needle, 0);
        params["newName"] = json!("Renamed");
        let edit = client.request("textDocument/rename", &params);
        let changes = edit["documentChanges"].as_array().unwrap().iter();
        let changes = changes.map(|change| match change["kind"].as_str() {
            Some(kind) => (kind.to_owned(), change["oldUri"].clone(), 0),
            None => {
                let document = &change["textDocument"];
                let edits = change["edits"].as_array().unwrap().len();
                (
                    document["version"].to_string(),
                    document["uri"].clone(),
                    edits,
                )
            }
        });
        let mut changes: Vec<_> = changes.collect();
        changes.sort_by_key(|(kind, uri, _)| (uri.to_string(), kind.clone()));
        changes
    };
    let change = |kind: &str, path: &Path, count| (kind.to_owned(), json!(uri(path)), count);
    let post = root.join("app/Post.php");
    assert_eq!(rename((draft, DRAFT), "Draft {"), [change("1", draft, 3)]);
    assert_eq!(
        rename((&unsaved, text), "Unsaved {"),
        [change("1", &unsaved, 1)]
    );
    // ディスクにあるファイルの名前は、これまでどおり変える。
    assert_eq!(
        rename((draft, DRAFT), "Post()"),
        [
            change("null", &post, 1),
            change("rename", &post, 0),
            change("1", draft, 2)
        ]
    );

    // 断る文では、内側の名前を見せない。
    let mut params = asked("textDocument/rename", (&post, POST), "Post\n", 0);
    params["newName"] = json!("Post2");
    client.did_open(
        Path::new("untitled:b"),
        "<?php\nnamespace App;\nclass Post2 {}\n",
    );
    let id = client.send("textDocument/rename", &params);
    let refused = client.response(id);
    assert_eq!(refused["error"]["code"], REQUEST_FAILED);
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(message.contains("（untitled:b）"), "{message}");
}

#[test]
fn every_folder_is_searched_and_edited() {
    let user = "<?php\nnamespace Site;\nuse App\\Post;\nclass Page { function show(Post $post) { $post->send('a'); } }\n";
    let lib = project(
        "folders_lib",
        &[("composer.json", COMPOSER), ("app/Post.php", POST)],
    );
    let site = project(
        "folders_site",
        &[
            (
                "composer.json",
                r#"{"autoload": {"psr-4": {"Site\\": "src/"}}}"#,
            ),
            ("src/Page.php", user),
            ("vendor/a/b/C.php", "<?php\nnew \\App\\Post;\n"),
            ("config/a.yaml", "a: App\\Post\n"),
        ],
    );
    let mut client = open(&[&lib, &site], json!({}));
    let (post, page) = (lib.join("app/Post.php"), site.join("src/Page.php"));
    client.did_open(&page, user);
    assert_eq!(client.defined(&page, (3, 50)), [("Post.php".into(), 5)]);
    let found = ask(
        &mut client,
        "textDocument/references",
        (&post, POST),
        "send(",
        0,
    );
    assert_eq!(places(&found), [(uri(&post), 5), (uri(&page), 3)]);

    // どのフォルダーの `vendor` も、プロジェクトの外。残る名前は、どのフォルダーでも探す。
    let mut params = asked("textDocument/rename", (&post, POST), "Post\n", 0);
    params["newName"] = json!("Entry");
    client.others.clear();
    let edit = client.request("textDocument/rename", &params);
    assert_eq!(edited(&edit), [uri(&post), uri(&page)]);
    let shown = client
        .others
        .iter()
        .find(|sent| sent["method"] == "window/showMessage");
    let shown = shown.unwrap()["params"]["message"].as_str().unwrap();
    assert!(shown.contains("folders_site/config/a.yaml:1"), "{shown}");

    // 移した先の名前は、移した先のフォルダーの `composer.json` で決まる。
    let moved = json!({"files": [
        {"oldUri": uri(&post), "newUri": uri(&site.join("src/Model/Post.php"))},
    ]});
    let edit = client.request("workspace/willRenameFiles", &moved);
    assert_eq!(edited(&edit), [uri(&post), uri(&page)]);
    let namespace = &edit["changes"][uri(&post)][0]["newText"];
    assert_eq!(*namespace, "Site\\Model");
}

#[test]
fn folders_are_added_and_removed_while_running() {
    let first = project("changing_first", &[("a.php", "<?php\nnew B;\n")]);
    let second = project("changing_second", &[("b.php", "<?php\nclass B {}\n")]);
    let refreshes = json!({"workspace": {"diagnostics": {"refreshSupport": true}}});
    let mut client = open(&[&first], refreshes);
    let user = first.join("a.php");
    let place = (1, 4);
    assert_eq!(client.defined(&user, place), []);

    change_folders(&mut client, &[], &[&second]);
    assert_eq!(client.defined(&user, place), [("b.php".into(), 1)]);
    let is_refresh = |sent: &Value| sent["method"] == "workspace/diagnostic/refresh";
    assert!(client.others.iter().any(is_refresh));

    // 足したフォルダーの変更にも従う。
    write_file(&second.join("c.php"), "<?php\n\nclass B {}\n");
    client.file_changed(&second.join("c.php"), 1);
    assert_eq!(
        client.defined(&user, place),
        [("b.php".into(), 1), ("c.php".into(), 2)]
    );

    // 開いているファイルは、閉じるまで残る。
    client.did_open(&second.join("c.php"), "<?php\nclass B {}\n");
    change_folders(&mut client, &[&second], &[]);
    assert_eq!(client.defined(&user, place), [("c.php".into(), 1)]);
    client.did_close(&second.join("c.php"));
    assert_eq!(client.defined(&user, place), []);
    client.file_changed(&second.join("b.php"), 2);
    assert_eq!(client.defined(&user, place), []);

    // 索引を作り終える前に変わっても、最後のフォルダーに合う。
    let mut client = open(&[&second], json!({}));
    change_folders(&mut client, &[&second], &[&first]);
    change_folders(&mut client, &[&first], &[&first, &second]);
    assert_eq!(client.defined(&user, place).len(), 2);
}

/// 同じファイルを 2 度答えず、片方を除いても、もう片方のものは残る。
#[test]
fn folders_may_overlap() {
    let files = [
        ("a.php", "<?php\nnew \\App\\Post;\n"),
        ("inner/composer.json", COMPOSER),
        ("inner/app/Post.php", POST),
        ("inner/vendor/a/b/C.php", "<?php\nnew \\App\\Post;\n"),
        ("inner/storage/a.yaml", "App\\Post\n"),
    ];
    let outer = project("overlapping", &files);
    let inner = outer.join("inner");
    let (user, post) = (outer.join("a.php"), inner.join("app/Post.php"));
    let post_only = [("Post.php".to_owned(), 3)];
    for folders in [[&*outer, &*inner], [&*inner, &*outer]] {
        let mut client = open(&folders, json!({}));
        assert_eq!(client.defined(&user, (1, 10)), post_only);

        // 内側のフォルダーの決まりが効く。`vendor` と `storage` は、その直下のもの。
        let mut params = asked("textDocument/rename", (&post, POST), "Post\n", 0);
        params["newName"] = json!("Entry");
        client.others.clear();
        let edit = client.request("textDocument/rename", &params);
        assert_eq!(edited(&edit), [uri(&user), uri(&post)]);
        let is_shown = |sent: &Value| sent["params"]["message"].to_string().contains("yaml");
        assert!(!client.others.iter().any(is_shown));

        change_folders(&mut client, &[&inner], &[]);
        assert_eq!(client.defined(&user, (1, 10)), post_only);
        change_folders(&mut client, &[], &[&inner]);
        assert_eq!(client.defined(&user, (1, 10)), post_only);
        change_folders(&mut client, &[&outer], &[]);
        client.did_open(&user, "<?php\nnew \\App\\Post;\n");
        assert_eq!(client.defined(&user, (1, 10)), post_only);
        change_folders(&mut client, &[&inner], &[]);
        assert_eq!(client.defined(&user, (1, 10)), []);
    }
}

/// 別々のフォルダーのアプリの、同じ名前のビューと設定とコンポーネントを取り違えない。
#[test]
fn names_come_from_the_app_of_the_file() {
    let laravel = "<?php\nnamespace Illuminate\\Foundation;\nclass Application {}\n";
    let view = "<?php\nnamespace Illuminate\\View;\nclass Component {}\n";
    let helpers = "<?php\nfunction view($view = null) {}\nfunction config($key = null) {}\n";
    let app = |name: &str, own: &str| {
        let component = format!(
            "<?php\nnamespace App\\View\\Components;\nclass Card extends \\Illuminate\\View\\Component {{ function __construct(public int ${own}) {{}} }}\n"
        );
        let config = format!("<?php\nreturn ['{own}' => 1];\n");
        project(
            name,
            &[
                ("bootstrap/app.php", "<?php\n"),
                (
                    "vendor/laravel/framework/src/Illuminate/Foundation/Application.php",
                    laravel,
                ),
                ("app/View/Components/Card.php", &component),
                ("config/app.php", &config),
                ("resources/views/home.blade.php", "<x-card  />\n"),
                (&format!("resources/views/{own}.blade.php"), ""),
                (
                    "routes/web.php",
                    "<?php\nview('home');\nview('');\nconfig('app.');\nview('none');\n",
                ),
                (
                    "vendor/laravel/framework/src/Illuminate/View/Component.php",
                    view,
                ),
                (
                    "vendor/laravel/framework/src/Illuminate/Foundation/helpers.php",
                    helpers,
                ),
            ],
        )
    };
    let (first, second) = (app("apps_first", "one"), app("apps_second", "two"));
    // 1 つ目のアプリだけが、ほかの場所のビューも使う。
    let provider = "<?php\nfunction boot($finder) { $finder->addLocation('/a'); }\n";
    write_file(&first.join("app/provider.php"), provider);
    let mut client = open(&[&first, &second], json!({}));
    for (root, own, faults) in [
        (&first, "one", vec![]),
        (&second, "two", vec!["undefined-view"]),
    ] {
        let routes = root.join("routes/web.php");
        let template = root.join("resources/views/home.blade.php");
        let found = client.definition(&routes, (1, 7));
        assert_eq!(places(&found), [(uri(&template), 0)]);
        let views = client.request("textDocument/completion", &at(&routes, 2, 6));
        assert_eq!(labels(&views), ["home", own]);
        let config = client.request("textDocument/completion", &at(&routes, 3, 12));
        assert_eq!(labels(&config), [format!("app.{own}")]);
        assert_eq!(codes(&mut client, &routes), faults);
        let attributes = client.request("textDocument/completion", &at(&template, 0, 8));
        assert!(labels(&attributes).contains(&own), "{attributes}");
    }
}
