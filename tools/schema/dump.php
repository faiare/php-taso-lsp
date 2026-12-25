<?php

/**
 * 見本のマイグレーションを本物のデータベースで動かし、Laravel の `schema:dump` の結果と、
 * 実際の列と値の型を `tests/fixtures/schema` に書き出す。`run.sh` から使う。
 *
 * 使い方: php dump.php <mysql|pgsql|sqlite> <ポートか、SQLite のファイル>
 */

use Illuminate\Container\Container;
use Illuminate\Database\Capsule\Manager;
use Illuminate\Database\Migrations\DatabaseMigrationRepository;
use Illuminate\Database\Migrations\Migrator;
use Illuminate\Filesystem\Filesystem;
use Illuminate\Support\Facades\Facade;
use Symfony\Component\Process\Process;

[, $driver, $place] = $argv;
$fixtures = dirname(__DIR__, 2).'/tests/fixtures';
require "$fixtures/laravel/vendor/autoload.php";

$common = ['driver' => $driver, 'prefix' => ''];
$manager = new Manager;
$manager->addConnection($driver === 'sqlite' ? $common + ['database' => $place] : $common + [
    'host' => '127.0.0.1', 'port' => $place, 'database' => 'sample', 'password' => 'sample',
    'username' => $driver === 'mysql' ? 'root' : 'postgres',
    'charset' => $driver === 'mysql' ? 'utf8mb4' : 'utf8', 'search_path' => 'public',
], 'default');
$manager->setAsGlobal();
$container = Container::getInstance();
$databases = $manager->getDatabaseManager();
$container->instance('db', $databases);
$container->bind('db.schema', fn () => $databases->connection()->getSchemaBuilder());
Facade::setFacadeApplication($container);

$connection = $databases->connection();
$repository = new DatabaseMigrationRepository($databases, 'migrations');
$repository->createRepository();
(new Migrator($repository, $databases, new Filesystem))->run(["$fixtures/schema/database/migrations"]);

$schema = $connection->getSchemaBuilder();
$columns = [];
foreach (['migration_kinds', 'shops', 'products'] as $table) {
    $row = [];
    foreach ($schema->getColumns($table) as ['name' => $name, 'type_name' => $type, 'auto_increment' => $auto]) {
        $columns[$table][$name] = null;
        if ($auto) {
            continue;
        }
        $row[$name] = match (true) {
            $name === 'enum' => 'a',
            $name === 'uuid', str_ends_with($name, '_uuid'),
            $name === 'owner_id' && $table === 'migration_kinds' => '0190a5a0-0000-7000-8000-000000000000',
            $name === 'mac_address' => '00:00:5e:00:53:01',
            $name === 'ip_address' => '192.0.2.1',
            $name === 'boolean', $name === 'open' => true,
            str_starts_with($name, 'json') => '{"a":1}',
            $name === 'date' => '2026-01-02',
            in_array($name, ['time', 'time_tz']) => '01:02:03',
            str_starts_with($name, 'date_time'), str_starts_with($name, 'timestamp'),
            str_ends_with($name, '_at') => '2026-01-02 03:04:05',
            in_array($name, ['decimal', 'float', 'double']) => 1.5,
            $name === 'year' => 2026,
            in_array($type, ['varchar', 'char', 'bpchar', 'text', 'tinytext', 'mediumtext', 'longtext', 'bytea', 'blob']) => 'a',
            default => 1,
        };
    }
    // 外部キーの先は作らない。
    $schema->withoutForeignKeyConstraints(fn () => $connection->table($table)->insert($row));
    foreach ((array) $connection->table($table)->first() as $name => $value) {
        $columns[$table][$name] = get_debug_type($value);
    }
}

$target = "$fixtures/schema";
file_put_contents("$target/$driver.json", json_encode($columns, JSON_PRETTY_PRINT)."\n");
$path = "$target/database/schema/$driver-schema.sql";
$process = fn (...$arguments) => Process::fromShellCommandLine(...$arguments);
$connection->getSchemaState(null, $process)->withMigrationTable('migrations')->dump($connection, $path);
echo "$driver: ", count($columns, COUNT_RECURSIVE) - count($columns), " 列\n";
