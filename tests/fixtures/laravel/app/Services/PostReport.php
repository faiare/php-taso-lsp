<?php

namespace App\Services;

use App\Enums\PostStatus;
//            ^^^^^^^^^^ def: App\Enums\PostStatus
use App\Mail\Newsletter;
//           ^^^^^^^^^^ def: App\Mail\Newsletter
use App\Models\Comment;
//             ^^^^^^^ def: App\Models\Comment
use App\Models\Post;

class PostReport
{
    /** @return array<string, int> */
    public function commentCounts(): array
    {
        $posts = Post::query()->published()->with('comments')->get();
        // <- mark: posts
        // <- type(laravel): Illuminate\Database\Eloquent\Collection<int, App\Models\Post>
        //             ^^^^^ def: Illuminate\Database\Eloquent\Model::query
        //                      ^^^^^^^^^ def(laravel): App\Models\Post::published
        //                                   ^^^^ def(laravel): Illuminate\Database\Eloquent\Builder::with
        //                                         ^^^^^^^^ def(laravel): App\Models\Post::comments
        //                                                     ^^^ def(laravel): Illuminate\Database\Eloquent\Builder::get
        $counts = [];
        foreach ($posts as $post) {
        //       ^^^^^^ def: @posts
            $comments = $post->comments;
            // <- type(laravel): Illuminate\Database\Eloquent\Collection<int, App\Models\Comment>
            //          ^^^^^ type(laravel): App\Models\Post
            //                 ^^^^^^^^ def(laravel): App\Models\Post::comments
            $counts[$post->slug] = $comments->count();
            //                                ^^^^^ def(laravel): Illuminate\Support\Collection::count
        }

        return $counts;
        //     ^^^^^^^ type(laravel): array<string, int>
    }

    public function longestComment(Post $post): ?Comment
    //                                  ^^^^^ mark: post
    //                                           ^^^^^^^ def: App\Models\Comment
    {
        $minimum = 3;
        // <- mark: minimum
        $long = $post->comments->filter(function (Comment $comment) use ($minimum) {
        //      ^^^^^ def: @post
        //             ^^^^^^^^ def(laravel): App\Models\Post::comments
        //                       ^^^^^^ def(laravel): Illuminate\Support\Collection::filter
        //                                        ^^^^^^^ def: App\Models\Comment
        //                                                ^^^^^^^^ mark: comment
        //                                                               ^^^^^^^^ def: @minimum
            $length = strlen($comment->body);
            // <- type: int
            //               ^^^^^^^^ def: @comment
            //               ^^^^^^^^ type: App\Models\Comment

            return $length >= $minimum;
            //                ^^^^^^^^ type: int
        });
        $longest = $long->sortByDesc(fn (Comment $other) => strlen($other->body))->first();
        // <- type(laravel): App\Models\Comment|null
        //         ^^^^^ type(laravel): Illuminate\Database\Eloquent\Collection<int, App\Models\Comment>
        //                ^^^^^^^^^^ def(laravel): Illuminate\Support\Collection::sortByDesc
        //                               ^^^^^^^ def: App\Models\Comment
        //                                                         ^^^^^^ type: App\Models\Comment
        //                                                                         ^^^^^ def(laravel): Illuminate\Support\Collection::first

        return $longest;
    }

    public function headline(int $id): string
    {
        $post = Post::find($id);
        // <- type(laravel): App\Models\Post|null
        //            ^^^^ def(laravel): Illuminate\Database\Eloquent\Builder::find
        if ($post === null) {
            $empty = Newsletter::make('Nothing');
            //       ^^^^^^^^^^ def: App\Mail\Newsletter
            // <- type: App\Mail\Newsletter
            //                   ^^^^ def: App\Mail\Message::make

            return $empty->title;
            //             ^^^^^ def: App\Mail\Message::$title
        }

        $status = $post->status;
        //        ^^^^^ type(laravel): App\Models\Post
        // <- type(laravel): App\Enums\PostStatus
        $label = $status->label();
        // <- type(laravel): string
        //                ^^^^^ def(laravel): App\Enums\PostStatus::label

        return $label.': '.$post->title;
        //                        ^^^^^ none
    }

    public function parse(string $value): PostStatus
    //                                    ^^^^^^^^^^ def: App\Enums\PostStatus
    {
        $status = PostStatus::tryFrom($value) ?? PostStatus::Draft;
        // <- type: App\Enums\PostStatus
        //        ^^^^^^^^^^ def: App\Enums\PostStatus
        //                                       ^^^^^^^^^^ def: App\Enums\PostStatus

        return $status;
    }
}
