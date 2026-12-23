<?php

namespace App\Export;
//            ^^^^^^ none

use App\Contract\Describable;
use Symfony\Component\DependencyInjection\Attribute\Autowire;

final class JsonExporter extends Exporter
{
    public function __construct(
        #[Autowire(param: 'app.json_flags')] private readonly int $flags,
        //^^^^^^^^ def: Symfony\Component\DependencyInjection\Attribute\Autowire
    ) {
    }

    public function format(): string
    //              ^^^^^^ decl: App\Export\JsonExporter::format
    {
        return 'json';
    }

    protected function row(Describable $item): string
    //                 ^^^ decl: App\Export\JsonExporter::row
    {
        return json_encode(['text' => $item->describe()], $this->flags);
        //                                   ^^^^^^^^ def: App\Contract\Describable::describe
        //                                                       ^^^^^ def: App\Export\JsonExporter::$flags
    }
}
