//! 埋め込んだ PHP の標準の宣言の、関数とメソッドの引数を書き出す。`tools/stubs/check.sh` が使う。
//!
//! 1 行に 1 つ: 元のファイル、名前（メソッドは `クラス::名前`）、引数ごとの `名前`・`名前=`（既定値がある）・
//! `名前...`（可変長）を、タブで区切る。

use std::collections::HashSet;

use mago_allocator::LocalArena;
use php_taso_lsp::index::{Function, summarize};
use php_taso_lsp::parse::parse;
use php_taso_lsp::stubs;

fn print(file: &str, name: &str, function: &Function) {
    print!("{file}\t{name}");
    for parameter in &function.parameters {
        let mark = match parameter {
            _ if parameter.variadic => "...",
            _ if parameter.default.is_some() => "=",
            _ => "",
        };
        print!("\t{}{mark}", parameter.name);
    }
    println!();
}

fn main() {
    // 同じ名前のものは、先のものだけを使う（`convert.rs` と同じ）。
    let mut seen = HashSet::new();
    for (file, source) in stubs::sources() {
        let summary = summarize(parse(&LocalArena::new(), &source));
        for function in &summary.functions {
            if seen.insert(function.name.to_ascii_lowercase()) {
                print(file, &function.name, function);
            }
        }
        for class in &summary.classes {
            if !seen.insert(format!("class {}", class.name.to_ascii_lowercase())) {
                continue;
            }
            for method in &class.methods {
                print(file, &format!("{}::{}", class.name, method.name), method);
            }
        }
    }
}
