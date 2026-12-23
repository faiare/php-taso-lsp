<?php

namespace App\Models;

use App\Contracts\Publishable;
use App\Enums\PostStatus;
//            ^^^^^^^^^^ def: App\Enums\PostStatus
use App\Models\Concerns\HasSlug;
use Database\Factories\PostFactory;
use Illuminate\Database\Eloquent\Attributes\Scope;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;
use Illuminate\Database\Eloquent\Relations\HasMany;

class Post extends Model implements Publishable
{
    /** @use HasFactory<PostFactory> */
    use HasFactory;
    use HasSlug;
    //  ^^^^^^^ def: App\Models\Concerns\HasSlug

    protected $fillable = ['title', 'body', 'status'];
    //                      ^^^^^ none

    /** @return BelongsTo<User, $this> */
    public function author(): BelongsTo
    //              ^^^^^^ decl: App\Models\Post::author
    {
        return $this->belongsTo(User::class, 'user_id');
    }

    /** @return HasMany<Comment, $this> */
    public function comments(): HasMany
    //              ^^^^^^^^ decl: App\Models\Post::comments
    {
        return $this->hasMany(Comment::class);
        //                    ^^^^^^^ def: App\Models\Comment
    }

    /** @param Builder<Post> $query */
    #[Scope]
    protected function published(Builder $query): void
    //                 ^^^^^^^^^ decl: App\Models\Post::published
    {
        $query->where('status', PostStatus::Published);
        // <- type: Illuminate\Database\Eloquent\Builder<App\Models\Post>
        //      ^^^^^ def: Illuminate\Database\Eloquent\Builder::where
        //                      ^^^^^^^^^^ def: App\Enums\PostStatus
        //                                  ^^^^^^^^^ def: App\Enums\PostStatus::Published
    }

    public function publish(): void
    //              ^^^^^^^ decl: App\Models\Post::publish
    {
        $this->status = PostStatus::Published;
        // <- type: App\Models\Post
        //              ^^^^^^^^^^ def: App\Enums\PostStatus
        //                          ^^^^^^^^^ def: App\Enums\PostStatus::Published
        $this->slug = $this->makeSlug();
        //                   ^^^^^^^^ def: App\Models\Concerns\HasSlug::makeSlug
        $this->save();
        //     ^^^^ def: Illuminate\Database\Eloquent\Model::save
    }

    protected function slugSource(): string
    //                 ^^^^^^^^^^ decl: App\Models\Post::slugSource
    {
        return $this->title;
        //            ^^^^^ none
    }

    protected function casts(): array
    {
        return ['status' => PostStatus::class];
        //                  ^^^^^^^^^^ def: App\Enums\PostStatus
    }
}
