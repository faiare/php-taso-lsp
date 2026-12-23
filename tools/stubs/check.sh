#!/usr/bin/env bash
# 埋め込んだ PHP の標準の宣言の引数を、手元の PHP のリフレクションと照合する。要るもの: cargo・php（convert.rs の `LATEST` と同じ版）
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cargo run --quiet --release --manifest-path "$here/../../Cargo.toml" --example signatures | php "$here/check.php"
