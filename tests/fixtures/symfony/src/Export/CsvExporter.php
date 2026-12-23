<?php

namespace App\Export;
//            ^^^^^^ none

use App\Contract\Describable;

final class CsvExporter extends Exporter
{
    private string $separator = ',';

    public function format(): string
    //              ^^^^^^ decl: App\Export\CsvExporter::format
    {
        return 'csv';
    }

    public function withSeparator(string $separator): static
    //              ^^^^^^^^^^^^^ decl: App\Export\CsvExporter::withSeparator
    {
        $copy = clone $this;
        // <- type: App\Export\CsvExporter
        $copy->separator = $separator;
        //     ^^^^^^^^^ def: App\Export\CsvExporter::$separator

        return $copy;
    }

    protected function row(Describable $item): string
    //                 ^^^ decl: App\Export\CsvExporter::row
    {
        return $item->caption.$this->separator.$item->describe();
        //            ^^^^^^^ def: App\Contract\Describable::$caption
        //                           ^^^^^^^^^ def: App\Export\CsvExporter::$separator
        //                                            ^^^^^^^^ def: App\Contract\Describable::describe
    }

    protected function heading(): string
    //                 ^^^^^^^ decl: App\Export\CsvExporter::heading
    {
        return 'caption'.$this->separator.parent::heading();
        //      ^^^^^^^ none
        //                                        ^^^^^^^ def: App\Export\Exporter::heading
    }
}
