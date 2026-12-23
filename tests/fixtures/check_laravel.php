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
use Illuminate\Contracts\Console\Kernel as ConsoleKernel;
use Illuminate\Contracts\Http\Kernel;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Http\Request;

require __DIR__.'/check/Sample.php';

$sample = new class('laravel', ['app', 'bootstrap', 'database', 'routes']) extends Sample
{
    public function run(string $root): void
    {
        foreach ([
            'APP_ENV' => 'testing', 'APP_DEBUG' => 'true', 'DB_CONNECTION' => 'sqlite', 'DB_DATABASE' => ':memory:',
            'CACHE_STORE' => 'array', 'LOG_CHANNEL' => 'stderr',
        ] as $name => $value) {
            putenv("$name=$value");
            $_ENV[$name] = $_SERVER[$name] = $value;
        }
        $app = require "$root/bootstrap/app.php";
        $app->make(ConsoleKernel::class)->call('migrate', ['--force' => true]);

        $report = app(PostReport::class);
        expect([], $this->send('GET', '/posts'));
        expect([], $report->commentCounts());
        expect('Nothing', $report->headline(1));

        User::factory()->create();
        $this->send('POST', '/posts', [], 422);
        $id = $this->send('POST', '/posts', ['title' => 'Hello world', 'body' => 'First post'], 201)['id'];
        expect([], $this->send('GET', '/posts'));
        expect(['summary' => 'News: Weekly by Aiko'], $this->send('POST', "/posts/$id/publish"));
        expect(1, count($this->send('GET', '/posts')));

        $post = Post::findOrFail($id);
        expect(null, $report->longestComment($post));
        $post->comments()->createMany([['body' => 'Hi'], ['body' => 'Good'], ['body' => 'Very good']]);
        expect('Very good', $report->longestComment($post->fresh())->body);
        expect(3, count($this->send('GET', "/posts/$id")['comments']));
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

    public function argument(object $value): ?object
    {
        return $value instanceof Builder ? $value->getModel() : null;
    }

    /** @return array<mixed> */
    private function send(string $method, string $uri, array $data = [], int $status = 200): array
    {
        $request = Request::create("/api$uri", $method, $data, server: ['HTTP_ACCEPT' => 'application/json']);
        $response = app(Kernel::class)->handle($request);
        if ($response->getStatusCode() !== $status) {
            throw new RuntimeException("$method $uri: {$response->getStatusCode()} {$response->getContent()}");
        }

        return json_decode($response->getContent(), true);
    }
};

require __DIR__.'/check/run.php';
