<?php

namespace App\Http\Controllers;

use App\Http\Requests\StorePostRequest;
use App\Models\Post;
use App\Models\User;
use App\Services\PostPublisher;
use Illuminate\Http\JsonResponse;

class PostController
//    ^^^^^^^^^^^^^^ decl: App\Http\Controllers\PostController
{
    public function index(): JsonResponse
    //              ^^^^^ decl: App\Http\Controllers\PostController::index
    {
        $posts = Post::published()->latest()->get();
        // <- type(laravel): Illuminate\Database\Eloquent\Collection<int, App\Models\Post>
        //             ^^^^^^^^^ def(laravel): App\Models\Post::published
        //                          ^^^^^^ def(laravel): Illuminate\Database\Eloquent\Builder::latest

        return response()->json($posts);
        //     ^^^^^^^^ def: response
        //                 ^^^^ def: Illuminate\Contracts\Routing\ResponseFactory::json
    }

    public function show(Post $post): JsonResponse
    //              ^^^^ decl: App\Http\Controllers\PostController::show
    {
        $post->load('author', 'comments');
        // <- type: App\Models\Post
        //     ^^^^ def: Illuminate\Database\Eloquent\Model::load
        //           ^^^^^^ def(laravel): App\Models\Post::author
        //                     ^^^^^^^^ def(laravel): App\Models\Post::comments

        return response()->json($post);
    }

    public function store(StorePostRequest $request): JsonResponse
    {
        $user = User::query()->firstOrFail();
        // <- type: App\Models\User
        $data = $request->validated();
        //      ^^^^^^^^ type: App\Http\Requests\StorePostRequest
        //                ^^^^^^^^^ def: Illuminate\Foundation\Http\FormRequest::validated
        $post = $user->posts()->create($data);
        // <- type: App\Models\Post
        //             ^^^^^ def: App\Models\User::posts
        //                      ^^^^^^ def: Illuminate\Database\Eloquent\Relations\HasOneOrMany::create

        return response()->json($post, 201);
    }

    public function publish(Post $post, PostPublisher $publisher): JsonResponse
    //              ^^^^^^^ decl: App\Http\Controllers\PostController::publish
    {
        $summary = $publisher->run($post);
        //                     ^^^ def: App\Services\PostPublisher::run

        return response()->json(['summary' => $summary]);
        //                        ^^^^^^^ none
    }
}
