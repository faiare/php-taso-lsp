<?php

// サンプルのアプリの複製で、クラスのファイルを 1 つずつ実際に移して書き換え、次を確かめる。
//
// - `php -l` が通り、アプリが起動する。
// - アプリのすべてのファイルで、PHP のコンパイル結果に出る名前が、前と同じものを指す（移したものは新しい名前）。
//
// 使い方: cargo build --release --example moved && php tests/fixtures/check_moved.php

declare(strict_types=1);

const ROOT = __DIR__.'/../..';
const MOVER = ROOT.'/target/release/examples/moved';
const SAMPLES = [
    'laravel' => [
        'code' => ['app', 'bootstrap', 'database', 'routes'],
        'boot' => ['artisan', 'route:list'],
    ],
    'symfony' => [
        'code' => ['config', 'src'],
        'boot' => ['bin/console', 'lint:container'],
    ],
];

/** @param list<string> $command */
function run(array $command, string $directory): array
{
    $process = proc_open($command, [1 => ['pipe', 'w'], 2 => ['redirect', 1]], $pipes, $directory);
    $output = stream_get_contents($pipes[1]);

    return [proc_close($process), $output];
}

/** @param list<string> $command */
function succeed(array $command, string $directory, string $label): string
{
    [$code, $output] = run($command, $directory);
    if ($code !== 0) {
        fwrite(STDERR, "$label: 失敗した: ".implode(' ', array_slice($command, 0, 4))."\n$output\n");
        exit(1);
    }

    return $output;
}

/** @return list<string> 複製からの相対パス。 */
function sources(string $copy, array $directories): array
{
    $found = [];
    foreach ($directories as $directory) {
        $files = new RecursiveIteratorIterator(new RecursiveDirectoryIterator("$copy/$directory", FilesystemIterator::SKIP_DOTS));
        foreach ($files as $file) {
            $path = substr((string) $file, strlen($copy) + 1);
            if ($file->getExtension() === 'php' && !str_starts_with($path, 'bootstrap/cache/')) {
                $found[] = $path;
            }
        }
    }
    sort($found);

    return $found;
}

/**
 * ファイルごとの、コンパイル結果。
 *
 * @return array<string, string>
 */
function compiled(string $copy, array $files, string $label): array
{
    $code = 'foreach (array_slice($argv, 1) as $file) { echo "\n=== $file\n"; opcache_compile_file($file) || exit(1); }';
    $options = ['opcache.enable_cli=1', 'opcache.file_update_protection=0', 'opcache.opt_debug_level=0x10000'];
    $command = [PHP_BINARY];
    foreach ($options as $option) {
        array_push($command, '-d', $option);
    }
    $output = succeed([...$command, '-r', $code, '--', ...$files], $copy, $label);
    $found = [];
    foreach (array_slice(explode("\n=== ", $output), 1) as $part) {
        [$file, $dump] = explode("\n", $part, 2);
        // `;` の行には、パスと行番号が書かれる。
        $dump = preg_replace('/^\s*;.*\n/m', '', $dump);
        // クロージャの名前には、行番号が付く。`use` の増減でずれる。
        $dump = preg_replace('/:\d+\}/', '}', $dump);
        // 無名クラスの名前には、パスと行番号が付く。
        $dump = preg_replace('/(@anonymous)[^"]*/', '$1', $dump);
        // 名前空間の中の短い名前の関数と定数は、外のものかもしれないので、囲む名前空間が付いて出る。
        $dump = preg_replace('/((?:INIT_NS_FCALL_BY_NAME|JMP_FRAMELESS|FETCH_CONSTANT \(unqualified-in-namespace\)) .*?string\(")[^"]*\\\\/', '$1', $dump);
        $found[$file] = $dump;
    }

    return $found;
}

/** 完全な名前を置き換える。コンパイル結果には、`\\` を重ねたものと、小文字にしたものも出る。 */
function renamed(string $dump, string $old, string $new): string
{
    foreach ([fn ($name) => $name, strtolower(...)] as $case) {
        foreach (['\\', '\\\\'] as $separator) {
            [$from, $to] = array_map(fn ($name) => str_replace('\\', $separator, $case($name)), [$old, $new]);
            $pattern = '/(?<![\w\\\\])'.preg_quote($from, '/').'(?![\w\\\\])/';
            $dump = preg_replace($pattern, addcslashes($to, '\\$'), $dump);
        }
    }

    return $dump;
}

/** 1 つのサンプルのクラスを、`$way` の移し方で 1 つずつ移す。 */
function check(string $sample, string $way): void
{
    ['code' => $directories, 'boot' => $boot] = SAMPLES[$sample];
    $origin = realpath(__DIR__."/$sample");
    $copy = realpath(sys_get_temp_dir()).'/taso-moved-'.getmypid();
    register_shutdown_function(fn () => run(['rm', '-rf', $copy], '/'));
    // 書き換えない vendor も、パスから探されるので複製する。APFS では、内容を共有して速い。
    succeed(['cp', '-cR', $origin, $copy], '/', $sample);
    // 起動すると、Symfony が `config/reference.php` を作る。
    $files = sources($copy, $directories);
    $boot = [PHP_BINARY, ...$boot];
    succeed($boot, $copy, "$sample: 移す前");

    $before = compiled($copy, $files, $sample);
    $psr4 = json_decode(file_get_contents("$copy/composer.json"), true)['autoload']['psr-4'];
    $count = 0;
    foreach ($files as $from) {
        foreach ($psr4 as $prefix => $root) {
            if (str_starts_with($from, $root)) {
                break;
            }
            $root = null;
        }
        $stem = basename($from, '.php');
        if ($root === null || !preg_match('/^(?:\w+ )*(?:class|interface|trait|enum) '.$stem.'\b/m', file_get_contents("$copy/$from"))) {
            continue;
        }
        $to = match ($way) {
            'far' => "{$root}Far/Away/$stem.php",
            'renamed' => "{$root}Far/Moved$stem.php",
            'beside' => dirname($from)."/Moved$stem.php",
        };
        $class = fn (string $path) => $prefix.strtr(substr($path, strlen($root), -4), '/', '\\');
        [$old, $new] = [$class($from), $class($to)];
        $label = "$sample: $old → $new";
        $output = succeed([MOVER, $copy, $from, $to], $copy, $label);
        if (str_contains($output, '変えない')) {
            fwrite(STDERR, "$label: $output");
            exit(1);
        }

        $after = sources($copy, $directories);
        succeed([PHP_BINARY, '-l', ...$after], $copy, $label);
        $dumps = compiled($copy, $after, $label);
        foreach ($before as $file => $dump) {
            $expected = renamed($dump, $old, $new);
            $actual = $dumps[$file === $from ? $to : $file];
            // 短い名前だけで出る、クラスの宣言の見出しなども揃える。
            if ($expected !== $actual) {
                $lines = array_diff(explode("\n", $actual), explode("\n", $expected));
                fwrite(STDERR, "$label: $file の名前の解決が変わった:\n".implode("\n", $lines)."\n");
                exit(1);
            }
        }
        // すべてのクラスを読み込めて、宣言の型がどれも見つかる。
        $load = <<<'PHP'
            require 'vendor/autoload.php';
            function missing(string $name, string $class): never
            {
                echo "{$name} がない: {$class}\n";
                exit(1);
            }
            foreach (array_slice($argv, 1) as $class) {
                $class = new ReflectionClass($class);
                $types = array_map(fn ($p) => $p->getType(), $class->getProperties());
                foreach ($class->getMethods() as $method) {
                    // vendor から継いだものは、入れていないパッケージの型を使うことがある。
                    if (str_contains((string) $method->getFileName(), '/vendor/')) {
                        continue;
                    }
                    $types[] = $method->getReturnType();
                    array_push($types, ...array_map(fn ($p) => $p->getType(), $method->getParameters()));
                }
                while ($types) {
                    $type = array_pop($types);
                    if ($type instanceof ReflectionNamedType) {
                        $name = $type->getName();
                        $type->isBuiltin() || in_array($name, ['self', 'static', 'parent']) || class_exists($name)
                            || interface_exists($name) || missing($name, $class->name);
                    } elseif ($type) {
                        array_push($types, ...$type->getTypes());
                    }
                }
                foreach ($class->getAttributes() as $attribute) {
                    class_exists($attribute->getName()) || missing($attribute->getName(), $class->name);
                }
            }
            PHP;
        $classes = array_filter($after, fn ($path) => str_starts_with($path, $root));
        succeed([PHP_BINARY, '-r', $load, '--', ...array_map($class, array_values($classes))], $copy, $label);
        // 拡張子のない `bin/console` の中の `App\Kernel` は、書き換えずに知らせる。
        $left = preg_match_all('/^不明: .*\/(bin\/console:\d+)$/m', $output, $found) ? $found[1] : [];
        if ($left !== ($old === 'App\\Kernel' ? ['bin/console:4'] : [])) {
            fwrite(STDERR, "$label: bin/console の知らせが違う: ".implode('、', $left)."\n");
            exit(1);
        }
        if ($left) {
            file_put_contents("$copy/bin/console", strtr(file_get_contents("$copy/bin/console"), [
                "use $old;" => "use $new as Kernel;",
            ]));
        }
        succeed($boot, $copy, $label);
        ++$count;

        foreach ([...$directories, 'var', 'bin'] as $directory) {
            run(['rm', '-rf', "$copy/$directory"], '/');
        }
        foreach ([...$directories, 'bin'] as $directory) {
            is_dir("$origin/$directory") && succeed(['cp', '-cR', "$origin/$directory", "$copy/$directory"], '/', $label);
        }
    }
    echo "{$sample} {$way}: {$count} 件\n";
}

if ($argc === 3) {
    check($argv[1], $argv[2]);
    exit;
}
$running = [];
foreach (array_keys(SAMPLES) as $sample) {
    foreach (['far', 'renamed', 'beside'] as $way) {
        $running[] = proc_open([PHP_BINARY, __FILE__, $sample, $way], [], $pipes);
    }
}
exit(max(array_map(proc_close(...), $running)) === 0 ? 0 : 1);
