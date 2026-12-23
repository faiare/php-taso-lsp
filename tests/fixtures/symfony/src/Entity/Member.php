<?php

namespace App\Entity;

use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;
use Symfony\Bridge\Doctrine\Validator\Constraints\UniqueEntity;
use Symfony\Component\Security\Core\User\PasswordAuthenticatedUserInterface;
use Symfony\Component\Security\Core\User\UserInterface;

#[ORM\Entity]
#[UniqueEntity('email')]
//              ^^^^^ def(symfony): App\Entity\Member::$email
class Member implements UserInterface, PasswordAuthenticatedUserInterface
{
    #[ORM\Id, ORM\GeneratedValue, ORM\Column]
    public private(set) ?int $id = null;

    /** @var Collection<int, Loan> */
    #[ORM\OneToMany(targetEntity: Loan::class, mappedBy: 'borrower')]
    //                            ^^^^ def: App\Entity\Loan
    //                                                    ^^^^^^^^ def(symfony): App\Entity\Loan::$borrower
    #[ORM\OrderBy(['returnedAt' => 'ASC'])]
    //              ^^^^^^^^^^ def(symfony): App\Entity\Loan::$returnedAt
    public private(set) Collection $loans;
    //                             ^^^^^^ decl: App\Entity\Member::$loans

    public function __construct(
        #[ORM\Column(unique: true)] public private(set) string $email,
        #[ORM\Column] private string $password,
    ) {
        $this->loans = new ArrayCollection();
        //     ^^^^^ def: App\Entity\Member::$loans
    }

    public function currentLoan(): ?Loan
    //              ^^^^^^^^^^^ decl: App\Entity\Member::currentLoan
    {
        $current = $this->loans->findFirst(static fn (int $key, Loan $loan) => $loan->returnedAt === null);
        // <- type: App\Entity\Loan|null
        //                ^^^^^ def: App\Entity\Member::$loans
        //                       ^^^^^^^^^ def: Doctrine\Common\Collections\ReadableCollection::findFirst
        //                                                                     ^^^^^ type: App\Entity\Loan
        //                                                                            ^^^^^^^^^^ def: App\Entity\Loan::$returnedAt

        return $current;
    }

    public function getRoles(): array
    {
        return ['ROLE_USER'];
    }

    public function getPassword(): string
    {
        return $this->password;
        //            ^^^^^^^^ def: App\Entity\Member::$password
    }

    public function getUserIdentifier(): string
    {
        return $this->email;
        //            ^^^^^ def: App\Entity\Member::$email
    }
}
