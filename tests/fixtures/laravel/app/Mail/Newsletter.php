<?php

namespace App\Mail;

class Newsletter extends Message
//    ^^^^^^^^^^ decl: App\Mail\Newsletter
{
    public bool $sent = false;

    public function publish(): void
    //              ^^^^^^^ decl: App\Mail\Newsletter::publish
    {
        $this->sent = true;
        //     ^^^^ def: App\Mail\Newsletter::$sent
    }

    public function summary(): string
    //              ^^^^^^^ decl: App\Mail\Newsletter::summary
    {
        return 'News: '.parent::summary();
        //                      ^^^^^^^ def: App\Mail\Message::summary
    }
}
