<?php

namespace App\Facades;

use Illuminate\Support\Facades\Facade;

/** @method static int waiting() */
class Drafts extends Facade
{
    protected static function getFacadeAccessor(): string
    {
        return 'drafts';
    }
}
