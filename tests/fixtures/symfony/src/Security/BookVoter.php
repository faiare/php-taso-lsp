<?php

namespace App\Security;

use App\Entity\Book;
//             ^^^^ def: App\Entity\Book
use App\Entity\Member;
use Symfony\Component\Security\Core\Authentication\Token\TokenInterface;
use Symfony\Component\Security\Core\Authorization\Voter\Vote;
use Symfony\Component\Security\Core\Authorization\Voter\Voter;

/** @extends Voter<string, Book> */
final class BookVoter extends Voter
{
    public const string BORROW = 'BOOK_BORROW';
    //                  ^^^^^^ decl: App\Security\BookVoter::BORROW

    protected function supports(string $attribute, mixed $subject): bool
    {
        return $attribute === self::BORROW && $subject instanceof Book;
        //                          ^^^^^^ def: App\Security\BookVoter::BORROW
        //                                                        ^^^^ def: App\Entity\Book
    }

    protected function voteOnAttribute(string $attribute, mixed $subject, TokenInterface $token, ?Vote $vote = null): bool
    {
        $user = $token->getUser();
        // <- type: Symfony\Component\Security\Core\User\UserInterface|null
        //              ^^^^^^^ def: Symfony\Component\Security\Core\Authentication\Token\TokenInterface::getUser

        return $user instanceof Member && $user->currentLoan() === null;
        //                                ^^^^^ type: App\Entity\Member
        //                                       ^^^^^^^^^^^ def: App\Entity\Member::currentLoan
    }
}
