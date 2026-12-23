<?php

namespace App\Export;
//            ^^^^^^ none

use App\Contract\Describable;
use Symfony\Component\DependencyInjection\Attribute\AutoconfigureTag;

#[AutoconfigureTag]
//^^^^^^^^^^^^^^^^ def: Symfony\Component\DependencyInjection\Attribute\AutoconfigureTag
abstract class Exporter
{
    private bool $header = false;

    abstract public function format(): string;
    //                       ^^^^^^ decl: App\Export\Exporter::format

    abstract protected function row(Describable $item): string;
    //                          ^^^ decl: App\Export\Exporter::row

    /** @param iterable<Describable> $items */
    final public function export(iterable $items): string
    //                    ^^^^^^ decl: App\Export\Exporter::export
    {
        $lines = $this->header ? [$this->heading()] : [];
        //              ^^^^^^ def: App\Export\Exporter::$header
        //                               ^^^^^^^ def: App\Export\Exporter::heading
        foreach ($items as $item) {
            $lines[] = $this->row($item);
            //                ^^^ def: App\Export\Exporter::row
            //                    ^^^^^ type: App\Contract\Describable
        }

        return implode("\n", $lines);
    }

    public function withHeader(): static
    //              ^^^^^^^^^^ decl: App\Export\Exporter::withHeader
    {
        $copy = clone $this;
        $copy->header = true;
        //     ^^^^^^ def: App\Export\Exporter::$header

        return $copy;
    }

    protected function heading(): string
    //                 ^^^^^^^ decl: App\Export\Exporter::heading
    {
        return 'description';
    }
}
