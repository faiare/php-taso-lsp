<?php

namespace App\EventListener;

use App\Event\BookBorrowed;
//            ^^^^^^^^^^^^ def: App\Event\BookBorrowed
use Symfony\Component\EventDispatcher\Attribute\AsEventListener;

#[AsEventListener(method: 'record')]
//                         ^^^^^^ def(symfony): App\EventListener\BorrowCounter::record
final class BorrowCounter
{
    public private(set) int $borrowed = 0;

    public function record(BookBorrowed $event): void
    //              ^^^^^^ decl: App\EventListener\BorrowCounter::record
    //                     ^^^^^^^^^^^^ def: App\Event\BookBorrowed
    {
        ++$this->borrowed;
        //       ^^^^^^^^ def: App\EventListener\BorrowCounter::$borrowed
    }
}
