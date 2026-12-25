<?php

namespace App;

final class Catalog
{
    public function find(string $isbn): Book
    {
        return new Book($isbn);
    }

    public function latest(): Book
    {
        return new Book('978-4');
    }
}
