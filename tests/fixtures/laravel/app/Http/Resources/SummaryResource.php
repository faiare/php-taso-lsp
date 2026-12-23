<?php

namespace App\Http\Resources;

use Illuminate\Http\Request;
use Illuminate\Http\Resources\Json\JsonResource;

class SummaryResource extends JsonResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return ['count' => $this->whenLoaded('comments', fn () => $this->comments->count())];
        //                                    ^^^^^^^^ maybe: App\Models\Post::comments
        //                                                               ^^^^^^^^ maybe: App\Models\Post::comments
    }
}
