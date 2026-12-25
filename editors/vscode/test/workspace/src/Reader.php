<?php

namespace App;

final class Reader
{
    public function read(Catalog $catalog): void
    {
        $latest = $catalog->latest();
        echo $latest->isbn;
    }
}
