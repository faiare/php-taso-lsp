<?php

namespace App\Dto;

use App\Entity\Book;
//             ^^^^ def: App\Entity\Book
use App\Enum\Genre;
use Symfony\Component\Validator\Constraints as Assert;

final readonly class BookInput
{
    public function __construct(
        #[Assert\NotBlank, Assert\Length(max: 80)]
        //       ^^^^^^^^ def: Symfony\Component\Validator\Constraints\NotBlank
        public string $title,
        //            ^^^^^^ decl: App\Dto\BookInput::$title
        public Genre $genre = Genre::Fallback,
        //                           ^^^^^^^^ def: App\Enum\Genre::Fallback
        public ?string $label = null,
        //             ^^^^^^ decl: App\Dto\BookInput::$label
    ) {
    }

    public function toBook(): Book
    //                        ^^^^ def: App\Entity\Book
    {
        $book = new Book(genre: $this->genre, title: $this->title);
        // <- type: App\Entity\Book
        //          ^^^^ def: App\Entity\Book
        //                             ^^^^^ def: App\Dto\BookInput::$genre
        //                                    ^^^^^ none
        //                                                  ^^^^^ def: App\Dto\BookInput::$title

        return $book->withLabel($this->label ?? 'New');
        //            ^^^^^^^^^ def: App\Entity\Concerns\Labelled::withLabel
        //                             ^^^^^ def: App\Dto\BookInput::$label
    }
}
