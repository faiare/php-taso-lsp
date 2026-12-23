<?php

use App\Http\Controllers\PostController;
//                       ^^^^^^^^^^^^^^ def: App\Http\Controllers\PostController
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
