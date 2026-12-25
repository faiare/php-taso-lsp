#!/usr/bin/env bash
# 配布用のバンドルを同梱した .vsix を作る。先に npm ci --ignore-scripts を済ませておく。
# 使い方: editors/vscode/package.sh <ターゲット> [リリースのタグ]
#
# タグがなければ、tools/dist/build.sh が target/bundle/ に作ったものを使う。`v0.3.2` のように指定すると、
# GitHub のリリース（下書きも可。書き込める権限で gh auth login しておく）から target/bundle/<タグ>/ に取る。
# どちらも、.vsix はバンドルと同じ場所に置く。
set -euo pipefail
cd "$(dirname "$0")"
root="$(cd ../.. && pwd)"
target="${1:?ターゲットを指定する}"
case "$target" in
  aarch64-apple-darwin) platform=darwin-arm64 ;;
  x86_64-apple-darwin) platform=darwin-x64 ;;
  aarch64-unknown-linux-gnu) platform=linux-arm64 ;;
  x86_64-unknown-linux-gnu) platform=linux-x64 ;;
  *)
    echo "対応していないターゲット: $target" >&2
    exit 1
    ;;
esac
tag="${2:-}"
bundles="$root/target/bundle"
if [ -n "$tag" ]; then
  if [[ ! "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "リリースのタグではない: $tag" >&2
    exit 1
  fi
  version="${tag#v}"
  bundles="$bundles/$tag"
else
  version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
fi
bundle="php-taso-lsp-$version-$target.tar.gz"
output="$bundles/php-taso-lsp-$version-$platform.vsix"

if [ -n "$tag" ]; then
  # 下書きは差し替わることがあるので、毎回取り直す。
  gh release download "$tag" --clobber --dir "$bundles" --pattern "$bundle" --pattern SHA256SUMS
  # 一覧に載っていなければ、照合せずに通ることのないように、ここで失敗する。
  (cd "$bundles" && grep -F "  $bundle" SHA256SUMS | shasum -a 256 -c -)
fi

npm run --silent check
node build.mjs

staging="$root/target/vscode/$platform"
rm -rf "$staging"
mkdir -p "$staging/server"
tar -xzf "$bundles/$bundle" -C "$staging/server" --strip-components 1
mv "$staging"/server/{LICENSE,THIRD_PARTY_LICENSES,RUST_LICENSES} "$staging/"
cp -R package.json README.md dist "$staging/"
mv "$staging/dist/NODE_LICENSES" "$staging/"
vsce="$PWD/node_modules/.bin/vsce"
cd "$staging"
"$vsce" package "$version" --no-update-package-json --no-git-tag-version --no-dependencies \
  --target "$platform" --out "$output"
