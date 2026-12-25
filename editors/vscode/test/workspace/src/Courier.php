<?php

namespace App;

use App\Moving\Parcel;

final class Courier
{
    public function deliver(Parcel $parcel): Parcel
    {
        return $parcel;
    }
}
