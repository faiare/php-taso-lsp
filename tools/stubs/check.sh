#!/usr/bin/env bash
# 埋め込んだ PHP の標準の宣言を、手元の PHP のリフレクションと照合する。要るもの: cargo・php（convert.rs の `LATEST` と同じ版）
#
# 型の食い違うものは unverified.txt に書き出す。変わったら、update.sh で宣言を作り直す。
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
signatures=$(cargo run --quiet --release --manifest-path "$here/../../Cargo.toml" --example signatures)
php "$here/types.php" <<<"$signatures" > "$here/unverified.txt"
php "$here/check.php" <<<"$signatures"
