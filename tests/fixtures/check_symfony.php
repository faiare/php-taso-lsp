<?php

// `symfony` のサンプルの注釈（書き方は README.md）が正しいかを、PHP で確かめる。
// 使い方: composer install --working-dir=tests/fixtures/symfony && php tests/fixtures/check_symfony.php

declare(strict_types=1);

use App\Contract\Describable;
use App\Entity\Book;
use App\Entity\Loan;
use App\Entity\Member;
use App\Enum\Genre;
use App\EventListener\BorrowCounter;
use App\EventSubscriber\BorrowSubscriber;
use App\Kernel;
use App\Service\Catalog;
use App\Service\Lending;
use Doctrine\ORM\EntityManagerInterface;
use Doctrine\ORM\Tools\SchemaTool;
use Symfony\Bundle\FrameworkBundle\Console\Application;
use Symfony\Component\Console\Input\ArrayInput;
use Symfony\Component\Console\Output\BufferedOutput;
use Symfony\Component\Filesystem\Filesystem;
use Symfony\Component\HttpFoundation\Request;

require __DIR__.'/check/Sample.php';

$sample = new class('symfony', ['config', 'src']) extends Sample
{
    private Kernel $kernel;

    public function run(string $root): void
    {
        // 差し替えたクラスから作ったコンテナを、アプリの `var/` に残さない。
        $directory = sys_get_temp_dir().'/taso-symfony-sample-'.getmypid();
        $_SERVER['APP_CACHE_DIR'] = "$directory/cache";
        $_SERVER['APP_LOG_DIR'] = "$directory/log";
        register_shutdown_function(fn () => new Filesystem()->remove($directory));

        $this->kernel = new Kernel('test', false);
        $this->kernel->boot();
        $services = $this->kernel->getContainer()->get('test.service_container');
        $entityManager = $services->get(EntityManagerInterface::class);
        // 実体をファイルから探させると、差し替えたクラスを読み込み直してしまう。
        $entities = array_map($entityManager->getClassMetadata(...), [Book::class, Loan::class, Member::class]);
        new SchemaTool($entityManager)->createSchema($entities);
        $member = new Member('aiko@example.com', 'secret');
        $entityManager->persist($member);
        $entityManager->flush();

        expect([], $this->send('GET', '/books'));
        $this->send('POST', '/books', ['title' => ''], 422);
        $novel = $this->send('POST', '/books', ['title' => ' Kokoro ', 'genre' => 'fiction'], 201);
        expect(['id' => 1, 'title' => 'Kokoro', 'label' => 'New'], $novel);
        expect($novel, $this->send('POST', '/books', ['title' => 'Kokoro'], 201));
        $this->send('POST', '/books', ['title' => 'Optics', 'genre' => 'science', 'label' => 'Rare'], 201);
        expect(2, count($this->send('GET', '/books')));
        expect(['Optics'], array_column($this->send('GET', '/books?genre=Science'), 'title'));
        expect(['Kokoro'], array_column($this->send('GET', '/books?genre=unknown'), 'title'));

        expect(['Kokoro', 'Optics'], array_column($this->send('GET', '/stock'), 'title'));
        expect([2, 1], array_column($entityManager->getRepository(Book::class)->newest(), 'id'));

        expect(['loan' => null], $this->send('GET', '/books/mine'));
        $this->send('POST', '/books/1/borrow', status: 401);
        expect(['id' => 1, 'borrower' => 'aiko@example.com'], $this->send('POST', '/books/1/borrow', user: 'aiko@example.com'));
        $this->send('POST', '/books/2/borrow', user: 'aiko@example.com', status: 403);
        expect(['aiko@example.com has New: Kokoro (Shelf A)'], $services->get(BorrowSubscriber::class)->messages);
        expect(1, $services->get(BorrowCounter::class)->borrowed);
        expect(['loan' => 1], $this->send('GET', '/books/mine', user: 'aiko@example.com'));
        $loan = $services->get(Lending::class)->giveBack(1);
        // 次の要求で EntityManager が空になる前に、借りた記録を使う。
        $other = new class implements Describable
        {
            public string $caption = 'Other';

            public function describe(): string
            {
                return 'someone';
            }
        };
        $book = new Book('Atlas', Genre::Science);
        expect(
            ['Kokoro (Shelf A)' => 'aiko@example.com', 'Atlas (Shelf B)' => 'nobody', 'Other' => 'someone', 'Soon' => '<Soon>'],
            $services->get(Catalog::class)->captions($loan, $book, $other),
        );
        expect('Atlas (Shelf A)', $book->moveTo(Genre::Fiction)->caption);

        $this->send('POST', '/books/2/borrow', user: 'aiko@example.com');

        expect("caption,description\nKokoro (Shelf A),New: Kokoro (Shelf A)\nOptics (Shelf B),Rare: Optics (Shelf B)", $services->get(Catalog::class)->exporter('csv')->withHeader()->export($entityManager->getRepository(Book::class)->findBy([], ['id' => 'ASC'])));
        expect("Kokoro (Shelf A),New: Kokoro (Shelf A)\nOptics (Shelf B),Rare: Optics (Shelf B)\n", $this->command([]));
        expect("{\"text\":\"New: Kokoro (Shelf A)\"}\n{\"text\":\"Rare: Optics (Shelf B)\"}\n", $this->command(['format' => 'json']));
        expect("caption;description\nKokoro (Shelf A);New: Kokoro (Shelf A)\nOptics (Shelf B);Rare: Optics (Shelf B)\n", $this->command(['format' => 'xml']));
        expect("New: Kokoro (Shelf A) x1\nRare: Optics (Shelf B) x1\nTotal 2\n", $this->command(['--report' => true]));
    }

    /** @return array<mixed> */
    private function send(string $method, string $uri, array $data = [], int $status = 200, ?string $user = null): array
    {
        $server = ['CONTENT_TYPE' => 'application/json', 'HTTP_ACCEPT' => 'application/json'];
        if ($user !== null) {
            $server += ['PHP_AUTH_USER' => $user, 'PHP_AUTH_PW' => 'secret'];
        }
        $request = Request::create($uri, $method, server: $server, content: json_encode($data));
        $response = $this->kernel->handle($request);
        if ($response->getStatusCode() !== $status) {
            throw new RuntimeException("$method $uri: {$response->getStatusCode()} {$response->getContent()}");
        }

        return $status < 400 ? json_decode($response->getContent(), true) : [];
    }

    /** @param array<string, mixed> $arguments */
    private function command(array $arguments): string
    {
        $application = new Application($this->kernel);
        $application->setAutoExit(false);
        $application->setCatchExceptions(false);
        $output = new BufferedOutput();
        expect(0, $application->run(new ArrayInput(['command' => 'app:export-books', ...$arguments]), $output));

        return $output->fetch();
    }
};

require __DIR__.'/check/run.php';
