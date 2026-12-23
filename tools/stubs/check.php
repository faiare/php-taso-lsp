<?php

/**
 * 埋め込んだ PHP の標準の宣言の引数を、動かしている PHP のリフレクションと照合する（`check.sh` が使う）。
 *
 * 標準入力から `examples/signatures.rs` の出力を読む。比べるのは、引数の数・名前・省略できるか・可変長か。
 * この PHP に読み込まれていない拡張のものは除く。
 */

declare(strict_types=1);

/** 元のデータのディレクトリのうち、拡張の名前と違うもの。 */
const EXTENSIONS = ['libsodium' => 'sodium', 'io' => 'standard'];

/** 比べる形にした引数。省略できるものは `名前=`、可変長は `名前...`。 */
function reflected(ReflectionFunctionAbstract $function): array
{
    return array_map(
        fn (ReflectionParameter $parameter) => $parameter->getName() . match (true) {
            $parameter->isVariadic() => '...',
            $parameter->isOptional() => '=',
            default => '',
        },
        $function->getParameters(),
    );
}

/** 既定値があっても、後に必須の引数があれば省略できない。 */
function declared(array $parameters): array
{
    $optional = true;
    foreach (array_reverse($parameters, true) as $position => $parameter) {
        $optional = $optional && preg_match('/(=|\.\.\.)$/', $parameter) === 1;
        $parameters[$position] = $optional ? $parameter : rtrim($parameter, '=');
    }

    return $parameters;
}

/** 食い違いの種類。同じなら空。 */
function differences(array $stub, array $php): array
{
    $name = fn (string $parameter) => rtrim($parameter, '=.');
    $variadic = fn (string $parameter) => str_ends_with($parameter, '...');
    $optional = fn (string $parameter) => $name($parameter) !== $parameter;
    $found = [];
    if (count($stub) !== count($php)) {
        $found[] = '数';
    }
    foreach (['名前' => $name, '可変長' => $variadic, '省略' => $optional] as $kind => $of) {
        $length = min(count($stub), count($php));
        $both = [array_slice($stub, 0, $length), array_slice($php, 0, $length)];
        if (array_map($of, $both[0]) !== array_map($of, $both[1])) {
            $found[] = $kind;
        }
    }

    return $found;
}

/** @return array<string, ReflectionFunctionAbstract> 小文字の名前から引く、この PHP の関数とメソッド */
function internal(): array
{
    $found = [];
    foreach (get_defined_functions()['internal'] as $name) {
        $found[strtolower($name)] = new ReflectionFunction($name);
    }
    foreach ([...get_declared_classes(), ...get_declared_interfaces()] as $class) {
        $class = new ReflectionClass($class);
        foreach ($class->isInternal() ? $class->getMethods() : [] as $method) {
            $found[strtolower("{$class->name}::{$method->name}")] = $method;
        }
    }

    return $found;
}

$php = internal();
$stubs = [];
$report = [];
$excluded = $compared = 0;
while (($line = fgets(STDIN)) !== false) {
    $parameters = explode("\t", rtrim($line, "\n"));
    [$file, $name] = array_splice($parameters, 0, 3);
    // 型は `types.php` が調べる。
    $parameters = preg_replace('/:.*/', '', $parameters);
    if (isset($stubs[strtolower($name)])) {
        $report['1 つのクラスに 2 つある'][] = "$file $name";
        continue;
    }
    $stubs[strtolower($name)] = true;
    $directory = explode('/', $file)[0];
    $function = $php[strtolower($name)] ?? null;
    if ($function === null) {
        if (extension_loaded(EXTENSIONS[$directory] ?? $directory)) {
            $report['この PHP にない'][] = "$file $name";
        } else {
            $excluded++;
        }
        continue;
    }
    $compared++;
    [$stub, $actual] = [declared($parameters), reflected($function)];
    if ($found = differences($stub, $actual)) {
        $report[implode('・', $found)][] =
            "$file $name(" . implode(', ', $stub) . ') → (' . implode(', ', $actual) . ')';
    }
}
foreach ($php as $name => $function) {
    $class = $function instanceof ReflectionMethod ? $function->getDeclaringClass()->name . '::' : '';
    // 継承したメソッドは、宣言したクラスで数える。`private` は、使う側から見えない。
    if ($function instanceof ReflectionMethod && $function->isPrivate()) {
        continue;
    }
    if (! isset($stubs[$name]) && strtolower($class . $function->name) === $name) {
        $report['宣言にない'][] = "{$function->getExtensionName()} $class{$function->name}";
    }
}

ksort($report);
echo 'PHP: ', PHP_VERSION, "\n";
echo '照合した関数とメソッド: ', $compared, "\n";
echo '読み込まれていない拡張のもの（除いた）: ', $excluded, "\n";
foreach ($report as $kind => $lines) {
    echo "\n== $kind: ", count($lines), "\n", implode("\n", $lines), "\n";
}
