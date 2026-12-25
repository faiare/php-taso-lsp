//! LSP 3.18 への準拠。仕様の metaModel から作った入力を実行ファイルに送り、答えを仕様と照合する。
//!
//! 届いたメッセージの照合は `Client` がすべて行うので、ここではおもに、送る側の網羅と、型で表せない
//! 決まりを確かめる。照合は `tests/server.rs` のすべてのやり取りにも働く。
//!
//! 確かめていないもの:
//! - 単独の `\r` を行の終わりとすること。わざと従っていない（`src/server/position.rs`）。
//! - 読めないメッセージへの、番号が `null` の応答。`lsp-server` の型では送れない。
//! - 知らせに書かれた文字コードが UTF-8 でないときの誤り。`lsp-server` は `Content-Type` を読まない。

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::PathBuf;

use serde_json::{Value, json};

use client::{Client, at, place, project, spec, uri};

#[allow(dead_code, reason = "一部の項目だけを使う")]
#[path = "../client/mod.rs"]
mod client;
mod samples;

const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const NOT_INITIALIZED: i64 = -32002;
const REQUEST_CANCELLED: i64 = -32800;

/// 宣言できる機能をすべて宣言する相手。
fn everything() -> Value {
    let mut capabilities = samples::of("ClientCapabilities", "file:///").swap_remove(0);
    // 名前は仕様で決まっていて、型からは作れない。
    capabilities["textDocument"]["completion"]["completionItem"]["resolveSupport"] =
        json!({"properties": ["documentation", "detail"]});
    let names = |list| {
        let names = spec::named("enumerations", "name", list).unwrap()["values"].as_array();
        let names = names.unwrap().iter().map(|value| value["value"].clone());
        Value::Array(names.collect())
    };
    let tokens = &mut capabilities["textDocument"]["semanticTokens"];
    tokens["tokenTypes"] = names("SemanticTokenTypes");
    tokens["tokenModifiers"] = names("SemanticTokenModifiers");
    capabilities
}

const CODE: &str = "<?php
namespace App;

use DateTime;

/** A post. */
class Post
{
    /** The limit. */
    const LIMIT = 1;

    /** Sends it. */
    public function send(string $to, int $times = 1): bool
    {
        return $to !== '' && $times < self::LIMIT;
    }
}

enum Suit { case Hearts; }

$post = new Post();
$post->send('a', 2);
Post::LIMIT;
Suit::Hearts;
";

/// 誤りと、書きかけのコードを持つプロジェクト。
fn sample(name: &str) -> (PathBuf, PathBuf) {
    let files = [
        (
            "composer.json",
            r#"{"autoload": {"psr-4": {"App\\": "src/"}}}"#,
        ),
        ("src/Post.php", CODE),
    ];
    let root = project(&format!("conformance_{name}"), &files);
    let path = root.join("src/Post.php");
    (root, path)
}

fn asks(client: &mut Client, method: &str, params: &Value) -> Value {
    let id = client.send(method, params);
    client.response(id)
}

fn params_of(message: &Value, uri: &str) -> Vec<Value> {
    match message["params"]["name"].as_str() {
        Some(name) => samples::of(name, uri),
        None => vec![Value::Null],
    }
}

/// 照合する側が、誤りを見つけられること。
#[test]
fn the_checker_accepts_samples_and_rejects_mistakes() {
    for list in ["requests", "notifications"] {
        for message in spec::sent_by_clients(list) {
            let Some(name) = message["params"]["name"].as_str() else {
                continue;
            };
            let samples = samples::of(name, "file:///a.php");
            assert!(!samples.is_empty(), "{name}");
            for sample in samples {
                spec::check(name, &sample).unwrap();
            }
        }
    }

    let range = |start: u32, end: u32| {
        json!({
            "start": {"line": 0, "character": start}, "end": {"line": 0, "character": end},
        })
    };
    for (name, value) in [
        ("Position", json!({"line": 0})),
        ("Position", json!({"line": -1, "character": 0})),
        ("Position", json!({"line": 0, "character": 1_u64 << 31})),
        ("Position", json!({"line": 0, "character": 0, "colum": 0})),
        ("Range", range(2, 1)),
        ("MarkupContent", json!({"kind": "html", "value": ""})),
        ("Location", json!({"uri": "/a.php", "range": range(0, 1)})),
        (
            "Location",
            json!({"uri": "file:///a b.php", "range": range(0, 1)}),
        ),
        ("CompletionItem", json!({"label": "a", "detail": null})),
        ("CompletionItem", json!({"label": "a", "kind": 26})),
    ] {
        assert!(spec::check(name, &value).is_err(), "{name}: {value}");
    }

    let edit = |start, end| json!({"range": range(start, end), "newText": ""});
    let nothing = json!({});
    for (method, params, result) in [
        (
            "textDocument/hover",
            json!({}),
            json!({"contents": {"kind": "markdown", "value": ""}}),
        ),
        (
            "textDocument/definition",
            json!({}),
            json!([{
                "targetUri": "file:///a", "targetRange": range(0, 1),
                "targetSelectionRange": range(0, 1),
            }]),
        ),
        (
            "textDocument/implementation",
            json!({}),
            json!([{
                "targetUri": "file:///a", "targetRange": range(0, 1),
                "targetSelectionRange": range(0, 1),
            }]),
        ),
        (
            "textDocument/completion",
            json!({"position": {"line": 0, "character": 3}}),
            json!([{"label": "a", "textEdit": edit(0, 2)}]),
        ),
        (
            "textDocument/completion",
            json!({"position": {"line": 0, "character": 1}}),
            json!([{
                "label": "a", "textEdit": edit(0, 2), "additionalTextEdits": [edit(1, 3)],
            }]),
        ),
        (
            "completionItem/resolve",
            json!({"label": "a"}),
            json!({"label": "b"}),
        ),
        (
            "textDocument/rename",
            json!({}),
            json!({"documentChanges": []}),
        ),
        (
            "textDocument/rename",
            json!({}),
            json!({"changes": {"file:///a": [edit(0, 2), edit(1, 3)]}}),
        ),
        (
            "textDocument/codeAction",
            json!({"context": {"diagnostics": []}}),
            json!([{"title": "a", "kind": "quickfix"}]),
        ),
        (
            "textDocument/diagnostic",
            json!({}),
            json!({"kind": "full", "items": [{"range": range(0, 1), "message": "", "tags": [1]}]}),
        ),
        // 相手は、どの種類も知らない。
        (
            "textDocument/semanticTokens/full",
            json!({}),
            json!({"data": [0, 0, 1, 0, 0]}),
        ),
        (
            "textDocument/inlayHint",
            json!({"range": range(0, 1)}),
            json!([{"position": {"line": 0, "character": 2}, "label": "a"}]),
        ),
        (
            "textDocument/inlayHint",
            json!({"range": range(0, 1)}),
            json!([{"position": {"line": 0, "character": 1}, "label": ""}]),
        ),
        (
            "textDocument/documentSymbol",
            json!({}),
            json!([{
                "name": "a", "kind": 5, "range": range(0, 1), "selectionRange": range(0, 1),
            }]),
        ),
        (
            "textDocument/documentSymbol",
            json!({}),
            json!([{
                "name": "a", "kind": 22, "location": {"uri": "file:///a", "range": range(0, 1)},
            }]),
        ),
        (
            "workspace/symbol",
            json!({}),
            json!([{
                "name": " ", "kind": 5, "location": {"uri": "file:///a", "range": range(0, 1)},
            }]),
        ),
        (
            "workspace/symbol",
            json!({}),
            json!([{"name": "a", "kind": 5, "location": {"uri": "file:///a"}}]),
        ),
        (
            "textDocument/formatting",
            json!({}),
            json!([
                {"range": range(0, 2), "newText": ""},
                {"range": range(1, 3), "newText": ""},
            ]),
        ),
        (
            "textDocument/rangeFormatting",
            json!({"range": range(1, 2)}),
            json!([{"range": range(0, 2), "newText": ""}]),
        ),
    ] {
        let response = json!({"id": 1, "result": result});
        let checked = spec::check_response(method, &params, &response, &nothing);
        assert!(checked.is_err(), "{method}: {result}");
    }
    let nests = json!({"textDocument": {
        "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
    }});
    let symbol = |name: Value| {
        json!({"id": 1, "result": [{
            "name": "a", "kind": 5, "range": range(1, 2), "selectionRange": name,
        }]})
    };
    for (name, holds) in [(range(1, 2), true), (range(0, 2), false)] {
        let method = "textDocument/documentSymbol";
        let checked = spec::check_response(method, &nothing, &symbol(name), &nests);
        assert_eq!(checked.is_ok(), holds, "{checked:?}");
    }
    for response in [
        json!({}),
        json!({"result": null, "error": {"code": 1, "message": ""}}),
    ] {
        assert!(spec::check_response("shutdown", &nothing, &response, &nothing).is_err());
    }
    for (message, expected) in [
        (
            json!({"id": 1, "method": "workspace/diagnostic/refresh"}),
            "宣言していない",
        ),
        (
            json!({"method": "textDocument/didOpen", "params": {}}),
            "送れない",
        ),
        (json!({"method": "window/none"}), "仕様にない"),
    ] {
        let error = spec::check_sent(&message, &nothing).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

/// 3.18 のどの項目を書いた `initialize` も受け取れること。
#[test]
fn every_form_of_initialize_is_accepted() {
    let (root, _) = sample("initialize");
    let all = samples::of("InitializeParams", &uri(&root));
    assert!(all.len() > 2);
    std::thread::scope(|scope| {
        for params in all {
            scope.spawn(move || {
                let mut client = Client::start();
                let answer = asks(&mut client, "initialize", &params);
                assert!(answer.get("error").is_none(), "{answer}: {params}");
                client.notify("initialized", &json!({}));
                client.finish();
            });
        }
    });
}

/// 宣言した要求には必ず答え、ほかは `MethodNotFound` で断る。
#[test]
fn announced_requests_are_answered_and_others_are_refused() {
    let (root, path) = sample("requests");
    let mut client = Client::start();
    let announced = client.initialize(&root, &everything())["capabilities"].clone();
    client.did_open(&path, CODE);
    let mut answered = BTreeSet::new();
    for request in spec::sent_by_clients("requests") {
        let method = request["method"].as_str().unwrap();
        if ["initialize", "shutdown"].contains(&method) {
            continue;
        }
        let provider = request["serverCapability"].as_str();
        let is_announced = provider.is_some_and(|path| spec::is_supported(&announced, path));
        for params in params_of(request, &uri(&path)) {
            let answer = asks(&mut client, method, &params);
            let code = &answer["error"]["code"];
            if is_announced {
                assert_ne!(*code, METHOD_NOT_FOUND, "{method}");
                assert_ne!(*code, INVALID_PARAMS, "{answer}: {params}");
                answered.insert(method);
            } else {
                assert_eq!(*code, METHOD_NOT_FOUND, "{method}: {answer}");
            }
        }
    }
    let expected = [
        "completionItem/resolve",
        "textDocument/codeAction",
        "textDocument/completion",
        "textDocument/definition",
        "textDocument/diagnostic",
        "textDocument/documentHighlight",
        "textDocument/documentSymbol",
        "textDocument/formatting",
        "textDocument/hover",
        "textDocument/implementation",
        "textDocument/inlayHint",
        "textDocument/prepareRename",
        "textDocument/rangeFormatting",
        "textDocument/references",
        "textDocument/rename",
        "textDocument/semanticTokens/full",
        "textDocument/semanticTokens/range",
        "textDocument/signatureHelp",
        "workspace/symbol",
        "workspace/willRenameFiles",
    ];
    assert!(answered.iter().eq(&expected), "{answered:?}");

    let answer = asks(&mut client, "$/unknown", &json!({}));
    assert_eq!(answer["error"]["code"], METHOD_NOT_FOUND);
}

/// どの知らせも、読めないことがなく、応答も返さない。
#[test]
fn every_notification_is_read() {
    let (root, path) = sample("notifications");
    let mut client = Client::open(&root, &everything());
    let mut sent = 0;
    for notification in spec::sent_by_clients("notifications") {
        let method = notification["method"].as_str().unwrap();
        if method == "exit" {
            continue;
        }
        for params in params_of(notification, &uri(&path)) {
            client.notify(method, &params);
            sent += 1;
        }
    }
    assert!(sent > 100, "{sent}");
    client.notify("$/unknown", &json!({"a": 1}));
    // 応答が返れば、`Client` が待っていないものとして失敗する。
    let last = json!([{"text": "<?php\nclass Last {}\nnew Last;\n"}]);
    client.did_open(&path, "");
    client.did_change(&path, &last);
    let found = client.definition(&path, (2, 5));
    assert_eq!(found[0]["targetRange"]["start"]["line"], 1);
    let errors = client.finish();
    assert!(!errors.contains("cannot read"), "{errors}");
    assert!(!errors.contains("unreadable"), "{errors}");
}

/// 仕様の「Server lifecycle」。
#[test]
fn the_session_follows_the_lifecycle() {
    let (root, path) = sample("lifecycle");
    let mut client = Client::start();
    for request in spec::sent_by_clients("requests") {
        let method = request["method"].as_str().unwrap();
        if method != "initialize" {
            let params = params_of(request, &uri(&path)).swap_remove(0);
            let answer = asks(&mut client, method, &params);
            assert_eq!(answer["error"]["code"], NOT_INITIALIZED, "{method}");
        }
    }
    // `initialize` の前の知らせは捨てる。
    client.did_open(&path, "<?php\nclass Dropped {}\nnew Dropped;\n");
    client.initialize(&root, &json!({}));
    let hover = client.hover(&path, (6, 7));
    assert_eq!(hover, "class App\\Post\n\nA post.");

    // `initialize` は 1 度だけ。断っても、話は続けられる。
    let again = json!({"processId": null, "rootUri": null, "capabilities": {}});
    let id = client.send("textDocument/hover", &at(&path, 6, 7));
    client.send_as(&json!("again"), "initialize", &again);
    assert!(client.response(id).get("result").is_some());
    let refused = client.response_to(&json!("again"));
    assert_eq!(refused["error"]["code"], INVALID_REQUEST);
    assert_eq!(client.hover(&path, (6, 7)), hover);

    client.request("shutdown", &Value::Null);
    let answer = asks(&mut client, "textDocument/hover", &at(&path, 6, 7));
    assert_eq!(answer["error"]["code"], INVALID_REQUEST);
    client.notify("exit", &Value::Null);
    assert_eq!(client.exit_code(), Some(0));

    // `initialize` がなくても `exit` で終わる。`shutdown` がなければ 1。
    let mut client = Client::start();
    client.notify("exit", &Value::Null);
    assert_eq!(client.exit_code(), Some(1));
}

/// 番号は整数でも文字列でもよく、`1` と `"1"` は別のもの。
#[test]
fn ids_are_returned_as_they_were_sent() {
    let (root, path) = sample("ids");
    let mut client = Client::open(&root, &json!({}));
    let ids = [
        json!(1000),
        json!("1000"),
        json!(-1),
        json!(""),
        json!("あ"),
    ];
    for id in &ids {
        client.send_as(id, "textDocument/hover", &at(&path, 6, 7));
    }
    let mut left = ids.to_vec();
    while !left.is_empty() {
        let answer = client.receive();
        assert!(answer.get("result").is_some(), "{answer}");
        let at = left.iter().position(|id| *id == answer["id"]).unwrap();
        left.remove(at);
    }

    // 取り消しは、文字列の番号でもできる。取り消されても、必ず応える。
    let mut client = Client::start();
    client.initialize(&root, &json!({}));
    client.send_as(&json!("7"), "textDocument/references", &{
        let mut params = at(&path, 6, 7);
        params["context"] = json!({"includeDeclaration": true});
        params
    });
    client.notify("$/cancelRequest", &json!({"id": 7}));
    client.notify("$/cancelRequest", &json!({"id": "7"}));
    let answer = client.receive();
    assert_eq!(answer["id"], "7");
    let is_answered = answer.get("result").is_some();
    assert!(
        is_answered || answer["error"]["code"] == REQUEST_CANCELLED,
        "{answer}"
    );
}

/// 仕様の「Header Part」。
#[test]
fn headers_are_read_as_specified() {
    let (root, path) = sample("headers");
    let mut client = Client::open(&root, &json!({}));
    for (n, header) in [
        "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n",
        // 前の版の書き方。
        "Content-Type: application/vscode-jsonrpc; charset=utf8\r\nContent-Length: {}\r\n\r\n",
        // HTTP と同じく、名前の大文字と小文字は区別しない。
        "content-length: {}\r\n\r\n",
    ]
    .into_iter()
    .enumerate()
    {
        // 長さは、文字でなくバイトで数える。
        let text = format!("<?php\n/* あ😀 */ class C{n} {{}}\nnew C{n};\n");
        let opened = json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
            "textDocument": {"uri": uri(&path), "languageId": "php", "version": n, "text": text},
        }})
        .to_string();
        let header = header.replace("{}", &opened.len().to_string());
        let message = [header.as_bytes(), opened.as_bytes()].concat();
        // 途中で切れて届いても読める。
        for part in message.chunks(7) {
            client.input.write_all(part).unwrap();
            client.input.flush().unwrap();
        }
        assert_eq!(
            client.defined(&path, (2, 5)),
            [("Post.php".into(), 1)],
            "{n}"
        );
    }
}

/// 相手の宣言によらず、どの機能も中身のある答えを返し、その形が宣言に合うこと。
#[test]
fn answers_fit_what_the_client_declared() {
    let (root, path) = sample("answers");
    let users = "\n(new \\App\\Post)->se;\n\\App\\Post::LI;\n\\App\\Suit::He;\n";
    let text = format!("{CODE}{users}");
    let formats = |formats: Value| {
        json!({"textDocument": {
            "hover": {"contentFormat": formats},
            "completion": {"completionItem": {"documentationFormat": formats}},
        }})
    };
    // ホバーだけが Markdown を受け取る相手。
    let hover_only = json!({"textDocument": {"hover": {"contentFormat": ["markdown"]}}});
    let tags_of =
        |feature: &str| json!({"textDocument": {feature: {"tagSupport": {"valueSet": [1, 2]}}}});
    let kinds = json!({"textDocument": {"completion": {"completionItemKind": {
        "valueSet": (1..=25).collect::<Vec<_>>(),
    }}}});
    // 宣言、ホバーの形式、候補の説明の形式、使わない `use` の印、候補の定数の種類。
    for (capabilities, hovers, documents, has_tags, constant) in [
        (json!({}), "plaintext", "plaintext", false, 12),
        (everything(), "plaintext", "plaintext", true, 21),
        (
            formats(json!(["markdown", "plaintext"])),
            "markdown",
            "markdown",
            false,
            12,
        ),
        // 先に書いた形式を望む。
        (
            formats(json!(["plaintext", "markdown"])),
            "plaintext",
            "plaintext",
            false,
            12,
        ),
        (hover_only, "markdown", "plaintext", false, 12),
        // 3.18 と、3.17 までの書く場所。
        (tags_of("diagnostic"), "plaintext", "plaintext", true, 12),
        (
            tags_of("publishDiagnostics"),
            "plaintext",
            "plaintext",
            true,
            12,
        ),
        (kinds, "plaintext", "plaintext", false, 21),
    ] {
        let mut client = Client::open(&root, &capabilities);
        client.did_open(&path, &text);
        let here = |needle: &str, shift: usize| {
            let (line, column) = place(&text, needle);
            at(&path, line, column + shift)
        };
        let class = here("Post\n{", 1);

        let hover = client.request("textDocument/hover", &class);
        assert_eq!(hover["contents"]["kind"], hovers, "{capabilities}");

        let mut complete = |needle: &str| {
            let list = client.request("textDocument/completion", &here(needle, needle.len() - 1));
            let items = list["items"].as_array().unwrap();
            assert!(!items.is_empty(), "{needle}");
            let resolved = client.request("completionItem/resolve", &items[0]);
            assert!(resolved["detail"].is_string(), "{resolved}");
            resolved
        };
        let method = complete("->se;");
        assert_eq!(method["documentation"]["kind"], documents, "{capabilities}");
        assert_eq!(complete("::LI;")["kind"], constant);
        let case = if constant == 21 { 20 } else { 12 };
        assert_eq!(complete("::He;")["kind"], case);

        let help = client.request("textDocument/signatureHelp", &here(", 2);", 2));
        assert_eq!(help["activeParameter"], 1);

        let document = json!({"textDocument": {"uri": uri(&path)}});
        let report = client.request("textDocument/diagnostic", &document);
        let items = report["items"].as_array().unwrap();
        let unused = items.iter().find(|item| item["code"] == "unused-import");
        assert_eq!(
            unused.unwrap().get("tags").is_some(),
            has_tags,
            "{capabilities}"
        );

        // 入れ子で受け取れるかと、`EnumMember` を知っているか。
        let is_everything = capabilities == everything();
        let symbols = client.request("textDocument/documentSymbol", &document);
        let symbols = symbols.as_array().unwrap();
        assert_eq!(symbols.len(), if is_everything { 1 } else { 6 });
        assert_eq!(symbols[0]["name"], "App");
        assert_eq!(symbols[0].get("children").is_some(), is_everything);
        let found = client.request("workspace/symbol", &json!({"query": "hearts"}));
        assert_eq!(found[0]["name"], "Hearts");
        assert_eq!(found[0]["kind"], if is_everything { 22 } else { 14 });

        let mut references = class.clone();
        references["context"] = json!({"includeDeclaration": true});
        for (method, params) in [
            ("textDocument/definition", &class),
            ("textDocument/implementation", &class),
            ("textDocument/references", &references),
            ("textDocument/documentHighlight", &class),
        ] {
            let found = client.request(method, params);
            assert!(!found.as_array().unwrap().is_empty(), "{method}");
        }
        let prepared = client.request("textDocument/prepareRename", &class);
        assert_eq!(prepared["placeholder"], "Post");

        let mut renaming = class.clone();
        renaming["newName"] = json!("Entry");
        let moved = json!({"files": [
            {"oldUri": uri(&path), "newUri": uri(&root.join("src/Entry.php"))},
        ]});
        for (method, params) in [
            ("textDocument/rename", renaming),
            ("workspace/willRenameFiles", moved),
        ] {
            let edit = client.request(method, &params);
            let changes = edit.get("changes").or_else(|| edit.get("documentChanges"));
            let is_empty = match changes.unwrap() {
                Value::Array(changes) => changes.is_empty(),
                changes => changes.as_object().unwrap().is_empty(),
            };
            assert!(!is_empty, "{method}: {edit}");
        }
    }
}
