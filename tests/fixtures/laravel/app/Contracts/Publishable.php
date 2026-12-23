<?php

namespace App\Contracts;

interface Publishable
{
    public function publish(): void;
    //              ^^^^^^^ decl: App\Contracts\Publishable::publish
}
