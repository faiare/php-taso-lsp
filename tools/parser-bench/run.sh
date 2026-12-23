#!/usr/bin/env bash
# 構文解析器を比べる。入力と結果は target/ に置く。要るもの: cargo・php・composer・git・python3
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work="$here/target/work"
mkdir -p "$work/corpus" "$work/facts"
cd "$work"

create() {
  [ -d "corpus/$1" ] || composer create-project --no-interaction --no-scripts --no-plugins \
    --ignore-platform-reqs --quiet "$2" "corpus/$1"
}
create laravel laravel/laravel &
create symfony symfony/symfony-demo &
wait
if [ ! -d tolerant ]; then
  git init -q tolerant
  git -C tolerant fetch -q --depth 1 https://github.com/phpactor/tolerant-php-parser.git \
    960913636ee651899dc39a6968bc7425f6a32660
  git -C tolerant checkout -q FETCH_HEAD
fi
export TOLERANT="$work/tolerant"
cargo build --release --quiet --manifest-path "$here/Cargo.toml"
bench="$here/target/release/parser-bench"

[ -f cases/manifest.tsv ] || php "$here/gen.php" corpus cases 150
for d in base mut; do
  for w in mago phprs ts; do "$bench" facts "$w" "cases/$d" "facts/$w.$d" & done
  for s in 0 1 2 3; do php "$here/facts.php" facts "cases/$d" "facts/tolerant.$d" "$s" 4 & done
done
wait
for d in base mut; do cat "facts/tolerant.$d".[0-3] >"facts/tolerant.$d"; done
python3 "$here/score.py"

# 速度は、互いに影響しないよう 1 つずつ測る。
find corpus/laravel -name '*.php' | sort >laravel.txt
for w in mago phprs ts; do "$bench" speed "$w" laravel.txt; done
php "$here/facts.php" speed laravel.txt
