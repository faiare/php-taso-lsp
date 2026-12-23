#!/usr/bin/env bash
# 配布する tar.gz を target/bundle/ に作る。
# 使い方: tools/dist/build.sh [ターゲット]
set -euo pipefail
cd "$(dirname "$0")/../.."
host="$(rustc -vV | sed -n 's/^host: //p')"
target="${1:-$host}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
name="php-taso-lsp-$version-$target"

python3 -I tools/dist/licenses.py --check

# 手元のパスを、実行ファイルに残さない。区切りの 0x1f は、パスの中の空白のため。
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
separator=$'\x1f'
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~${separator}--remap-path-prefix=$cargo_home=cargo${separator}--remap-path-prefix=$PWD=."
# 対応する最低の macOS。
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --locked --profile dist --target "$target" --bin php-taso-lsp
built="${CARGO_TARGET_DIR:-target}/$target/dist/php-taso-lsp"
if grep -qaF -e "$HOME/" -e "$PWD/" "$built"; then
  echo "実行ファイルに手元のパスが残っている" >&2
  exit 1
fi

if [ "$target" = aarch64-apple-darwin ]; then
  # arm64 の Mac は、署名（リンカーの付ける ad-hoc のもの）のない実行ファイルを動かさない。
  codesign --verify --strict "$built"
fi

directory="target/bundle/$name"
rm -rf "$directory"
mkdir -p "$directory"
cp "$built" LICENSE THIRD_PARTY_LICENSES RUST_LICENSES "$directory/"
# macOS の tar が、拡張属性を `._` のファイルにして入れないようにする。
COPYFILE_DISABLE=1 tar -C target/bundle -czf "$directory.tar.gz" "$name"
echo "$directory.tar.gz"
