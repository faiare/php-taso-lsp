<?php

namespace App\Controller;

use App\Dto\BookInput;
use App\Entity\Book;
//             ^^^^ def: App\Entity\Book
use App\Entity\Member;
use App\Enum\Genre;
use App\Repository\BookRepository;
use App\Security\BookVoter;
use App\Service\Lending;
use Doctrine\ORM\EntityManagerInterface;
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpKernel\Attribute\MapQueryParameter;
use Symfony\Component\HttpKernel\Attribute\MapRequestPayload;
use Symfony\Component\Routing\Attribute\Route;
use Symfony\Component\Security\Http\Attribute\CurrentUser;

#[Route('/books')]
//^^^^^ def: Symfony\Component\Routing\Attribute\Route
final class BookController extends AbstractController
{
    #[Route('', methods: ['GET'])]
    public function index(BookRepository $books, #[MapQueryParameter] string $genre = ''): JsonResponse
    {
        $found = $books->onShelf($genre === '' ? null : Genre::fromCode($genre));
        // <- type: array<int, App\Entity\Book>
        //               ^^^^^^^ def: App\Repository\BookRepository::onShelf
        //                                                     ^^^^^^^^ def: App\Enum\Genre::fromCode

        return $this->json(array_map(self::present(...), $found));
        //            ^^^^ def: Symfony\Bundle\FrameworkBundle\Controller\AbstractController::json
        //                                 ^^^^^^^ def: App\Controller\BookController::present
    }

    #[Route('', methods: ['POST'])]
    public function create(#[MapRequestPayload] BookInput $input, BookRepository $books, EntityManagerInterface $entityManager): JsonResponse
    //                       ^^^^^^^^^^^^^^^^^ def: Symfony\Component\HttpKernel\Attribute\MapRequestPayload
    {
        $book = $books->titled($input->title);
        // <- mark: book
        // <- type: App\Entity\Book|null
        //              ^^^^^^ def: App\Repository\BookRepository::titled
        //                             ^^^^^ def: App\Dto\BookInput::$title
        if ($book === null) {
            $book = $input->toBook();
            // <- type: App\Entity\Book
            //              ^^^^^^ def: App\Dto\BookInput::toBook
            $entityManager->persist($book);
            $entityManager->flush();
        }

        return $this->json(self::present($book), JsonResponse::HTTP_CREATED);
        //                               ^^^^^ type: App\Entity\Book
        //                       ^^^^^^^ def: App\Controller\BookController::present
        //                                                     ^^^^^^^^^^^^ def: Symfony\Component\HttpFoundation\Response::HTTP_CREATED
    }

    #[Route('/mine', methods: ['GET'])]
    public function mine(): JsonResponse
    {
        $member = $this->getUser();
        // <- type(symfony): App\Entity\Member|null
        //               ^^^^^^^ def: Symfony\Bundle\FrameworkBundle\Controller\AbstractController::getUser
        $loan = $member?->currentLoan();
        // <- type(symfony): App\Entity\Loan|null
        //                ^^^^^^^^^^^ def(symfony): App\Entity\Member::currentLoan

        return $this->json(['loan' => $loan?->id]);
        //                                    ^^ def(symfony): App\Entity\Loan::$id
    }

    #[Route('/{id}/borrow', methods: ['POST'])]
    public function borrow(Book $book, #[CurrentUser] ?Member $member, Lending $lending): JsonResponse
    //              ^^^^^^ decl: App\Controller\BookController::borrow
    //                     ^^^^ def: App\Entity\Book
    {
        $this->denyAccessUnlessGranted(BookVoter::BORROW, $book);
        //     ^^^^^^^^^^^^^^^^^^^^^^^ def: Symfony\Bundle\FrameworkBundle\Controller\AbstractController::denyAccessUnlessGranted
        //                                        ^^^^^^ def: App\Security\BookVoter::BORROW
        $loan = $lending->borrow($book, $member);
        // <- type: App\Entity\Loan
        //                ^^^^^^ def: App\Service\Lending::borrow

        return $this->json(['id' => $loan->id, 'borrower' => $loan->borrower->email]);
        //                                 ^^ def: App\Entity\Loan::$id
        //                                      ^^^^^^^^ none
        //                                                          ^^^^^^^^ def: App\Entity\Loan::$borrower
    }

    /** @return array{id: int|null, title: string, label: string} */
    private static function present(Book $book): array
    //                              ^^^^ def: App\Entity\Book
    {
        return ['id' => $book->id, 'title' => $book->title, 'label' => $book->label];
        //                     ^^ def: App\Entity\Book::$id
        //                          ^^^^^ none
        //                                           ^^^^^ def: App\Entity\Book::$title
        //                                                   ^^^^^ none
        //                                                                    ^^^^^ def: App\Entity\Concerns\Labelled::$label
    }
}
