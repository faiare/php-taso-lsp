<?php

namespace App\Repository;

use App\Entity\Book;
//             ^^^^ def: App\Entity\Book
use App\Enum\Genre;
use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
use Doctrine\Persistence\ManagerRegistry;

/** @extends ServiceEntityRepository<Book> */
class BookRepository extends ServiceEntityRepository
{
    public function __construct(ManagerRegistry $registry)
    {
        parent::__construct($registry, Book::class);
        //      ^^^^^^^^^^^ def: Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository::__construct
        //                             ^^^^ def: App\Entity\Book
    }

    /** @return list<Book> */
    public function onShelf(?Genre $genre = null, int $limit = 10): array
    //                             ^^^^^^ mark: genre
    //              ^^^^^^^ decl: App\Repository\BookRepository::onShelf
    {
        $query = $this->createQueryBuilder('b')->orderBy('b.title')->setMaxResults($limit);
        // <- type: Doctrine\ORM\QueryBuilder
        //              ^^^^^^^^^^^^^^^^^^ def: Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository::createQueryBuilder
        //                                       ^^^^^^^ def: Doctrine\ORM\QueryBuilder::orderBy
        //                                                           ^^^^^^^^^^^^^ def: Doctrine\ORM\QueryBuilder::setMaxResults
        if ($genre !== null) {
            $query->andWhere('b.genre = :genre')->setParameter('genre', $genre);
            //      ^^^^^^^^ def: Doctrine\ORM\QueryBuilder::andWhere
            //                                    ^^^^^^^^^^^^ def: Doctrine\ORM\QueryBuilder::setParameter
            //                                                          ^^^^^^ def: @genre
            //                                                          ^^^^^^ type: App\Enum\Genre
        }

        return $query->getQuery()->getResult();
        //             ^^^^^^^^ def: Doctrine\ORM\QueryBuilder::getQuery
        //                         ^^^^^^^^^ def: Doctrine\ORM\AbstractQuery::getResult
    }

    public function newest(): array
    {
        return $this->findBy([], ['id' => 'DESC']);
        //            ^^^^^^ def: Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository::findBy
        //                         ^^ def(symfony): App\Entity\Book::$id
    }

    public function titled(string $title): ?Book
    //                            ^^^^^^ mark: title
    //                                      ^^^^ def: App\Entity\Book
    {
        $book = $this->findOneBy(['title' => $title]);
        // <- type: App\Entity\Book|null
        //             ^^^^^^^^^ def: Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository::findOneBy
        //                         ^^^^^ def(symfony): App\Entity\Book::$title
        //                                   ^^^^^^ def: @title

        return $book;
    }
}
