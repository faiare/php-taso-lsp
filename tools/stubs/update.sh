#!/usr/bin/env bash
# PHP の標準の宣言（src/stubs/php.postcard）と、そのソース（src/stubs/sources.postcard）と、入れていない宣言の
# 名前の表（src/stubs/elsewhere.hashes）を作り直す。要るもの: cargo・git
#
# `summarize` か、保存する型（`FileSummary`・`Type`）を変えたら動かす。元の版を上げるときは、fetch.sh の
# 版と、convert.rs の `LATEST` と、THIRD_PARTY_LICENSES の版を変えてから動かす。
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
"$here/fetch.sh"
UPDATE_STUBS=1 cargo test --manifest-path "$here/../../Cargo.toml" --test stubs embedded_data_matches_its_source
