//! 実行ファイルを起動し、標準入出力で話す相手。届いたメッセージは、すべて LSP 3.18 の仕様と照合する。
//!
//! 話し方と型の照合は `taso_lsp_testing`、機能ごとの決まりは [`rules`]。

use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use taso_lsp_testing::client::{self, at};

pub mod rules;

/// 言語サーバーの相手。
pub struct Client(client::Client);

impl Deref for Client {
    type Target = client::Client;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Client {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Client {
    pub fn start() -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_php-taso-lsp"));
        command
            // 配布したときと同じスタックの大きさで試す（`.cargo/config.toml`）。
            .env_remove("RUST_MIN_STACK")
            // 標準の宣言のファイルを、利用者の一時ディレクトリに置かない。
            .env("TMPDIR", env!("CARGO_TARGET_TMPDIR"));
        Self(client::Client::start(command, "php", rules::check_result))
    }

    /// `root` を開いて、`initialize` を済ませる。
    pub fn open(root: &Path, capabilities: &Value) -> Self {
        let mut client = Self::start();
        client.initialize(root, capabilities);
        client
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
}

/// `files` だけのプロジェクト。
pub fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("server")
        .join(name);
    client::project(&root, files);
    root
}
