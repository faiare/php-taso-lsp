<?php

namespace App\Entity;

use App\Contract\Describable;
use App\Entity\Concerns\Labelled;
use App\Entity\Concerns\Shelved;
use App\Enum\Genre;
use App\Repository\BookRepository;
use Countable;
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;

#[ORM\Entity(repositoryClass: BookRepository::class)]
//                            ^^^^^^^^^^^^^^ def: App\Repository\BookRepository
class Book implements Describable, Countable
//    ^^^^ decl: App\Entity\Book
{
    use Labelled, Shelved {
        Labelled::describe insteadof Shelved;
        // <- def: App\Entity\Concerns\Labelled
        //        ^^^^^^^^ def: App\Entity\Concerns\Labelled::describe
        //                           ^^^^^^^ def: App\Entity\Concerns\Shelved
        Shelved::describe as describeShelf;
        // <- def: App\Entity\Concerns\Shelved
        //       ^^^^^^^^ def: App\Entity\Concerns\Shelved::describe
    }

    #[ORM\Id, ORM\GeneratedValue, ORM\Column]
    public private(set) ?int $id = null;

    #[ORM\Column(length: 80)]
    public string $title {
    //            ^^^^^^ decl: App\Entity\Book::$title
        set(string $value) => trim($value);
    }

    public string $caption {
    //            ^^^^^^^^ decl: App\Entity\Book::$caption
        get {
            $shelf = $this->describeShelf();
            // <- type: string
            //              ^^^^^^^^^^^^^ def: App\Entity\Concerns\Shelved::describe

            return "$this->title ($shelf)";
            //             ^^^^^ def: App\Entity\Book::$title
        }
    }

    public bool $available {
        get => $this->loans->forAll(fn (int $key, Loan $loan) => $loan->returnedAt !== null);
        //            ^^^^^ def: App\Entity\Book::$loans
        //                   ^^^^^^ def: Doctrine\Common\Collections\ReadableCollection::forAll
        //                                                              ^^^^^^^^^^ def: App\Entity\Loan::$returnedAt
    }

    /** @var Collection<int, Loan> */
    #[ORM\OneToMany(targetEntity: Loan::class, mappedBy: 'book', cascade: ['persist'])]
    //                            ^^^^ def: App\Entity\Loan
    //                                                    ^^^^ def(symfony): App\Entity\Loan::$book
    public private(set) Collection $loans;
    //                             ^^^^^^ decl: App\Entity\Book::$loans

    public function __construct(string $title, Genre $genre)
    //                                 ^^^^^^ mark: title
    {
        $this->title = $title;
        // <- type: App\Entity\Book
        //     ^^^^^ def: App\Entity\Book::$title
        //             ^^^^^^ def: @title
        $this->genre = $genre;
        //     ^^^^^ def: App\Entity\Concerns\Shelved::$genre
        $this->loans = new ArrayCollection();
        //     ^^^^^ def: App\Entity\Book::$loans
        //                 ^^^^^^^^^^^^^^^ def: Doctrine\Common\Collections\ArrayCollection
    }

    public function lendTo(Member $member): Loan
    {
        $loan = new Loan(borrower: $member, book: $this);
        // <- type: App\Entity\Loan
        //               ^^^^^^^^ def: App\Entity\Loan::$borrower
        //                                  ^^^^ def: App\Entity\Loan::$book
        //                                        ^^^^^ type: App\Entity\Book
        $this->loans->add($loan);
        //     ^^^^^ def: App\Entity\Book::$loans
        //            ^^^ def: Doctrine\Common\Collections\Collection::add
        $member->loans->add($loan);
        //       ^^^^^ def: App\Entity\Member::$loans

        return $loan;
    }

    public function count(): int
    //              ^^^^^ decl: App\Entity\Book::count
    {
        return $this->loans->count();
        //            ^^^^^ def: App\Entity\Book::$loans
        //                   ^^^^^ def: Countable::count
    }
}
