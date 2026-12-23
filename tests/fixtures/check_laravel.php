<?php

// `laravel` のサンプルの注釈（書き方は README.md）が正しいかを、PHP で確かめる。
// 使い方: composer install --working-dir=tests/fixtures/laravel && php tests/fixtures/check_laravel.php

declare(strict_types=1);

use App\Contracts\Publishable;
use App\Mail\Newsletter;
use App\Models\Draft;
use App\Models\Post;
use App\Models\User;
use App\Services\DraftDesk;
use App\Services\PostPublisher;
use App\Services\PostReport;
use Illuminate\Contracts\Console\Kernel as ConsoleKernel;
use Illuminate\Contracts\Http\Kernel;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Http\Request;
use Illuminate\Support\Str;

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
        $this->drafts($id);
        $this->resources($id);

        $publisher = app(PostPublisher::class);
        // 外部キーの制約がないので、書いた人のいない記事もある。
        $orphan = Post::factory()->create();
        $orphan->author->delete();
        expect('News: Weekly by ', $publisher->run($orphan->fresh()));
        expect(null, $publisher->run($other));
        expect(3, $publisher->runAll([$other, Newsletter::make('x'), Post::factory()->published()->create()]));
    }

    private function resources(int $id): void
    {
        $post = $this->send('GET', "/resources/posts/$id")['data'];
        expect(['Hello world', 'Aiko', true, 3, true], [$post['heading'], $post['writer'], $post['same'], $post['count'], $post['open']]);
        expect(['body' => 'Hi'], $post['replies'][0]);
        expect(['heading' => 'First', 'length' => 10], $this->send('GET', "/resources/drafts/$id")['data']);
        expect(['count' => 3], $this->send('GET', "/resources/summaries/$id")['data']);

        $orphan = Post::factory()->create();
        $orphan->author->delete();
        expect(null, $this->send('GET', "/resources/posts/$orphan->id")['data']['writer']);
        $orphan->delete();
    }

    private function drafts(int $id): void
    {
        $desk = app(DraftDesk::class);
        expect(1, $desk->waiting());
        expect(['waiting' => 1, 'same' => 1], $this->send('GET', '/drafts'));
        expect(['user' => null, 'found' => 1, 'room' => 'main'], $desk->describe('First post'));
        auth()->setUser(User::first());
        expect(['user' => 'Aiko', 'found' => 1, 'room' => 'main'], $this->send('GET', '/drafts/First%20post'));

        // 列がまだないので、値を入れていない下書きでは null になる。
        $draft = Draft::findOrFail($id);
        expect('Aiko First 10 Published  3', $desk->review($draft));
        $draft->checked_at = '2026-01-02 03:04:05';
        $draft->status = null;
        expect('Aiko First 10  2026-01-02 3', $desk->review($draft));
    }

    /** スコープとアクセサー。綴りは Laravel の関数で作る。 */
    public function spellings(string $method): array
    {
        return match (1) {
            preg_match('/^scope([A-Z]\w*)$/', $method, $match) => [lcfirst($match[1])],
            preg_match('/^get([A-Z]\w*)Attribute$/', $method, $match) => [Str::snake($match[1])],
            default => [Str::snake($method)],
        };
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
