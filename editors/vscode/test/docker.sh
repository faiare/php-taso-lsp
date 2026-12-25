#!/usr/bin/env bash
# Linux の拡張を、Docker の仮想の画面の VS Code で試す。CPU は Docker の動く環境と同じ。
# 使い方: editors/vscode/test/docker.sh [--release <タグ>] [VS Code の版]...
#
# サーバーは Docker の中でビルドする。--release を付けると、ビルドせずにリリースのバンドルを使う（package.sh）。
# VS Code の版の既定は、対応する最低の版と最新。
set -euo pipefail
cd "$(dirname "$0")/../../.."
tag=
if [ "${1:-}" = --release ]; then
  tag="${2:?リリースのタグを指定する}"
  shift 2
fi
if [ "$#" -eq 0 ]; then
  set -- "$(sed -n 's/.*"vscode": "^\(.*\)".*/\1/p' editors/vscode/package.json)" stable
fi
image=php-taso-lsp-vscode-test
# 既定のビルダーによっては、`--load` がないとイメージが手元に残らない。
build=(docker build --load -t "$image" -f editors/vscode/test/Dockerfile)
run=(docker run --rm --init --shm-size=1g)
if [ -n "$tag" ]; then
  case "$(docker version --format '{{.Server.Arch}}')" in
    arm64) target=aarch64-unknown-linux-gnu platform=linux-arm64 ;;
    amd64) target=x86_64-unknown-linux-gnu platform=linux-x64 ;;
    *)
      echo "対応していない CPU の Docker" >&2
      exit 1
      ;;
  esac
  editors/vscode/package.sh "$target" "$tag"
  vsix="php-taso-lsp-${tag#v}-$platform.vsix"
  build+=(--target editor)
  run+=(-v "$PWD/target/bundle/$tag/$vsix:/src/target/bundle/$vsix:ro")
fi
"${build[@]}" .

logs="$(mktemp -d)"
trap 'rm -rf "$logs"' EXIT
running=()
for version in "$@"; do
  # ダウンロードした VS Code は、版ごとのボリュームに残して使い回す。
  "${run[@]}" -v "$image-$version:/vscode" "$image" "$version" \
    >"$logs/$version" 2>&1 &
  running+=("$!")
done
failed=0
for process in "${running[@]}"; do
  version="$1"
  shift
  wait "$process" && result=成功 || { result=失敗; failed=1; }
  cat "$logs/$version"
  echo "== VS Code $version: $result"
done
exit "$failed"
