<?php

namespace App;

use Symfony\Bundle\FrameworkBundle\Kernel\MicroKernelTrait;
use Symfony\Component\HttpKernel\Kernel as BaseKernel;

class Kernel extends BaseKernel
//                   ^^^^^^^^^^ def: Symfony\Component\HttpKernel\Kernel
{
    use MicroKernelTrait;
    //  ^^^^^^^^^^^^^^^^ def: Symfony\Bundle\FrameworkBundle\Kernel\MicroKernelTrait
}
