<?php

use App\Controller\BookController;
use Symfony\Component\Routing\Loader\Configurator\RoutingConfigurator;

return static function (RoutingConfigurator $routes): void {
    $routes->import('../src/Controller/', 'attribute');
    //       ^^^^^^ def: Symfony\Component\Routing\Loader\Configurator\RoutingConfigurator::import
    $routes->add('stock', '/stock')->controller([BookController::class, 'index']);
    //                               ^^^^^^^^^^ def: Symfony\Component\Routing\Loader\Configurator\Traits\RouteTrait::controller
    //                                           ^^^^^^^^^^^^^^ def: App\Controller\BookController
    //                                                                   ^^^^^ def(symfony): App\Controller\BookController::index
};
