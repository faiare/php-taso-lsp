<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::create('users', function (Blueprint $table) {
            $table->id();
            $table->string('name');
            $table->string('email')->unique();
            $table->string('password');
            $table->timestamps();
        });
        Schema::create('posts', function (Blueprint $table) {
            $table->id();
            $table->foreignId('user_id');
            $table->string('title');
            //              ^^^^^ none
            $table->string('slug')->nullable();
            $table->text('body');
            $table->string('status')->default('draft');
            $table->timestamps();
        });
        Schema::create('comments', function (Blueprint $table) {
        //              ^^^^^^^^ none
            $table->id();
            $table->foreignId('post_id');
            $table->text('body');
            $table->timestamps();
        });
    }
};
