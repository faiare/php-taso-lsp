<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('shops', function (Blueprint $table) {
            $table->renameColumn('old_name', 'nickname');
            $table->dropColumn(['gone', 'gone_too']);
            $table->text('name')->change();
        });
        Schema::rename('shop_items', 'products');
        Schema::dropIfExists('trash');
        if (! Schema::hasColumn('shops', 'rank')) {
            Schema::table('shops', fn (Blueprint $table) => $table->integer('rank')->default(1));
        }
        if (Schema::hasTable('trash')) {
            return;
        }
        Schema::whenTableDoesntHaveColumn('products', 'price', function (Blueprint $table) {
            $table->unsignedBigInteger('price')->default(0);
        });
    }
};
