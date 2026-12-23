#!/usr/bin/env bash
# 元のデータ（jetbrains/phpstorm-stubs）を、固定した版で target/ に取ってくる。要るもの: git
set -euo pipefail
# v2026.3.1
commit=0b7315a001bc35745e58333f4ec41ca065e96bab
source="$(cd "$(dirname "$0")" && pwd)/target/phpstorm-stubs"
[ "$(git -C "$source" rev-parse --verify --quiet HEAD 2>/dev/null || true)" = "$commit" ] && exit
rm -rf "$source"
git init -q "$source"
git -C "$source" remote add origin https://github.com/JetBrains/phpstorm-stubs.git
# tests は 100 MB を超え、変換には要らない。
git -C "$source" sparse-checkout set --no-cone '/*' '!/tests/'
git -C "$source" fetch -q --depth 1 --filter=blob:none origin "$commit"
git -C "$source" checkout -q "$commit"
