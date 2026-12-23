<?php

namespace App\Http\Resources;

use Illuminate\Http\Request;
use Illuminate\Http\Resources\Json\JsonResource;

class DraftResource extends JsonResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $draft = $this->resource;
        // <- type(laravel): App\Models\Draft

        return [
            'heading' => $this->short_title,
            //                  ^^^^^^^^^^^ def(laravel): App\Models\Draft::getShortTitleAttribute
            'length' => $draft->body_length,
            //                  ^^^^^^^^^^^ def(laravel): App\Models\Draft::bodyLength
        ];
    }
}
