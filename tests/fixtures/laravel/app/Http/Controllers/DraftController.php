<?php

namespace App\Http\Controllers;

use App\Facades\Drafts;
use App\Services\DraftDesk;

class DraftController
{
    /** @return array<string, int> */
    public function latest(): array
    //              ^^^^^^ decl: App\Http\Controllers\DraftController::latest
    {
        $desk = app('drafts');
        // <- type(laravel): App\Services\DraftDesk

        return ['waiting' => Drafts::waiting(), 'same' => $desk->waiting()];
        //       ^^^^^^^ none
        //                           ^^^^^^^ def(laravel): App\Services\DraftDesk::waiting
        //                                                       ^^^^^^^ def(laravel): App\Services\DraftDesk::waiting
    }

    /** @return array<string, mixed> */
    public function titled(DraftDesk $desk, string $words): array
    //              ^^^^^^ decl: App\Http\Controllers\DraftController::titled
    {
        return $desk->describe($words);
    }
}
