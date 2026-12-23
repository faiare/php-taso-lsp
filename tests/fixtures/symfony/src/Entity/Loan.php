<?php

namespace App\Entity;

use App\Contract\Describable;
use DateTimeImmutable;
use Doctrine\ORM\Mapping as ORM;

#[ORM\Entity]
class Loan implements Describable
{
    #[ORM\Id, ORM\GeneratedValue, ORM\Column]
    public private(set) ?int $id = null;

    #[ORM\Column(nullable: true)]
    public private(set) ?DateTimeImmutable $returnedAt = null;
    //                                     ^^^^^^^^^^^ decl: App\Entity\Loan::$returnedAt

    public string $caption {
    //            ^^^^^^^^ decl: App\Entity\Loan::$caption
        get => $this->book->caption;
        //            ^^^^ def: App\Entity\Loan::$book
        //                  ^^^^^^^ def: App\Entity\Book::$caption
    }

    public function __construct(
        #[ORM\ManyToOne(inversedBy: 'loans'), ORM\JoinColumn(nullable: false)]
        //                           ^^^^^ def(symfony): App\Entity\Book::$loans
        public private(set) Book $book,
        //                  ^^^^ def: App\Entity\Book
        #[ORM\ManyToOne(inversedBy: 'loans'), ORM\JoinColumn(nullable: false)]
        //                           ^^^^^ def(symfony): App\Entity\Member::$loans
        public private(set) Member $borrower,
        //                         ^^^^^^^^^ decl: App\Entity\Loan::$borrower
    ) {
    }

    public function describe(): string
    //              ^^^^^^^^ decl: App\Entity\Loan::describe
    {
        return $this->borrower->email.' has '.$this->book->describe();
        //            ^^^^^^^^ def: App\Entity\Loan::$borrower
        //                      ^^^^^ def: App\Entity\Member::$email
        //                                           ^^^^ def: App\Entity\Loan::$book
        //                                                 ^^^^^^^^ def: App\Entity\Concerns\Labelled::describe
    }

    public function giveBack(): void
    {
        $this->returnedAt = new DateTimeImmutable();
        //     ^^^^^^^^^^ def: App\Entity\Loan::$returnedAt
    }
}
