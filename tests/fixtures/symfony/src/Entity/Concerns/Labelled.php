<?php

namespace App\Entity\Concerns;

use Doctrine\ORM\Mapping as ORM;

trait Labelled
{
    #[ORM\Column]
    //    ^^^^^^ def: Doctrine\ORM\Mapping\Column
    public private(set) string $label = '';
    //                         ^^^^^^ decl: App\Entity\Concerns\Labelled::$label

    public function withLabel(string $label): static
    //                               ^^^^^^ mark: label
    //              ^^^^^^^^^ decl: App\Entity\Concerns\Labelled::withLabel
    {
        $this->label = $label;
        //     ^^^^^ def: App\Entity\Concerns\Labelled::$label
        //             ^^^^^^ def: @label

        return $this;
    }

    public function describe(): string
    //              ^^^^^^^^ decl: App\Entity\Concerns\Labelled::describe
    {
        return "$this->label: $this->caption";
        //             ^^^^^ def: App\Entity\Concerns\Labelled::$label
        //                           ^^^^^^^ maybe: App\Contract\Describable::$caption
    }
}
