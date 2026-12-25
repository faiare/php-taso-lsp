<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

/** 列の種類。データベースによって使えないもの（`set` や `geometry` など）は除く。 */
return new class extends Migration
{
    public function up(): void
    {
        Schema::create('migration_kinds', function (Blueprint $table) {
            $table->id();
            $table->integer('integer');
            $table->tinyInteger('tiny_integer');
            $table->smallInteger('small_integer');
            $table->mediumInteger('medium_integer');
            $table->bigInteger('big_integer');
            $table->unsignedInteger('unsigned_integer');
            $table->unsignedBigInteger('unsigned_big_integer');
            $table->foreignId('foreign_id');
            $table->boolean('boolean');
            $table->char('char', 4);
            $table->string('string')->default("it's; (a) \"b\", `c`")->comment('a; b, (c) it\'s');
            $table->tinyText('tiny_text');
            $table->text('text');
            $table->mediumText('medium_text');
            $table->longText('long_text');
            $table->enum('enum', ['a', 'b,c', 'd)']);
            $table->json('json');
            $table->jsonb('jsonb');
            $table->date('date');
            $table->dateTime('date_time');
            $table->dateTimeTz('date_time_tz');
            $table->time('time');
            $table->timeTz('time_tz');
            $table->timestamp('timestamp')->nullable();
            $table->timestampTz('timestamp_tz')->nullable();
            $table->uuid('uuid');
            $table->ulid('ulid');
            $table->foreignUuid('foreign_uuid');
            $table->ipAddress();
            $table->macAddress();
            $table->rememberToken();
            $table->softDeletes();
            $table->timestamps();
            $table->uuidMorphs('owner');
            $table->numericMorphs('target');
            $table->decimal('decimal');
            $table->float('float');
            $table->double('double');
            $table->year('year');
            $table->binary('binary');
            // 名前が SQL の予約語や、制約の始まりと同じもの。
            $table->string('key');
            $table->string('index');
            $table->string('order');
            $table->string('primary');
            $table->string('check');
            $table->string('userName');
            $table->index(['string', 'integer']);
            $table->unique('uuid');
        });
    }
};
