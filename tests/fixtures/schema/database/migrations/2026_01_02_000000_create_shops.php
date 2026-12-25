<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    private array $labels = ['title' => ['string', 'x'], 'body' => ['text', 'y']];

    public function up(): void
    {
        Schema::create('shops', function (Blueprint $table) {
            $table->id();
            $table->string('name');
            $table->string('old_name');
            $table->string('gone');
            $table->string('gone_too');
            $table->boolean('open')->default(true);
            $table->foreignId('owner_id')->nullable();
            $table->timestamps();
        });
        Schema::create('shop_items', function (Blueprint $table) {
            $table->id();
            $table->foreignId('shop_id')->constrained()->cascadeOnDelete();
            $table->unsignedInteger('count')->default(0);
        });
        Schema::create('trash', fn (Blueprint $table) => $table->id());
        Schema::table('shops', function (Blueprint $table) {
            foreach ($this->labels as $label => [$type, $comment]) {
                foreach (['en', 'ja'] as $locale) {
                    $table->{$type}("{$label}_{$locale}")->nullable()->comment($comment);
                }
            }
        });
        DB::table('shops')->count();
    }
};
