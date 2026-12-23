<?php

// `laravel` のサンプルの注釈（書き方は README.md）が正しいかを、PHP で確かめる。
// 使い方: composer install --working-dir=tests/fixtures/laravel && php tests/fixtures/check_laravel.php

declare(strict_types=1);

use App\Contracts\Publishable;
use App\Mail\Newsletter;
use App\Models\Post;
use App\Models\User;
use App\Services\PostPublisher;
use App\Services\PostReport;
use Illuminate\Contracts\Http\Kernel;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Http\Request;

error_reporting(E_ALL);
ini_set('display_errors', 'stderr');
set_error_handler(function (int $level, string $message, string $file, int $line) {
    // `@` で抑えたものは除く。
    if ((error_reporting() & $level) === 0) {
        return false;
    }
    throw new ErrorException($message, 0, $level, $file, $line);
}, E_ALL & ~E_DEPRECATED);

final class Annotation
{
    public bool $reached = false;

    /** @var array<string, true> 実行中に現れた、合併型の要素 */
    public array $seen = [];

    public function __construct(
        public readonly string $place,
        public readonly string $file,
        public readonly PhpToken $token,
        public readonly string $kind,
        public readonly string $value,
    ) {}
}

$root = __DIR__.'/laravel';
$loader = require "$root/vendor/autoload.php";
$problems = [];
$run = ($argv[1] ?? '') === '--run';

// 注釈を読む。

/** 名前空間の付いた名前は、最後の部分だけを 1 つの名前とみなす。文字列は中身を見る。 */
function word(PhpToken $token): ?string
{
    return match ($token->id) {
        T_STRING, T_VARIABLE => $token->text,
        T_NAME_QUALIFIED, T_NAME_FULLY_QUALIFIED => substr(strrchr($token->text, '\\'), 1),
        T_CONSTANT_ENCAPSED_STRING => substr($token->text, 1, -1),
        default => null,
    };
}

function start(PhpToken $token): int
{
    return $token->pos + match ($token->id) {
        T_NAME_QUALIFIED, T_NAME_FULLY_QUALIFIED => strrpos($token->text, '\\') + 1,
        T_CONSTANT_ENCAPSED_STRING => 1,
        default => 0,
    };
}

$sources = [];
$annotations = [];
$words = [];
foreach (['app', 'bootstrap', 'database', 'routes'] as $directory) {
    foreach (new RecursiveIteratorIterator(new RecursiveDirectoryIterator("$root/$directory", FilesystemIterator::SKIP_DOTS)) as $path) {
        $path = (string) $path;
        if (! str_ends_with($path, '.php') || str_starts_with($path, "$root/bootstrap/cache/")) {
            continue;
        }
        $file = substr($path, strlen($root) + 1);
        $sources[$file] = $source = file_get_contents($path);
        $tokens = [];
        foreach (PhpToken::tokenize($source) as $token) {
            if (word($token) !== null) {
                $tokens[start($token)] = $token;
            }
        }
        $words[$file] = $tokens;

        $offset = $target = 0;
        foreach (explode("\n", $source) as $index => $line) {
            $place = $file.':'.($index + 1);
            if (! preg_match('~^(\s*)//(?:( <- )|( *)(\^+) )(.*)$~', $line, $match)) {
                if (! str_starts_with(ltrim($line), '//')) {
                    $target = $offset;
                    $targetLine = $line;
                }
                $offset += strlen($line) + 1;
                continue;
            }
            $offset += strlen($line) + 1;
            [, $indent, $arrow, $space, $carets, $text] = $match;
            $column = strlen($indent) + ($arrow === '' ? 2 + strlen($space) : 0);
            $token = $tokens[$target + $column] ?? null;
            if (preg_match('/[^\x20-\x7e]/', $targetLine)) {
                $problems[] = "$place: 注釈を付ける行に、ASCII でない文字がある";
            } elseif ($token === null) {
                $problems[] = "$place: 印の位置から始まる名前がない";
            } elseif ($arrow === '' && strlen($carets) !== strlen(word($token))) {
                $problems[] = "$place: 印の長さが '".word($token)."' と合わない";
            } elseif (! preg_match('/^(?:(none)|(decl|mark|maybe|(?:def|type)(?:\(laravel\))?): (\S.*))$/', $text, $parts)) {
                $problems[] = "$place: 読めない注釈: $text";
            } else {
                $kind = $parts[1] !== '' ? 'none' : strtok($parts[2], '(');
                $annotations[] = new Annotation($place, $file, $token, $kind, $parts[3] ?? '');
            }
        }
    }
}

// 定義の先が、書いた場所で宣言されているか。

/** @return array{?string, int, int} 宣言のあるファイルと行の範囲 */
function location(string $symbol): array
{
    if (! str_contains($symbol, '::')) {
        $found = function_exists($symbol) ? new ReflectionFunction($symbol) : new ReflectionClass($symbol);
        if ($found->getName() !== $symbol) {
            throw new ReflectionException("正しい名前は {$found->getName()}");
        }

        return [$found->getFileName(), $found->getStartLine(), $found->getEndLine()];
    }
    [$class, $member] = explode('::', $symbol);
    $owner = new ReflectionClass($class);
    if ($owner->getName() !== $class) {
        throw new ReflectionException("正しい名前は {$owner->getName()}");
    }
    if (str_starts_with($member, '$')) {
        $found = $owner->getProperty(substr($member, 1));
        $file = $found->getDeclaringClass()->getFileName();
        foreach ($found->getDeclaringClass()->getTraits() as $trait) {
            $file = $trait->hasProperty($found->getName()) ? $trait->getFileName() : $file;
        }
        $declared = $file === $owner->getFileName();
    } elseif ($owner->hasMethod($member)) {
        $found = $owner->getMethod($member);
        // トレイトのメソッドは、宣言したクラスを尋ねても、使う側のクラスを答える。
        $declared = $found->getFileName() === $owner->getFileName()
            && $found->getStartLine() >= $owner->getStartLine()
            && $found->getEndLine() <= $owner->getEndLine();
    } else {
        $constant = $owner->getReflectionConstant($member);
        $declared = $constant !== false && $constant->getDeclaringClass()->getName() === $class;
    }
    if (! $declared) {
        throw new ReflectionException("$class では宣言されていない");
    }

    return [$owner->getFileName(), $owner->getStartLine(), $owner->getEndLine()];
}

function short(string $symbol): string
{
    return preg_match('/([^\\\\:$]+)$/', $symbol, $match) ? $match[1] : $symbol;
}

$marks = $declared = $annotated = [];
foreach ($annotations as $annotation) {
    if ($annotation->kind !== 'type') {
        $key = "$annotation->file@{$annotation->token->pos}";
        if (isset($annotated[$key])) {
            $problems[] = "$annotation->place: 同じ名前に、定義の注釈が 2 つある";
        }
        $annotated[$key] = true;
    }
    if ($annotation->kind === 'mark') {
        if (isset($marks[$annotation->file][$annotation->value])) {
            $problems[] = "$annotation->place: 同じ印が 2 つある";
        }
        $marks[$annotation->file][$annotation->value] = $annotation->token;
    }
}
foreach ($run ? [] : $annotations as $annotation) {
    if (! in_array($annotation->kind, ['def', 'decl', 'maybe'], true)) {
        continue;
    }
    $value = $annotation->value;
    $name = ltrim(word($annotation->token), '$');
    if (str_starts_with($value, '@')) {
        $mark = $marks[$annotation->file][substr($value, 1)] ?? null;
        if ($mark === null || $mark->text !== $annotation->token->text || $mark->pos >= $annotation->token->pos) {
            $problems[] = "$annotation->place: 同じ変数の印 $value が前にない";
        }
        continue;
    }
    try {
        [$file, $from, $to] = location($value);
    } catch (ReflectionException $exception) {
        $problems[] = "$annotation->place: $value: {$exception->getMessage()}";
        continue;
    }
    $alias = preg_match('/^use '.preg_quote($value, '/')." as $name;/m", $sources[$annotation->file]) === 1;
    if (strcasecmp($name, short($value)) !== 0 && ! $alias) {
        $problems[] = "$annotation->place: '$name' と $value の名前が違う";
    }
    if ($annotation->kind === 'decl') {
        $line = $annotation->token->line;
        if ($file !== realpath("$root/$annotation->file") || $line < $from || $line > $to) {
            $problems[] = "$annotation->place: $value の宣言はここにない";
        }
        $declared[strtolower(short($value))] = true;
        if (str_contains($value, '::$')) {
            $declared[strtolower('$'.short($value))] = true;
        }
    }
}

// `decl` を付けた名前は、同じ綴りのすべてに注釈があるか（参照と改名の正解に漏れがないか）。

foreach ($words as $file => $tokens) {
    foreach ($tokens as $token) {
        if (isset($declared[strtolower(word($token))]) && ! isset($annotated["$file@$token->pos"])) {
            $problems[] = "$file:$token->line: '".word($token)."' に注釈がない";
        }
    }
}

// アプリを動かし、変数の値が書いた型と合うか。

/** @return list<string> */
function split(string $type, string $separator): array
{
    $parts = [''];
    $depth = 0;
    foreach (str_split($type) as $character) {
        $depth += ['<' => 1, '>' => -1][$character] ?? 0;
        if ($character === $separator && $depth === 0) {
            $parts[] = '';
        } else {
            $parts[array_key_last($parts)] .= $character;
        }
    }

    return array_map(trim(...), $parts);
}

/** 値が型に合えば、合併型のうち当てはまった要素。空のコレクションは要素の型を確かめられないので '' を返す。 */
function matching(mixed $value, string $type): ?string
{
    foreach (split($type, '|') as $part) {
        if (! preg_match('/^([\w\\\\]+)(?:<(.+)>)?$/', $part, $match)) {
            throw new LogicException("読めない型: $part");
        }
        $arguments = isset($match[2]) ? split($match[2], ',') : [];
        $matches = match ($match[1]) {
            'null', 'int', 'string', 'bool', 'float', 'array' => get_debug_type($value) === $match[1],
            default => class_exists($match[1]) || interface_exists($match[1])
                ? $value instanceof $match[1]
                : throw new LogicException("ない型: $match[1]"),
        };
        if (! $matches) {
            continue;
        }
        if ($value instanceof Builder) {
            return count($arguments) === 1 && $value->getModel() instanceof $arguments[0] ? $part : null;
        }
        if (is_iterable($value) && $arguments !== []) {
            $empty = true;
            foreach ($value as $key => $item) {
                $empty = false;
                if (matching($key, $arguments[0]) === null || matching($item, $arguments[1]) === null) {
                    return null;
                }
            }

            return $empty ? '' : $part;
        }
        if ($arguments !== []) {
            throw new LogicException("引数を確かめられない型: $part");
        }

        return $part;
    }

    return null;
}

function probe(int $id, mixed $value): mixed
{
    global $annotations, $problems;
    $annotation = $annotations[$id];
    $annotation->reached = true;
    $part = matching($value, $annotation->value);
    if ($part === null) {
        $problems[] = "$annotation->place: $annotation->value と書いたが、実行時は ".get_debug_type($value);
    } elseif ($part !== '') {
        $annotation->seen[$part] = true;
    }

    return $value;
}

/** 注釈の付いた変数に `probe` を挟んだコード。 */
function instrument(string $file): string
{
    global $annotations, $sources, $problems;
    $tokens = PhpToken::tokenize($sources[$file]);
    $after = [];
    foreach ($annotations as $id => $annotation) {
        if ($annotation->file !== $file || $annotation->kind !== 'type') {
            continue;
        }
        $at = array_find_key($tokens, fn (PhpToken $token) => $token->pos === $annotation->token->pos);
        if (! $tokens[$at]->is(T_VARIABLE)) {
            $problems[] = "$annotation->place: 型の注釈は変数だけに付ける";
            continue;
        }
        $next = $at + 1;
        while ($tokens[$next]->isIgnorable()) {
            $next++;
        }
        if ($tokens[$next]->text !== '=') {
            $tokens[$at]->text = "\\probe($id, {$tokens[$at]->text})";
            continue;
        }
        // 代入なら、文の終わりで確かめる。
        for ($depth = 0; $depth > 0 || $tokens[$next]->text !== ';'; $next++) {
            $depth += ['(' => 1, '[' => 1, '{' => 1, ')' => -1, ']' => -1, '}' => -1][$tokens[$next]->text] ?? 0;
        }
        $after[$next] = ($after[$next] ?? '')." \\probe($id, {$tokens[$at]->text});";
    }
    $code = '';
    foreach ($tokens as $index => $token) {
        $code .= $token->text.($after[$index] ?? '');
    }

    return $code;
}

function expect(mixed $expected, mixed $actual): void
{
    if ($expected !== $actual) {
        throw new RuntimeException('期待 '.var_export($expected, true).' / 実際 '.var_export($actual, true));
    }
}

/** @return array<mixed> */
function send(string $method, string $uri, array $data = [], int $status = 200): array
{
    $request = Request::create("/api$uri", $method, $data, server: ['HTTP_ACCEPT' => 'application/json']);
    $response = app(Kernel::class)->handle($request);
    if ($response->getStatusCode() !== $status) {
        throw new RuntimeException("$method $uri: {$response->getStatusCode()} {$response->getContent()}");
    }

    return json_decode($response->getContent(), true);
}

/** すべての注釈を通るように、サンプルを動かす。 */
function exercise(): void
{
    $report = app(PostReport::class);
    expect([], send('GET', '/posts'));
    expect([], $report->commentCounts());
    expect('Nothing', $report->headline(1));

    User::factory()->create();
    send('POST', '/posts', [], 422);
    $id = send('POST', '/posts', ['title' => 'Hello world', 'body' => 'First post'], 201)['id'];
    expect([], send('GET', '/posts'));
    expect(['summary' => 'News: Weekly by Aiko'], send('POST', "/posts/$id/publish"));
    expect(1, count(send('GET', '/posts')));

    $post = Post::findOrFail($id);
    expect(null, $report->longestComment($post));
    $post->comments()->createMany([['body' => 'Hi'], ['body' => 'Good'], ['body' => 'Very good']]);
    expect('Very good', $report->longestComment($post->fresh())->body);
    expect(3, count(send('GET', "/posts/$id")['comments']));
    expect(['hello-world' => 3], $report->commentCounts());
    expect('Published: Hello world', $report->headline($id));
    expect('Draft', $report->parse('unknown')->label());

    $other = new class implements Publishable
    {
        public function publish(): void {}
    };
    $publisher = app(PostPublisher::class);
    expect(null, $publisher->run($other));
    expect(3, $publisher->runAll([$other, Newsletter::make('x'), Post::factory()->published()->create()]));
}

if ($run) {
    foreach ([
        'APP_ENV' => 'testing', 'APP_DEBUG' => 'true', 'DB_CONNECTION' => 'sqlite', 'DB_DATABASE' => ':memory:',
        'CACHE_STORE' => 'array', 'LOG_CHANNEL' => 'stderr',
    ] as $name => $value) {
        putenv("$name=$value");
        $_ENV[$name] = $_SERVER[$name] = $value;
    }
    spl_autoload_register(function (string $class) use ($loader, $root, $sources) {
        $path = $loader->findFile($class);
        $file = $path === false ? '' : substr((string) realpath($path), strlen(realpath($root)) + 1);
        if (isset($sources[$file])) {
            eval('?>'.instrument($file));
        }
    }, prepend: true);

    $app = require "$root/bootstrap/app.php";
    $app->make(Illuminate\Contracts\Console\Kernel::class)->call('migrate', ['--force' => true]);
    exercise();

    foreach ($annotations as $annotation) {
        if ($annotation->kind !== 'type') {
            continue;
        }
        if (! $annotation->reached) {
            $problems[] = "$annotation->place: 実行されなかった";
        }
        foreach (split($annotation->value, '|') as $part) {
            if ($annotation->reached && ! isset($annotation->seen[$part])) {
                $problems[] = "$annotation->place: $part の値が一度も現れなかった";
            }
        }
    }
} elseif ($problems === []) {
    // ここまでの検査で読み込んだクラスは差し替えられないので、別のプロセスで動かす。
    passthru(escapeshellarg(PHP_BINARY).' '.escapeshellarg(__FILE__).' --run', $code);
    exit($code);
}

if ($problems !== []) {
    fwrite(STDERR, implode("\n", array_unique($problems))."\n");
    exit(1);
}
$counts = array_count_values(array_column($annotations, 'kind'));
ksort($counts);
echo '注釈 ', count($annotations), ' 件はすべて正しい（',
    implode('、', array_map(fn ($kind, $count) => "$kind $count", array_keys($counts), $counts)), "）\n";
