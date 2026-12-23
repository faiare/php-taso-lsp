<?php

namespace App\Services;

use App\Contracts\Publishable;
use App\Mail\Newsletter;
//           ^^^^^^^^^^ def: App\Mail\Newsletter
use App\Models\Post;
use DB;
//  ^^ def(laravel): Illuminate\Support\Facades\DB

class PostPublisher
{
    public function __construct(private Newsletter $newsletter)
    //                                  ^^^^^^^^^^ def: App\Mail\Newsletter
    //                                             ^^^^^^^^^^^ decl: App\Services\PostPublisher::$newsletter
    {
    }

    public function run(Publishable $item): ?string
    //                              ^^^^^ mark: item
    {
        DB::transaction(function () use ($item) {
        // <- def(laravel): Illuminate\Support\Facades\DB
        //  ^^^^^^^^^^^ def(laravel): Illuminate\Database\Concerns\ManagesTransactions::transaction
        //                               ^^^^^ def: @item
            $item->publish();
            // <- type: App\Contracts\Publishable
            //     ^^^^^^^ def: App\Contracts\Publishable::publish
        });

        if (! $item instanceof Post) {
        //    ^^^^^ def: @item
        //    ^^^^^ type: App\Contracts\Publishable
            return null;
        }

        $this->newsletter->publish();
        //     ^^^^^^^^^^ def: App\Services\PostPublisher::$newsletter
        //                 ^^^^^^^ def: App\Mail\Newsletter::publish
        $author = $item->author;
        // <- type(laravel): App\Models\User|null
        //        ^^^^^ type: App\Models\Post
        //               ^^^^^^ def(laravel): App\Models\Post::author

        return $this->newsletter->summary().' by '.$author?->name;
        //            ^^^^^^^^^^ def: App\Services\PostPublisher::$newsletter
        //                        ^^^^^^^ def: App\Mail\Newsletter::summary
    }

    public function runAll(iterable $items): int
    {
        $count = 0;
        // <- mark: count
        foreach ($items as $item) {
            $item->publish();
            //     ^^^^^^^ maybe: App\Contracts\Publishable::publish
            $count++;
            // <- def: @count
        }

        return $count;
        //     ^^^^^^ def: @count
        //     ^^^^^^ type: int
    }
}
