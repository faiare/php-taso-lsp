<?php

namespace App\Event;

use App\Entity\Loan;

final readonly class BookBorrowed
//                   ^^^^^^^^^^^^ decl: App\Event\BookBorrowed
{
    public function __construct(public Loan $loan)
    {
    }
}
