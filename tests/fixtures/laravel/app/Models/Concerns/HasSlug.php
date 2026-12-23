<?php

namespace App\Models\Concerns;

use Illuminate\Support\Str;

trait HasSlug
{
    abstract protected function slugSource(): string;
    //                          ^^^^^^^^^^ decl: App\Models\Concerns\HasSlug::slugSource

    public function makeSlug(): string
    //              ^^^^^^^^ decl: App\Models\Concerns\HasSlug::makeSlug
    {
        $source = $this->slugSource();
        // <- type: string
        //               ^^^^^^^^^^ def: App\Models\Concerns\HasSlug::slugSource

        return Str::slug($source);
        //          ^^^^ def: Illuminate\Support\Str::slug
    }
}
