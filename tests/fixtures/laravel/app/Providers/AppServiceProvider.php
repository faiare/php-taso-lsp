<?php

namespace App\Providers;

use App\Mail\Newsletter;
//           ^^^^^^^^^^ def: App\Mail\Newsletter
use Illuminate\Support\ServiceProvider;

class AppServiceProvider extends ServiceProvider
{
    public function register(): void
    {
        $this->app->singleton(Newsletter::class, fn () => Newsletter::make('Weekly'));
        //                    ^^^^^^^^^^ def: App\Mail\Newsletter
        //                                                ^^^^^^^^^^ def: App\Mail\Newsletter
        //     ^^^ def: Illuminate\Support\ServiceProvider::$app
        //          ^^^^^^^^^ def: Illuminate\Contracts\Container\Container::singleton
        //                                                            ^^^^ def: App\Mail\Message::make
    }
}
