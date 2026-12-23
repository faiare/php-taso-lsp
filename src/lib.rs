//! Taso Code の PHP 言語サーバー。

pub mod completion;
pub mod diagnostics;
pub mod docblock;
pub mod documented;
mod framework;
pub mod hint;
pub mod index;
pub mod infer;
pub mod names;
pub mod parse;
pub mod php_value;
pub mod project;
pub mod references;
pub mod rename;
pub mod server;
pub mod stubs;
pub mod types;
