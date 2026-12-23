<?php

namespace App\EventSubscriber;

use App\Event\BookBorrowed;
//            ^^^^^^^^^^^^ def: App\Event\BookBorrowed
use Symfony\Component\EventDispatcher\EventSubscriberInterface;

final class BorrowSubscriber implements EventSubscriberInterface
{
    /** @var list<string> */
    public private(set) array $messages = [];

    public static function getSubscribedEvents(): array
    {
        return [BookBorrowed::class => 'onBorrowed'];
        //      ^^^^^^^^^^^^ def: App\Event\BookBorrowed
        //                              ^^^^^^^^^^ def(symfony): App\EventSubscriber\BorrowSubscriber::onBorrowed
    }

    public function onBorrowed(BookBorrowed $event): void
    //              ^^^^^^^^^^ decl: App\EventSubscriber\BorrowSubscriber::onBorrowed
    //                         ^^^^^^^^^^^^ def: App\Event\BookBorrowed
    {
        $loan = $event->loan;
        // <- type: App\Entity\Loan
        //      ^^^^^^ type: App\Event\BookBorrowed
        //              ^^^^ def: App\Event\BookBorrowed::$loan
        $this->messages[] = $loan->describe();
        //     ^^^^^^^^ def: App\EventSubscriber\BorrowSubscriber::$messages
        //                         ^^^^^^^^ def: App\Entity\Loan::describe
    }
}
