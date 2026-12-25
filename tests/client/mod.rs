//! 実行ファイルを起動し、標準入出力で話す相手。届いたメッセージは、すべて LSP 3.18 の仕様と照合する。

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use std::{fs, thread};

use serde_json::{Value, json};

pub mod spec;

/// 言語サーバーの相手。
pub struct Client {
    pub process: Child,
    pub input: ChildStdin,
    incoming: Receiver<Value>,
    /// 応答を待つ間に届いた、ほかのメッセージ。
    pub others: Vec<Value>,
    last_id: i64,
    /// `initialize` で宣言した機能。
    capabilities: Value,
    /// まだ応答のない要求の、番号とメソッドとパラメーター。
    pending: HashMap<String, (String, Value)>,
    is_initialized: bool,
    /// 開いているファイルの、URI と内容。
    documents: HashMap<String, String>,
    /// 開いている文書の URI。
    opened: HashSet<String>,
    errors: Option<ChildStderr>,
}

impl Client {
    pub fn start() -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_php-taso-lsp"))
            // 配布したときと同じスタックの大きさで試す（`.cargo/config.toml`）。
            .env_remove("RUST_MIN_STACK")
            // 標準の宣言のファイルを、利用者の一時ディレクトリに置かない。
            .env("TMPDIR", env!("CARGO_TARGET_TMPDIR"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = process.stdin.take().unwrap();
        let errors = process.stderr.take();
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
            capabilities: Value::Null,
            pending: HashMap::new(),
            is_initialized: false,
            documents: HashMap::new(),
            opened: HashSet::new(),
            errors,
        }
    }

    /// `root` を開いて、`initialize` を済ませる。
    pub fn open(root: &Path, capabilities: &Value) -> Self {
        let mut client = Self::start();
        client.initialize(root, capabilities);
        client
    }

    pub fn initialize(&mut self, root: &Path, capabilities: &Value) -> Value {
        self.initialize_in(Some("ja"), root, capabilities)
    }

    /// 画面の言語 `locale` を伝えて、`initialize` を済ませる。
    pub fn initialize_in(
        &mut self,
        locale: Option<&str>,
        root: &Path,
        capabilities: &Value,
    ) -> Value {
        let mut params = json!({
            "processId": null,
            "rootUri": uri(root),
            "workspaceFolders": [{"uri": uri(root), "name": "test"}],
            "capabilities": capabilities,
        });
        // 省けるが、`null` とは書けない。
        if let Some(locale) = locale {
            params["locale"] = json!(locale);
        }
        let result = self.request("initialize", &params);
        self.notify("initialized", &json!({}));
        result
    }

    pub fn write(&mut self, body: &str) {
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    pub fn notify(&mut self, method: &str, params: &Value) {
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        if !params.is_null() {
            message["params"] = params.clone();
        }
        self.write(&message.to_string());
    }

    /// 要求を送り、番号を返す。
    pub fn send(&mut self, method: &str, params: &Value) -> i64 {
        self.last_id += 1;
        let id = self.last_id;
        self.send_as(&json!(id), method, params);
        id
    }

    /// 番号を決めて要求を送る。
    pub fn send_as(&mut self, id: &Value, method: &str, params: &Value) {
        if method == "initialize" {
            self.capabilities = params["capabilities"].clone();
        }
        let mut asked = params.clone();
        self.clamp(&mut asked);
        self.pending
            .insert(id.to_string(), (method.to_owned(), asked));
        let mut message = json!({"jsonrpc": "2.0", "id": id, "method": method});
        // `params` のない要求（`shutdown`）に、`null` は書けない。
        if !params.is_null() {
            message["params"] = params.clone();
        }
        self.write(&message.to_string());
    }

    /// 行末より後の位置は、仕様のとおり行末とする。最後の行より後は決まりがないので、サーバーと同じく
    /// 内容の終わりとする。
    fn clamp(&self, params: &mut Value) {
        let uri = params["textDocument"]["uri"].as_str();
        let Some(text) = uri.and_then(|uri| self.documents.get(uri)) else {
            return;
        };
        let Some(line) = params["position"]["line"].as_u64() else {
            return;
        };
        let lines: Vec<&str> = text.split('\n').collect();
        let last = lines.len() - 1;
        let is_after = line > last as u64;
        let line = usize::try_from(line).unwrap_or(last).min(last);
        let line_text = lines[line].trim_end_matches('\r');
        // サーバーは、受け付ける相手には UTF-8 を選ぶ。
        let encodings = &self.capabilities["general"]["positionEncodings"];
        let accepted = encodings.as_array().into_iter().flatten();
        let length = if accepted.into_iter().any(|encoding| encoding == "utf-8") {
            line_text.len()
        } else {
            line_text.encode_utf16().count()
        } as u64;
        let column = params["position"]["character"].as_u64();
        let column = column.filter(|_| !is_after).unwrap_or(length);
        params["position"] = json!({"line": line, "character": column.min(length)});
    }

    pub fn receive(&mut self) -> Value {
        let message = self
            .incoming
            .recv_timeout(Duration::from_secs(60))
            .expect("サーバーが応えない");
        if let Err(error) = self.check(&message) {
            panic!("LSP の仕様に合わない: {error}");
        }
        message
    }

    /// 届いたメッセージが、仕様どおりか。
    fn check(&mut self, message: &Value) -> Result<(), String> {
        if message["jsonrpc"] != "2.0" {
            return Err(format!("jsonrpc が 2.0 でない: {message}"));
        }
        let expected: &[&str] = if message.get("method").is_some() {
            &["jsonrpc", "id", "method", "params"]
        } else {
            &["jsonrpc", "id", "result", "error"]
        };
        let mut names = message.as_object().unwrap().keys();
        if let Some(unknown) = names.find(|name| !expected.contains(&name.as_str())) {
            return Err(format!("仕様にない {unknown}: {message}"));
        }
        if let Some(method) = message["method"].as_str() {
            // `initialize` に応えるまでに送れるもの（進み具合は、頼んでいないので送れない）。
            let early = [
                "window/showMessage",
                "window/logMessage",
                "window/showMessageRequest",
                "telemetry/event",
            ];
            if !self.is_initialized && !early.contains(&method) {
                return Err(format!("initialize に応える前に送った: {message}"));
            }
            return spec::check_sent(message, &self.capabilities);
        }
        let asked = self.pending.remove(&message["id"].to_string());
        let (method, params) = asked.ok_or_else(|| format!("待っていない応答: {message}"))?;
        self.is_initialized |= method == "initialize" && message.get("result").is_some();
        spec::check_response(&method, &params, message, &self.capabilities)?;
        spec::check_uris(&message["result"], &self.opened)
    }

    /// `id` への応答の全体。
    pub fn response(&mut self, id: i64) -> Value {
        self.response_to(&json!(id))
    }

    pub fn response_to(&mut self, id: &Value) -> Value {
        let is_answer = |message: &Value| message["id"] == *id && message.get("method").is_none();
        // 後に送った要求の答えが、先に届いていることがある。
        if let Some(at) = self.others.iter().position(is_answer) {
            return self.others.remove(at);
        }
        loop {
            let message = self.receive();
            if is_answer(&message) {
                return message;
            }
            self.others.push(message);
        }
    }

    pub fn request(&mut self, method: &str, params: &Value) -> Value {
        let id = self.send(method, params);
        let response = self.response(id);
        assert!(response.get("error").is_none(), "{method}: {response}");
        response["result"].clone()
    }

    pub fn did_open(&mut self, path: &Path, text: &str) {
        self.did_open_as("php", path, text);
    }

    pub fn did_open_as(&mut self, language: &str, path: &Path, text: &str) {
        self.documents.insert(uri(path), text.to_owned());
        self.opened.insert(uri(path));
        self.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {
                "uri": uri(path), "languageId": language, "version": 1, "text": text
            }}),
        );
    }

    pub fn did_change(&mut self, path: &Path, changes: &Value) {
        // 一部だけの変更は、サーバーと同じ計算をしないよう、追わない。
        let last = changes.as_array().and_then(|changes| changes.last());
        match last.filter(|change| change.get("range").is_none()) {
            Some(change) => {
                let text = change["text"].as_str().unwrap().to_owned();
                self.documents.insert(uri(path), text);
            }
            None => {
                self.documents.remove(&uri(path));
            }
        }
        self.notify(
            "textDocument/didChange",
            &json!({
                "textDocument": {"uri": uri(path), "version": 2},
                "contentChanges": changes,
            }),
        );
    }

    pub fn did_close(&mut self, path: &Path) {
        self.documents.remove(&uri(path));
        self.opened.remove(&uri(path));
        self.notify(
            "textDocument/didClose",
            &json!({"textDocument": {"uri": uri(path)}}),
        );
    }

    /// `kind` は、作成が 1、変更が 2、削除が 3。
    pub fn file_changed(&mut self, path: &Path, kind: u32) {
        self.notify(
            "workspace/didChangeWatchedFiles",
            &json!({"changes": [{"uri": uri(path), "type": kind}]}),
        );
    }

    pub fn definition(&mut self, path: &Path, (line, column): (usize, usize)) -> Value {
        self.request("textDocument/definition", &at(path, line, column))
    }

    /// 定義の、ファイルの名前と行。
    pub fn defined(&mut self, path: &Path, place: (usize, usize)) -> Vec<(String, u64)> {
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
    pub fn hover(&mut self, path: &Path, (line, column): (usize, usize)) -> String {
        let hover = self.request("textDocument/hover", &at(path, line, column));
        hover["contents"]["value"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    pub fn exit_code(&mut self) -> Option<i32> {
        for _ in 0..500 {
            if let Some(status) = self.process.try_wait().unwrap() {
                return status.code();
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("サーバーが終わらない");
    }

    /// 終わらせて、標準エラーに出したものを返す。
    pub fn finish(mut self) -> String {
        self.request("shutdown", &Value::Null);
        self.notify("exit", &Value::Null);
        assert_eq!(self.exit_code(), Some(0));
        let mut written = String::new();
        let mut errors = self.errors.take().unwrap();
        errors.read_to_string(&mut written).unwrap();
        written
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
        let line = line
            .strip_suffix("\r\n")
            .expect("ヘッダーの行が CRLF で終わらない");
        match line {
            "" => break,
            header => length = header.strip_prefix("Content-Length: ")?.parse().ok()?,
        }
    }
    let mut body = vec![0; length];
    output.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Taso Code と同じ書き方の URI。絶対パスでなければ、`untitled:` などの URI をそのまま書いたもの。
pub fn uri(path: &Path) -> String {
    if path.is_relative() {
        return path.to_str().unwrap().to_owned();
    }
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

pub fn at(path: &Path, line: usize, column: usize) -> Value {
    json!({
        "textDocument": {"uri": uri(path)},
        "position": {"line": line, "character": column},
    })
}

/// `text` の中の `needle` の先頭（ASCII だけの行で使う）。
pub fn place(text: &str, needle: &str) -> (usize, usize) {
    let offset = text.find(needle).unwrap_or_else(|| panic!("{needle}"));
    let before = &text[..offset];
    let line = before.matches('\n').count();
    (line, offset - before.rfind('\n').map_or(0, |at| at + 1))
}

/// `files` だけのプロジェクト。
pub fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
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

pub fn write_file(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}
