<?php

use App\Entity\Member;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $container): void {
    $container->extension('framework', [
        'secret' => 'sample',
        'test' => $container->env() === 'test',
    ]);
    $container->extension('doctrine', [
        'dbal' => ['driver' => 'pdo_sqlite', 'memory' => true],
        'orm' => ['mappings' => ['App' => [
            'type' => 'attribute',
            'dir' => '%kernel.project_dir%/src/Entity',
            'prefix' => 'App\Entity',
        ]]],
    ]);
    $container->extension('security', [
        'password_hashers' => [Member::class => 'plaintext'],
        //                     ^^^^^^ def: App\Entity\Member
        'providers' => ['members' => ['entity' => ['class' => Member::class, 'property' => 'email']]],
        //                                                                                  ^^^^^ def(symfony): App\Entity\Member::$email
        'firewalls' => ['main' => ['stateless' => true, 'http_basic' => null]],
    ]);
};
