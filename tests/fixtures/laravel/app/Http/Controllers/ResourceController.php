<?php

namespace App\Http\Controllers;

use App\Http\Resources\DraftResource;
use App\Http\Resources\PostResource;
use App\Http\Resources\SummaryResource;
use App\Models\Draft;
use App\Models\Post;

class ResourceController
{
    public function post(Post $post): PostResource
    {
        return new PostResource($post->load('comments'));
        //                                   ^^^^^^^^ def(laravel): App\Models\Post::comments
    }

    public function draft(Draft $draft): DraftResource
    {
        return DraftResource::make($draft);
    }

    public function digest(int $id): SummaryResource
    {
        $found = array_map(fn (int $id) => Post::with('comments')->findOrFail($id), [$id]);
        //                                             ^^^^^^^^ def(laravel): App\Models\Post::comments

        return new SummaryResource($found[0]);
    }
}
