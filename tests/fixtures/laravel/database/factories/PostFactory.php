<?php

namespace Database\Factories;

use App\Enums\PostStatus;
//            ^^^^^^^^^^ def: App\Enums\PostStatus
use App\Models\Post;
use App\Models\User;
use Illuminate\Database\Eloquent\Factories\Factory;

/** @extends Factory<Post> */
class PostFactory extends Factory
{
    public function definition(): array
    {
        return [
            'user_id' => User::factory(),
            //                 ^^^^^^^ def: Illuminate\Database\Eloquent\Factories\HasFactory::factory
            'title' => 'Hello world',
             // <- none
            'body' => 'First post',
            'status' => PostStatus::Draft,
            //          ^^^^^^^^^^ def: App\Enums\PostStatus
        ];
    }

    public function published(): static
    //              ^^^^^^^^^ decl: Database\Factories\PostFactory::published
    {
        return $this->state(['status' => PostStatus::Published, 'slug' => uniqid()]);
        //            ^^^^^ def: Illuminate\Database\Eloquent\Factories\Factory::state
        //                               ^^^^^^^^^^ def: App\Enums\PostStatus
        //                                           ^^^^^^^^^ def: App\Enums\PostStatus::Published
    }
}
