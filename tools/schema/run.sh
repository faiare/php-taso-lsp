#!/bin/sh
# 本物のデータベースから、`tests/fixtures/schema` のダンプと正解を作り直す。
#
# Docker と、`sqlite3`・`mysqldump`・`pg_dump` が要る。先に tests/fixtures/laravel で composer install。
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
mysql=taso-schema-mysql-$$
pgsql=taso-schema-pgsql-$$
trap 'docker rm -f "$mysql" "$pgsql" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT

docker run -d --name "$mysql" -p 127.0.0.1::3306 -e MYSQL_ROOT_PASSWORD=sample -e MYSQL_DATABASE=sample mysql:8.4 >/dev/null
docker run -d --name "$pgsql" -p 127.0.0.1::5432 -e POSTGRES_PASSWORD=sample -e POSTGRES_DB=sample postgres:17-alpine >/dev/null

port() { docker port "$1" "$2" | head -1 | sed 's/.*://'; }

# 初期化の間だけの仮のサーバーは、TCP では受け付けない。
ready() {
    tries=0
    until docker exec "$@" >/dev/null 2>&1; do
        tries=$((tries + 1))
        [ "$tries" -lt 90 ] || { echo "$1 が起動しない" >&2; exit 1; }
        sleep 1
    done
}

touch "$work/sample.sqlite"
php dump.php sqlite "$work/sample.sqlite"
ready "$pgsql" pg_isready -h 127.0.0.1 -U postgres -d sample
php dump.php pgsql "$(port "$pgsql" 5432)"
ready "$mysql" mysql -h 127.0.0.1 -uroot -psample -e 'select 1' sample
php dump.php mysql "$(port "$mysql" 3306)"
