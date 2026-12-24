//! 参照の検索にかかる時間を測る。
//!
//! 使い方: `cargo run --release --example references -- <ディレクトリ> <記号>...`
//! 記号は、`App\Foo`、`App\Foo::bar`（メソッド）、`App\Foo::$bar`（プロパティ）、`const FOO`（クラスの外の定数）。

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use std::{env, fs, io};

use php_taso_lsp::folders::Folders;
use php_taso_lsp::infer::Symbol;
use php_taso_lsp::project::index_directory;
use php_taso_lsp::references::{Project, find};

fn symbol(text: &str) -> Symbol {
    let Some((class, name)) = text.split_once("::") else {
        return match text.strip_prefix("const ") {
            Some(name) => Symbol::GlobalConstant(name.into()),
            None => Symbol::Class(text.into()),
        };
    };
    let class = class.into();
    match name.strip_prefix('$') {
        Some(name) => Symbol::Property {
            class,
            name: name.into(),
        },
        None => Symbol::Method {
            class,
            name: name.into(),
        },
    }
}

fn main() -> io::Result<()> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let Some((root, symbols)) = arguments.split_first() else {
        return Err(io::Error::other("ディレクトリを指定する"));
    };
    let root = Path::new(root);
    let index = index_directory(root)?;
    let project = Project {
        index: &index,
        folders: &Folders::new([root]),
        read: &|path| fs::read(path).ok(),
        cancelled: &AtomicBool::new(false),
    };
    for text in symbols {
        let word = text.rsplit(['\\', ':', '$', ' ']).next().unwrap_or(text);
        let start = Instant::now();
        let candidates = index.files_with(word).count();
        let narrowed = start.elapsed();
        let found = find(&project, root, &symbol(text)).map_err(io::Error::other)?;
        println!(
            "{text}: 候補 {candidates} ファイル（{:.2} ms）、宣言 {}、参照 {}、不明 {}、全体 {:.1} ms",
            narrowed.as_secs_f64() * 1e3,
            found.declarations.len(),
            found.references.len(),
            found.maybe.len(),
            start.elapsed().as_secs_f64() * 1e3,
        );
    }
    Ok(())
}
