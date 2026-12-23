<?php

namespace App\Command;

use App\Service\Catalog;
use Symfony\Component\Console\Attribute\Argument;
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Attribute\Option;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Style\SymfonyStyle;

#[AsCommand('app:export-books', 'Prints every book on the shelves.')]
//^^^^^^^^^ def: Symfony\Component\Console\Attribute\AsCommand
final readonly class ExportBooksCommand
{
    public function __construct(private Catalog $catalog)
    {
    }

    public function __invoke(SymfonyStyle $io, #[Argument] string $format = 'csv', #[Option] bool $report = false): int
    {
        $io->writeln($report ? $this->catalog->report() : $this->catalog->export($format));
        // <- type: Symfony\Component\Console\Style\SymfonyStyle
        //   ^^^^^^^ def: Symfony\Component\Console\Style\SymfonyStyle::writeln
        //                                     ^^^^^^ def: App\Service\Catalog::report
        //                                                                ^^^^^^ def: App\Service\Catalog::export

        return Command::SUCCESS;
        //              ^^^^^^^ def: Symfony\Component\Console\Command\Command::SUCCESS
    }
}
