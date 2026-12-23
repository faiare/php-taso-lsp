<?php

namespace App\Mail;

abstract class Message
{
    final public function __construct(public string $title)
    //                                              ^^^^^^ decl: App\Mail\Message::$title
    {
    }

    public static function make(string $title): static
    //                                 ^^^^^^ mark: title
    {
        return new static($title);
        //                ^^^^^^ def: @title
        //                ^^^^^^ type: string
    }

    public function summary(): string
    //              ^^^^^^^ decl: App\Mail\Message::summary
    {
        return $this->title;
        //            ^^^^^ def: App\Mail\Message::$title
    }
}
