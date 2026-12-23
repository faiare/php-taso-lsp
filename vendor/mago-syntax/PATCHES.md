# mago-syntax への変更

元: [carthage-software/mago](https://github.com/carthage-software/mago) の `crates/syntax`、1.68.0（`5b3c41f0df77fbcdfed0e852e73cf005ddb2d79c`）。crates.io で配布されたものから取り込んだ。

- `src/parser/internal/block.rs`: `recover_incomplete` のとき、ブロックの文の先頭に `public`・`protected`・`private` が来たら、閉じ括弧が欠けているとみなしてブロックを閉じる。ないと、書きかけの `if ($a) {` の後のメソッドを、入れ子の関数と読む。
- `tests/unclosed_block.rs`: 上の変更のテスト。
- `Cargo.toml`: ベンチマークと、それだけに要る依存を除き、mago のほかのクレートの版を固定した。

版を上げるときは、上流で直っていれば変更を除き、なければ当て直す。
