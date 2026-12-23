<?php

namespace App\Service;

use App\Entity\Book;
//             ^^^^ def: App\Entity\Book
use App\Entity\Loan;
use App\Entity\Member;
use App\Event\BookBorrowed;
//            ^^^^^^^^^^^^ def: App\Event\BookBorrowed
use Doctrine\ORM\EntityManagerInterface;
use DomainException;
use Symfony\Contracts\EventDispatcher\EventDispatcherInterface;

final readonly class Lending
{
    public function __construct(
        private EntityManagerInterface $entityManager,
        private EventDispatcherInterface $dispatcher,
    ) {
    }

    public function borrow(Book $book, Member $member): Loan
    //              ^^^^^^ decl: App\Service\Lending::borrow
    //                     ^^^^ def: App\Entity\Book
    {
        $book->available ?: throw new DomainException('Already lent');
        //     ^^^^^^^^^ def: App\Entity\Book::$available
        $loan = $book->lendTo($member);
        // <- type: App\Entity\Loan
        //             ^^^^^^ def: App\Entity\Book::lendTo
        $this->entityManager->persist($loan);
        //     ^^^^^^^^^^^^^ def: App\Service\Lending::$entityManager
        //                    ^^^^^^^ def: Doctrine\Persistence\ObjectManager::persist
        $this->entityManager->flush();
        $event = $this->dispatcher->dispatch(new BookBorrowed($loan));
        // <- type: App\Event\BookBorrowed
        //                          ^^^^^^^^ def: Symfony\Contracts\EventDispatcher\EventDispatcherInterface::dispatch
        //                                       ^^^^^^^^^^^^ def: App\Event\BookBorrowed

        return $event->loan;
        //             ^^^^ def: App\Event\BookBorrowed::$loan
    }

    public function giveBack(int $id): Loan
    {
        $loan = $this->get(Loan::class, $id);
        // <- type: App\Entity\Loan
        //             ^^^ def: App\Service\Lending::get
        $loan->giveBack();
        //     ^^^^^^^^ def: App\Entity\Loan::giveBack
        $this->entityManager->flush();

        return $loan;
    }

    /**
     * @template T of object
     *
     * @param class-string<T> $class
     *
     * @return T
     */
    private function get(string $class, int $id): object
    {
        return $this->entityManager->find($class, $id) ?? throw new DomainException("No $class $id");
    }
}
