<?php

// `wrAssertEval` の期待値（`eval_expected.tsv`）を作る。
// 使い方: php tests/fixtures/eval_expected.php > tests/fixtures/eval_expected.tsv

function wrAssertEval(mixed $value): void
{
    global $file, $index;
    $text = match (true) {
        is_bool($value) => $value ? 'true' : 'false',
        is_string($value) => "\"$value\"",
        default => (string) $value,
    };
    echo $file, "\t", $index++, "\t", $text, "\n";
}

$root = __DIR__ . '/phpactor/inference/';
foreach (glob($root . '*/*.test') as $path) {
    $source = file_get_contents($path);
    if (!str_contains($source, 'wrAssertEval(')) {
        continue;
    }
    $file = substr($path, strlen($root), -strlen('.test'));
    $index = 0;
    // `bitwise.test` には、セミコロンの抜けた行がある。
    eval('?>' . preg_replace('/^(wrAssertEval\(.*\))$/m', '$1;', $source));
}
