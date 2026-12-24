#!/usr/bin/env bash
# テンプレートの整形を測る実例を target/ に取る。版はコミットで固定する。要るもの: git
#
# どれも MIT。リポジトリと配布物には入れない。
set -euo pipefail
corpus="$(cd "$(dirname "$0")" && pwd)/target/corpus"
mkdir -p "$corpus"

fetch() {
  local directory="$corpus/${1##*/}"
  if [ "$(git -C "$directory" rev-parse -q --verify HEAD 2>/dev/null)" = "$2" ] &&
    [ -f "$directory/.git/complete" ]; then
    return
  fi
  git init -q "$directory"
  git -C "$directory" sparse-checkout set --no-cone '*.blade.php' '/LICENSE*' '/license*'
  git -C "$directory" fetch -q --depth 1 --filter=blob:none "https://github.com/$1.git" "$2"
  git -C "$directory" checkout -q --detach FETCH_HEAD
  touch "$directory/.git/complete"
}

pids=()
fetch bagisto/bagisto 0b3320997af368f42dd2e484baa024f3e0bac193 & pids+=($!)
fetch BookStackApp/BookStack 173fd868bc41f676d291984c444b8acca4537c36 & pids+=($!)
fetch filamentphp/filament f501b186ab75fd18d00ed423c171b45fea6525e8 & pids+=($!)
fetch laravel/breeze 5d77b78aef4f1cf2243bbab9d7bb088d86a9b7ce & pids+=($!)
fetch laravelio/laravel.io cb857dee86b2ff107509fe8808121b1fad4b2504 & pids+=($!)
# 引数のない wait は失敗を伝えないので、1 つずつ待つ。
for pid in "${pids[@]}"; do wait "$pid"; done
