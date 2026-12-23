<?php

namespace App\Enums;

enum PostStatus: string
//   ^^^^^^^^^^ decl: App\Enums\PostStatus
{
    case Draft = 'draft';
    case Published = 'published';
    //   ^^^^^^^^^ decl: App\Enums\PostStatus::Published
    //                ^^^^^^^^^ none

    public function label(): string
    //              ^^^^^ decl: App\Enums\PostStatus::label
    {
        return match ($this) {
            self::Draft => 'Draft',
            self::Published => 'Published',
            //    ^^^^^^^^^ def: App\Enums\PostStatus::Published
            //                  ^^^^^^^^^ none
        };
    }
}
