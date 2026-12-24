# mago-syntax への変更

元: [carthage-software/mago](https://github.com/carthage-software/mago) の `crates/syntax`、1.68.0（`5b3c41f0df77fbcdfed0e852e73cf005ddb2d79c`）。crates.io で配布されたものから取り込んだ。

- `src/parser/internal/block.rs`: `recover_incomplete` のとき、ブロックの文の先頭に `public`・`protected`・`private` が来たら、閉じ括弧が欠けているとみなしてブロックを閉じる。ないと、書きかけの `if ($a) {` の後のメソッドを、入れ子の関数と読む。
- `tests/unclosed_block.rs`: 上の変更のテスト。
- `src/parser/mod.rs`・`src/parser/internal/expression.rs`: `recover_incomplete` のとき、式の木の高さを `MAX_EXPRESSION_HEIGHT`（1,000）までにする。超えたら、そこまでの左の部分を `Expression::Error` に置き換えて続きを読み、`RecursionLimitExceeded` を残す。ないと、`$a . $b . …` や `$a->b->…` が長いときに木が左へ深くなり、たどる側のスタックがあふれる。`span()` も左の端までたどるので、段数の 2 乗の時間がかかる。
- `src/parser/internal/type_hint.rs`・`src/parser/internal/variable.rs`: 型（`A|B|…`）と `$$…a` の入れ子にも、`MAX_RECURSION_DEPTH` を当てはめる。
- `src/parser/stream.rs`: `is_at_brace_offset` が先を読むのを、64 トークンまでにする。ないと、閉じていない `{` が並ぶときに、数の 2 乗の時間がかかる。
- `src/lexer/mod.rs`・`src/parser/mod.rs`: ほかで切り出した字句の列を読む `Lexer::replay` と `parse_tokens_with_settings`。Blade のテンプレートを、元の位置のまま読むために使う。`is_at_brace_offset` の先読みは、溜めてある字句の全部を写さない（`Lexer::ahead`）。
- `tests/expression_height.rs`: 上の 3 つの変更のテスト。テストの対象は `Cargo.toml` に並べる（`autotests = false`）。
- `src/cst/cst/expression.rs`・`src/cst/cst/statement.rs`: `Expression` の 64 バイトを超える種類と、`Statement` の 80 バイトを超える種類を、値でなく `&'arena` で持つ。作る所（`src/parser/internal/` の `expression.rs`・`statement.rs`・`clone.rs`・`construct.rs`）は `self.arena.alloc(…)` で包む。列挙はいちばん大きい種類に大きさが揃うので、ないと `1` だけの式も `Closure` と同じ 376 バイトになる（変更後は 72 バイト。`Statement` は 328 → 80 バイト）。大きさはコンパイルのときに確かめる。
- `src/cst/node.rs`: `Node::visit_children` の中身を、`&mut dyn FnMut` を受け取る 1 つの関数にする。ないと、使う所ごとに 13〜33 KB が複製され、約 70 か所で配布する実行ファイルが 0.86 MB 大きくなる（命令数の差は 1% 以内）。
- `Cargo.toml`: ベンチマークと、それだけに要る依存を除き、mago のほかのクレートの版を固定した。

整形（`mago-formatter`）も、ルートの `Cargo.toml` の `[patch.crates-io]` でこの版を使う。

版を上げるときは、上流で直っていれば変更を除き、なければ当て直す。`mago-formatter` も同じ版に揃える。
