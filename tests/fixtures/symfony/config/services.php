<?php

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $container): void {
    $container->parameters()
        ->set('app.page_size', 5)
        ->set('app.json_flags', JSON_THROW_ON_ERROR | JSON_UNESCAPED_SLASHES);

    $services = $container->services()->defaults()->autowire()->autoconfigure();
    //                      ^^^^^^^^ def: Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator::services
    $services->load('App\\', '../src/')->exclude('../src/{Dto,Entity,Enum,Event,Kernel.php}');
    //         ^^^^ def: Symfony\Component\DependencyInjection\Loader\Configurator\AbstractServiceConfigurator::load
};
