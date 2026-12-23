<?php

namespace App\Entity\Concerns;

use App\Enum\Genre;
use Doctrine\ORM\Mapping as ORM;

trait Shelved
{
    #[ORM\Column]
    public Genre $genre;

    public function moveTo(Genre $genre): static
    {
        $this->genre = $genre;

        return $this;
    }

    public function describe(): string
    //              ^^^^^^^^ decl: App\Entity\Concerns\Shelved::describe
    {
        return 'Shelf '.$this->genre->shelf();
        //                     ^^^^^ def: App\Entity\Concerns\Shelved::$genre
        //                            ^^^^^ def: App\Enum\Genre::shelf
    }
}
