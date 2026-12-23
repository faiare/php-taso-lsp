<?php

/**
 * 埋め込んだ PHP の標準の宣言の型のうち、動かしている PHP のものより狭いか、確かめられないものを書き出す
 * （`check.sh` が使う）。
 *
 * 標準入力から `examples/signatures.rs` の出力を読む。1 行に、小文字の名前と、引数の位置（戻り値は `returned`）を
 * タブで区切る。位置の後ろの `=` は、この PHP では省けるのに、省けないと宣言しているもの。この PHP にない関数とメソッドは、位置の代わりに `*` とする。
 */

declare(strict_types=1);

/** 型を、比べられる名前に分けたもの。 */
function parts(string $type): array
{
    $found = [];
    foreach (explode('|', strtolower(preg_replace('/^\?/', 'null|', $type))) as $part) {
        $part = ltrim($part, '\\');
        array_push($found, ...match (true) {
            $part === 'iterable' => ['array', 'traversable'],
            $part === 'true', $part === 'false' => ['bool'],
            $part === 'array' || str_starts_with($part, 'array<') => ['array'],
            default => [$part],
        });
    }

    return array_unique($found);
}

/** `$stub` が、`$php` の受け取るものをすべて含むか。PHP の型が書かれていなければ、確かめられない。 */
function covers(string $stub, ?ReflectionType $php): bool
{
    if ($php === null) {
        return false;
    }
    $missing = array_diff(parts((string) $php), parts($stub));

    return $missing === [] || in_array('mixed', parts($stub), true);
}

$php = [];
foreach (get_defined_functions()['internal'] as $name) {
    $php[strtolower($name)] = new ReflectionFunction($name);
}
foreach ([...get_declared_classes(), ...get_declared_interfaces()] as $class) {
    $class = new ReflectionClass($class);
    foreach ($class->isInternal() ? $class->getMethods() : [] as $method) {
        $php[strtolower("{$class->name}::{$method->name}")] = $method;
    }
}

$found = [];
while (($line = fgets(STDIN)) !== false) {
    $written = explode("\t", rtrim($line, "\n"));
    [, $name, $returned] = array_splice($written, 0, 3);
    $name = strtolower($name);
    if (isset($found[$name])) {
        continue;
    }
    $function = $php[$name] ?? null;
    if ($function === null) {
        $found[$name] = ['*'];
        continue;
    }
    $found[$name] = [];
    $actual = $function->getReturnType() ?? $function->getTentativeReturnType();
    if ($returned !== '' && ! covers($returned, $actual)) {
        $found[$name][] = 'returned';
    }
    foreach ($written as $position => $parameter) {
        [, $type] = [...explode(':', $parameter, 2), null];
        $actual = $function->getParameters()[$position] ?? null;
        if (! str_ends_with(explode(':', $parameter, 2)[0], '=') && $actual?->isOptional() && ! $actual->isVariadic()) {
            $found[$name][] = "$position=";
        }
        // 名前の違う引数は、名前を付けて渡したときに、足りないと誤る。
        $name_differs = $actual !== null && rtrim(explode(':', $parameter, 2)[0], '=.') !== $actual->getName();
        if ($name_differs || $type !== null && ! covers($type, $actual?->getType())) {
            $found[$name][] = $position;
        }
    }
}
ksort($found);
foreach (array_filter($found) as $name => $positions) {
    echo $name, "\t", implode("\t", $positions), "\n";
}
