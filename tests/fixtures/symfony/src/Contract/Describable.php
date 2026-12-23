<?php

namespace App\Contract;

interface Describable
{
    public string $caption { get; }
    //            ^^^^^^^^ decl: App\Contract\Describable::$caption

    public function describe(): string;
    //              ^^^^^^^^ decl: App\Contract\Describable::describe
}
