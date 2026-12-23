<?php

namespace App\Http\Resources;

use App\Models\Post;
use Illuminate\Http\Request;
use Illuminate\Http\Resources\Json\JsonResource;

/** @mixin Post */
class PostResource extends JsonResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $post = $this->resource;
        // <- type(laravel): App\Models\Post
        $author = $this->author;
        // <- type(laravel): App\Models\User|null
        //               ^^^^^^ def(laravel): App\Models\Post::author

        return [
            'heading' => $this->title,
            //                  ^^^^^ none
            'writer' => $author?->name,
            'same' => $this->resource->author?->is($author),
            //                         ^^^^^^ def(laravel): App\Models\Post::author
            'replies' => CommentResource::collection($this->whenLoaded('comments')),
            //                                                          ^^^^^^^^ def(laravel): App\Models\Post::comments
            'count' => $this->comments()->count(),
            //                ^^^^^^^^ def: App\Models\Post::comments
            'open' => $post->comments->isNotEmpty(),
            //               ^^^^^^^^ def(laravel): App\Models\Post::comments
        ];
    }
}
