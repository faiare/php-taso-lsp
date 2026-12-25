<?php

namespace App;

final class Librarian
{
    public function work(Shelf $shelf): void
    {
        $shelf->shelve();
    }
}
