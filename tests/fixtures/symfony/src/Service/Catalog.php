<?php

namespace App\Service;

use App\Contract\Describable;
use App\Entity\Book;
//             ^^^^ def: App\Entity\Book
use App\Entity\Loan;
use App\Export\CsvExporter;
use App\Export\Exporter;
use App\Repository\BookRepository;
use Countable;
use Doctrine\ORM\EntityManagerInterface;
use Generator;
use Symfony\Component\DependencyInjection\Attribute\Autowire;
use Symfony\Component\DependencyInjection\Attribute\AutowireIterator;

final class Catalog
{
    /** @param iterable<Exporter> $exporters */
    public function __construct(
        private readonly EntityManagerInterface $entityManager,
        private readonly BookRepository $books,
        #[AutowireIterator(Exporter::class)] private readonly iterable $exporters,
        #[Autowire('%app.page_size%')] private readonly int $pageSize,
    ) {
    }

    public function exporter(string $format): ?Exporter
    {
        foreach ($this->exporters as $exporter) {
        //              ^^^^^^^^^ def: App\Service\Catalog::$exporters
            if ($exporter->format() === $format) {
            //  ^^^^^^^^^ type: App\Export\Exporter
            //             ^^^^^^ def: App\Export\Exporter::format
            //                          ^^^^^^^ type: string
                return $exporter;
            }
        }

        return null;
    }

    public function export(string $format): string
    //              ^^^^^^ decl: App\Service\Catalog::export
    {
        $exporter = $this->exporter($format);
        // <- type: App\Export\Exporter|null
        //                 ^^^^^^^^ def: App\Service\Catalog::exporter
        if ($exporter === null) {
            $exporter = new CsvExporter()->withHeader()->withSeparator(';');
            // <- type: App\Export\CsvExporter
            //                             ^^^^^^^^^^ def: App\Export\Exporter::withHeader
            //                                           ^^^^^^^^^^^^^ def: App\Export\CsvExporter::withSeparator
        }

        return $exporter->export($this->books->onShelf(limit: $this->pageSize));
        //     ^^^^^^^^^ type: App\Export\Exporter
        //                ^^^^^^ def: App\Export\Exporter::export
        //                                     ^^^^^^^ def: App\Repository\BookRepository::onShelf
        //                                                           ^^^^^^^^ def: App\Service\Catalog::$pageSize
    }

    /**
     * @param iterable<Book> $books
     *
     * @return Generator<int, string, mixed, int>
     */
    public function lines(iterable $books): Generator
    {
        $total = 0;
        // <- mark: total
        foreach ($books as $number => $book) {
            yield $number => $this->summary($book);
            //                      ^^^^^^^ def: App\Service\Catalog::summary
            //                              ^^^^^ type: App\Entity\Book
            $total += $book->count();
            // <- def: @total
            //               ^^^^^ def: App\Entity\Book::count
        }

        return $total;
        //     ^^^^^^ def: @total
        //     ^^^^^^ type: int
    }

    /** @return Generator<int, string> */
    public function report(): Generator
    {
        $books = $this->entityManager->getRepository(Book::class)->onShelf();
        // <- type(symfony): array<int, App\Entity\Book>
        //                             ^^^^^^^^^^^^^ def: Doctrine\ORM\EntityManagerInterface::getRepository
        //                                           ^^^^ def: App\Entity\Book
        //                                                         ^^^^^^^ def(symfony): App\Repository\BookRepository::onShelf
        $lines = $this->lines($books);
        // <- type: Generator<int, string, mixed, int>
        //              ^^^^^ def: App\Service\Catalog::lines
        $total = yield from $lines;
        // <- mark: sum
        // <- type: int
        yield "Total $total";
        //           ^^^^^^ def: @sum
    }

    public function summary(Describable&Countable $item): string
    //                                            ^^^^^ mark: item
    {
        $times = $item->count();
        //       ^^^^^ type: App\Contract\Describable&Countable
        //              ^^^^^ def: Countable::count

        return "{$item->describe()} x$times";
        //       ^^^^^ def: @item
        //              ^^^^^^^^ def: App\Contract\Describable::describe
    }

    public function owner(Describable $item): ?string
    {
        return match (true) {
            $item instanceof Loan => $item->borrower->email,
            //                       ^^^^^ type: App\Entity\Loan
            //                              ^^^^^^^^ def: App\Entity\Loan::$borrower
            //                                        ^^^^^ def: App\Entity\Member::$email
            $item instanceof Book, $item instanceof Countable => null,
            // <- type: App\Contract\Describable
            //               ^^^^ def: App\Entity\Book
            default => $item->describe(),
            //                ^^^^^^^^ def: App\Contract\Describable::describe
        };
    }

    /** @return array<string, string> */
    public function captions(Describable ...$items): array
    {
        $describe = $this->owner(...);
        // <- mark: describe
        // <- type: Closure
        //                 ^^^^^ def: App\Service\Catalog::owner
        $items[] = $this->placeholder('Soon');
        $captions = [];
        // <- mark: captions
        foreach ($items as $item) {
            $captions[$item->caption] = $describe($item) ?? 'nobody';
            // <- def: @captions
            //        ^^^^^ type: App\Contract\Describable
            //               ^^^^^^^ def: App\Contract\Describable::$caption
            //                          ^^^^^^^^^ def: @describe
        }

        return $captions;
        //     ^^^^^^^^^ type: array<string, string>
    }

    private function placeholder(string $text): Describable
    {
        $placeholder = new class($text) implements Describable {
        //                                         ^^^^^^^^^^^ def: App\Contract\Describable
            public function __construct(public readonly string $caption)
            //                                                 ^^^^^^^^ mark: anonymous caption
            {
            }

            public function describe(): string
            //              ^^^^^^^^ mark: anonymous describe
            {
                return "<$this->caption>";
                //              ^^^^^^^ def: @anonymous caption
            }
        };
        $placeholder->describe();
        //            ^^^^^^^^ def: @anonymous describe

        return $placeholder;
    }
}
