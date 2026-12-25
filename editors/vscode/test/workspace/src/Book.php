<?php

namespace App;

final class Book
{
    public function __construct(public string $isbn)
    {
    }

    public function describeShelf(): string
    {
        return 'shelf of ' . $this->isbn;
    }
}
