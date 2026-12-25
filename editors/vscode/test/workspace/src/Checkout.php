<?php

namespace App;

final class Checkout
{
    public function run(Catalog $catalog): void
    {
        $catalog->find('978-4');
        $catalog->find(); // 引数の不足
    }
}
