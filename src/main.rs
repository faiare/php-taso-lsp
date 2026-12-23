use std::io;
use std::process::ExitCode;

fn main() -> io::Result<ExitCode> {
    php_taso_lsp::server::run()
}
