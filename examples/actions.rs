//! コードアクションの提案を当てたファイルを書き出す。`tests/fixtures/check_actions.php` が、PHP で確かめる。
//!
//! 使い方: `cargo run --release --example actions -- <ディレクトリ> <書き出す場所>`
//!
//! - `implement/`: 索引にある抽象クラスとインターフェースそれぞれを、空のクラスに継承させ、未実装のメソッドを足したもの。
//!   `<番号>.php` と、継承したものの名前と提案の有無の一覧 `list.tsv`。
//! - `organize/`: 使っていない `use` のあるファイルから、それをすべて除いたもの。

use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, io};

use mago_allocator::LocalArena;
use php_taso_lsp::actions::{Action, Kind, find};
use php_taso_lsp::index::{ClassKind, Index, summarize};
use php_taso_lsp::locale::Locale;
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::{index_directory, php_files};

fn apply(source: &str, action: &Action) -> String {
    let mut text = source.to_owned();
    for edit in action.edits.iter().rev() {
        text.replace_range(
            edit.range.start as usize..edit.range.end as usize,
            &edit.text,
        );
    }
    text
}

/// 種類 `kind` の提案と、かかった時間。
fn ask(
    index: &Index,
    path: &Path,
    source: &str,
    at: usize,
    kind: Kind,
) -> (Option<Action>, Duration) {
    let start = Instant::now();
    let found = find(
        index,
        path,
        source,
        TextRange::at(at, 0),
        &|path| fs::read(path).ok(),
        &|wanted| wanted == kind,
        kind == Kind::OrganizeImports,
    );
    (found.into_iter().next(), start.elapsed())
}

fn main() -> io::Result<()> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [root, output] = &arguments[..] else {
        return Err(io::Error::other("プロジェクトと、書き出す場所を指定する"));
    };
    let (root, output) = (Path::new(root), Path::new(output));
    let mut index = index_directory(root)?;
    let implement = output.join("implement");
    fs::create_dir_all(&implement)?;
    let mut parents: Vec<(String, &str)> = index
        .all_classes()
        .filter(|class| class.kind == ClassKind::Interface || class.r#abstract)
        .map(|class| {
            let word = if class.kind == ClassKind::Interface {
                "implements"
            } else {
                "extends"
            };
            (class.name.to_string(), word)
        })
        .collect();
    parents.sort();
    parents.dedup();
    let path = root.join("TasoMade.php");
    let mut list = String::new();
    let mut slowest = Duration::ZERO;
    let mut total = Duration::ZERO;
    let mut answered = 0;
    for (number, (parent, word)) in parents.iter().enumerate() {
        let source =
            format!("<?php\n\nnamespace Taso\\Made;\n\nclass Made {word} \\{parent}\n{{\n}}\n");
        let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
        index.set(path.clone(), summary);
        let at = source.find("Made ").unwrap_or_default();
        let (action, taken) = ask(&index, &path, &source, at, Kind::Implement);
        slowest = slowest.max(taken);
        total += taken;
        let mark = if action.is_some() { "yes" } else { "no" };
        answered += usize::from(action.is_some());
        list += &format!("{number}\t{parent}\t{mark}\n");
        let text = action.map_or(source.clone(), |action| apply(&source, &action));
        fs::write(implement.join(format!("{number}.php")), text)?;
    }
    fs::write(implement.join("list.tsv"), list)?;
    println!(
        "未実装のメソッド: {} 個のうち {answered} 個に提案、平均 {:.2} ms、最大 {:.2} ms",
        parents.len(),
        total.as_secs_f64() * 1e3 / parents.len().max(1) as f64,
        slowest.as_secs_f64() * 1e3,
    );
    index.remove(&path);

    let files = php_files(root)?;
    let mut wrong = 0;
    for file in &files {
        let (Ok(source), Some(summary)) = (fs::read_to_string(file), index.file(file)) else {
            continue;
        };
        let classes = summary.classes.iter();
        for class in classes.filter(|class| !class.r#abstract) {
            let at = class.range.start as usize;
            if let (Some(action), _) = ask(&index, file, &source, at, Kind::Implement) {
                println!(
                    "{}: {}: {}",
                    file.display(),
                    class.name,
                    action.title.text(Locale::Japanese)
                );
                wrong += 1;
            }
        }
    }

    let organize = output.join("organize");
    fs::create_dir_all(&organize)?;
    let mut written = 0;
    for file in &files {
        let Ok(source) = fs::read_to_string(file) else {
            continue;
        };
        let (Some(action), _) = ask(&index, file, &source, 0, Kind::OrganizeImports) else {
            continue;
        };
        fs::write(
            organize.join(format!("{written}.php")),
            apply(&source, &action),
        )?;
        written += 1;
    }
    println!(
        "使っていない use: {} ファイルのうち {written} ファイルに提案",
        files.len()
    );
    if wrong > 0 {
        return Err(io::Error::other(format!(
            "実装済みのクラス {wrong} 個に提案した"
        )));
    }
    Ok(())
}
