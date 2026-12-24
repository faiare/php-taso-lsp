<?php

// サンプルのアプリの依存で、コードアクションの提案を当てたファイルを PHP で確かめる。
//
// - 抽象クラスとインターフェースそれぞれを継承した空のクラスは、未実装のメソッドを足すと、警告もなく読み込める。
//   提案のないものは、もともと読み込めるか、ここに数を出す。
// - もとから書いてあるクラスには、未実装のメソッドの提案が出ない。
// - 使っていない `use` を除いたファイルは、`php -l` が通る。
//
// 使い方: cargo build --release --example actions && php tests/fixtures/check_actions.php
// 要るもの: pcntl

declare(strict_types=1);

const ROOT = __DIR__.'/../..';
const WRITER = ROOT.'/target/release/examples/actions';

/** 継承する相手も読み込めない（入れていない依存を使う）。 */
const UNLOADABLE = 3;

/** メソッドを足しても残る知らせ。インターフェースそのもの・宣言にないメソッド・プロパティのフックのもの。 */
const UNRELATED = '/implements the Serializable interface, which is deprecated'
    .'|is missing the \w+\(\) method which will be required in PHP'
    .'|\((?:[\w\\\\]+::\$\w+::[gs]et(?:, )?)+\)/';

/** 子プロセスで読み込み、終了コードと、出た文を返す。 */
function load(string $parent, string $file, string $log): array
{
    $child = pcntl_fork();
    if ($child === 0) {
        $isReady = false;
        ini_set('display_errors', '0');
        ini_set('error_log', $log);
        ini_set('log_errors', '1');
        register_shutdown_function(function () use (&$isReady) {
            $isReady || exit(UNLOADABLE);
        });
        error_reporting(0);
        ob_start();
        try {
            $isReady = class_exists($parent) || interface_exists($parent);
        } catch (Throwable) {
        }
        if (! $isReady) {
            exit(UNLOADABLE);
        }
        error_reporting(E_ALL);
        file_put_contents($log, '');
        if ((new ReflectionClass($parent))->isReadOnly()) {
            file_put_contents($file, str_replace("\nclass Made", "\nreadonly class Made", file_get_contents($file)));
        }
        require $file;
        exit(0);
    }
    pcntl_waitpid($child, $status);
    $lines = is_file($log) ? file($log, FILE_IGNORE_NEW_LINES) : [];
    $lines = preg_grep('/ PHP (Fatal|Parse|Warning|Notice|Deprecated)/', $lines);
    $output = implode("\n", preg_grep(UNRELATED, $lines, PREG_GREP_INVERT));
    @unlink($log);

    return [pcntl_wexitstatus($status), $output];
}

/** 1 つのサンプルを確かめ、誤りの数を返す。 */
function check(string $sample): int
{
    $root = __DIR__."/$sample";
    $output = sys_get_temp_dir()."/php-taso-lsp-actions-$sample-".getmypid();
    passthru(implode(' ', array_map(escapeshellarg(...), [WRITER, $root, $output])), $code);
    if ($code !== 0) {
        return 1;
    }
    require "$root/vendor/autoload.php";
    $counts = ['loaded' => 0, 'unanswered' => 0, 'unloadable' => 0];
    $errors = 0;
    foreach (file("$output/implement/list.tsv", FILE_IGNORE_NEW_LINES) as $line) {
        [$number, $parent, $mark] = explode("\t", $line);
        [$code, $message] = load($parent, "$output/implement/$number.php", "$output/log");
        if ($code === UNLOADABLE) {
            $counts['unloadable']++;
        } elseif ($message === '') {
            $counts['loaded']++;
        } elseif ($mark === 'no') {
            $counts['unanswered']++;
            // 例外のインターフェースは、`Exception` を継承しないと実装できない。
            if (! str_contains($message, 'cannot implement interface Throwable')) {
                echo "  提案なし: $parent: ".strtok($message, "\n")."\n";
            }
        } else {
            $errors++;
            echo "  誤り: $parent ($number.php): ".strtok($message, "\n")."\n";
        }
    }
    printf("%s: 読み込めた %d、提案なし %d、相手を読み込めない %d、誤り %d\n", $sample, ...[...array_values($counts), $errors]);
    foreach (array_chunk(glob("$output/organize/*.php"), 200) as $files) {
        exec(implode(' ', array_map(escapeshellarg(...), [PHP_BINARY, '-l', ...$files])).' 2>&1', $lines, $code);
        if ($code !== 0) {
            $errors++;
            echo implode("\n", preg_grep('/^No syntax errors/', $lines, PREG_GREP_INVERT)), "\n";
        }
        $lines = [];
    }
    if ($errors === 0) {
        exec('rm -r '.escapeshellarg($output));
    } else {
        echo "  書き出した場所: $output\n";
    }

    return $errors;
}

// 2 つのアプリの同じ名前のクラスが混ざらないよう、別のプロセスで、同時に動かす。
$children = [];
foreach (['laravel', 'symfony'] as $sample) {
    $child = pcntl_fork();
    if ($child === 0) {
        exit(min(check($sample), 1));
    }
    $children[] = $child;
}
$failed = false;
foreach ($children as $child) {
    pcntl_waitpid($child, $status);
    $failed = $failed || pcntl_wexitstatus($status) !== 0;
}
exit($failed ? 1 : 0);
