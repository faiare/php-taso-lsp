<?php

namespace App\Services;

use App\Models\Draft;
use Auth;
//  ^^^^ def(laravel): Illuminate\Support\Facades\Auth

class DraftDesk
{
    public function __construct(private string $room = 'main')
    {
    }

    public function waiting(): int
    //              ^^^^^^^ decl: App\Services\DraftDesk::waiting
    {
        return Draft::whereNotNull('body')->count();
        //            ^^^^^^^^^^^^ def(laravel): Illuminate\Database\Query\Builder::whereNotNull
        //                                  ^^^^^ def(laravel): Illuminate\Database\Query\Builder::count
    }

    /** @return array<string, mixed> */
    public function describe(string $words): array
    {
        $user = Auth::user();
        // <- type(laravel): App\Models\User|null
        //            ^^^^ def(laravel): Illuminate\Contracts\Auth\Guard::user
        $query = Draft::titled($words)->with('owner.posts', 'notes');
        // <- type(laravel): Illuminate\Database\Eloquent\Builder<App\Models\Draft>
        //              ^^^^^^ def(laravel): App\Models\Draft::scopeTitled
        //                              ^^^^ def(laravel): Illuminate\Database\Eloquent\Builder::with
        //                                                   ^^^^^ def(laravel): App\Models\Draft::notes
        $found = $query->whereHas('owner')->titled($words)->orderBy('id')->count();
        // <- type(laravel): int
        //               ^^^^^^^^ def(laravel): Illuminate\Database\Eloquent\Concerns\QueriesRelationships::whereHas
        //                         ^^^^^ def(laravel): App\Models\Draft::owner
        //                                  ^^^^^^ def(laravel): App\Models\Draft::scopeTitled
        //                                                  ^^^^^^^ def(laravel): Illuminate\Database\Query\Builder::orderBy

        return ['user' => $user?->name, 'found' => $found, 'room' => $this->room];
    }

    public function review(Draft $draft): string
    {
        $owner = $draft->owner;
        // <- type(laravel): App\Models\User
        //               ^^^^^ def(laravel): App\Models\Draft::owner
        $notes = $draft->notes;
        // <- type(laravel): Illuminate\Database\Eloquent\Collection<int, App\Models\Comment>
        //               ^^^^^ def(laravel): App\Models\Draft::notes
        $short = $draft->short_title;
        // <- type(laravel): string
        //               ^^^^^^^^^^^ def(laravel): App\Models\Draft::getShortTitleAttribute
        $length = $draft->body_length;
        // <- type(laravel): int
        //                ^^^^^^^^^^^ def(laravel): App\Models\Draft::bodyLength
        $status = $draft->status;
        // <- type(laravel): App\Enums\PostStatus|null
        //                ^^^^^^ none
        $checked = $draft->checked_at;
        // <- type(laravel): Illuminate\Support\Carbon|null
        //                 ^^^^^^^^^^ none
        $day = $checked?->toDateString();
        // <- type(laravel): string|null
        //                ^^^^^^^^^^^^ def(laravel): Carbon\Traits\Converter::toDateString
        $label = $status?->label();
        //                 ^^^^^ def(laravel): App\Enums\PostStatus::label

        return "$owner->name $short $length $label $day {$notes->count()}";
    }
}
