<?php

namespace App\Models;

use App\Enums\PostStatus;
//            ^^^^^^^^^^ def: App\Enums\PostStatus
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Casts\Attribute;
use Illuminate\Database\Eloquent\Model;

class Draft extends Model
{
    protected $table = 'posts';

    protected $casts = ['status' => PostStatus::class, 'user_id' => 'integer', 'checked_at' => 'datetime'];
    //                              ^^^^^^^^^^ def: App\Enums\PostStatus

    public function owner()
    {
        return $this->belongsTo(User::class, 'user_id')->withDefault();
    }

    public function notes()
    {
        return $this->hasMany(Comment::class, 'post_id');
        //                    ^^^^^^^ def: App\Models\Comment
    }

    public function scopeTitled(Builder $query, string $words): void
    //              ^^^^^^^^^^^ decl: App\Models\Draft::scopeTitled
    {
        $query->where('body', $words);
    }

    public function getShortTitleAttribute(): string
    //              ^^^^^^^^^^^^^^^^^^^^^^ decl: App\Models\Draft::getShortTitleAttribute
    {
        return substr($this->body, 0, 5);
    }

    /** @return Attribute<int, never> */
    protected function bodyLength(): Attribute
    //                 ^^^^^^^^^^ decl: App\Models\Draft::bodyLength
    {
        return Attribute::get(fn () => strlen($this->body));
    }
}
