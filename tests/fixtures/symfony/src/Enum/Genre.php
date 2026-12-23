<?php

namespace App\Enum;

enum Genre: string
{
    case Fiction = 'fiction';
    case Science = 'science';

    public const self Fallback = self::Fiction;
    //                                 ^^^^^^^ def: App\Enum\Genre::Fiction

    public static function fromCode(string $code): self
    {
        $genre = self::tryFrom(strtolower($code));
        // <- type: App\Enum\Genre|null

        return $genre ?? self::Fallback;
        //                     ^^^^^^^^ def: App\Enum\Genre::Fallback
    }

    public function shelf(): string
    //              ^^^^^ decl: App\Enum\Genre::shelf
    {
        return match ($this) {
            self::Fiction => 'A',
            //    ^^^^^^^ def: App\Enum\Genre::Fiction
            self::Science => 'B',
            //    ^^^^^^^ def: App\Enum\Genre::Science
        };
    }
}
