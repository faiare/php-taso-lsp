<?php

use App\Http\Controllers\DraftController;
use App\Http\Controllers\PostController;
//                       ^^^^^^^^^^^^^^ def: App\Http\Controllers\PostController
use App\Http\Controllers\ResourceController;
use Illuminate\Support\Facades\Route;

Route::get('/posts', [PostController::class, 'index']);
// <- def: Illuminate\Support\Facades\Route
//     ^^^ def(laravel): Illuminate\Routing\Router::get
//                    ^^^^^^^^^^^^^^ def: App\Http\Controllers\PostController
//                                            ^^^^^ def: App\Http\Controllers\PostController::index
Route::post('/posts', [PostController::class, 'store']);
//                     ^^^^^^^^^^^^^^ def: App\Http\Controllers\PostController
Route::get('/posts/{post}', [PostController::class, 'show']);
//                           ^^^^^^^^^^^^^^ def: App\Http\Controllers\PostController
//                                                   ^^^^ def: App\Http\Controllers\PostController::show
Route::post('/posts/{post}/publish', [PostController::class, 'publish']);
//                                    ^^^^^^^^^^^^^^ def: App\Http\Controllers\PostController
//                                                            ^^^^^^^ def: App\Http\Controllers\PostController::publish
Route::controller(DraftController::class)->prefix('drafts')->group(function () {
    Route::get('/', 'latest');
    //               ^^^^^^ def(laravel): App\Http\Controllers\DraftController::latest
    Route::middleware('api')->get('/{words}', 'titled');
    //                                         ^^^^^^ def(laravel): App\Http\Controllers\DraftController::titled
});
Route::controller(ResourceController::class)->prefix('resources')->group(function () {
    Route::get('/posts/{post}', 'post');
    Route::get('/drafts/{draft}', 'draft');
    Route::get('/summaries/{id}', 'digest');
});
