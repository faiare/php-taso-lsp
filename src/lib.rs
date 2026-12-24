//! Taso Code の PHP 言語サーバー。

mod blade;
mod compact;
pub mod completion;
mod composer;
pub mod diagnostics;
pub mod docblock;
pub mod documented;
pub mod folders;
pub mod formatting;
mod framework;
mod header;
pub mod hint;
pub mod hints;
pub mod index;
pub mod infer;
pub mod keys;
pub mod names;
pub mod parse;
pub mod php_value;
pub mod project;
pub mod references;
pub mod rename;
pub mod server;
pub mod stubs;
pub mod symbols;
pub mod tokens;
pub mod types;
