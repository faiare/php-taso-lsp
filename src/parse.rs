//! 構文解析の入口。書きかけのコードも読めるように、設定を 1 か所に揃える。

use std::path::Path;

use mago_allocator::{Arena, LocalArena};
use mago_database::file::FileId;
use mago_span::HasSpan;
use mago_syntax::cst::Program;
use mago_syntax::lexer::Lexer;
use mago_syntax::parser::{parse_file_content_with_settings, parse_tokens_with_settings};
use mago_syntax::settings::{LexerSettings, ParserSettings};
use mago_syntax_core::input::Input;

use crate::blade;

/// ソースの中の範囲（バイト）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextRange {
    pub start: u32,
    pub end: u32,
}

impl TextRange {
    #[must_use]
    pub fn of(node: &impl HasSpan) -> Self {
        let span = node.span();
        Self {
            start: span.start.offset,
            end: span.end.offset,
        }
    }

    /// `start` から `length` バイトの範囲。
    #[must_use]
    pub fn at(start: usize, length: usize) -> Self {
        let offset = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        Self {
            start: offset(start),
            end: offset(start + length),
        }
    }

    /// 後ろの `length` バイトだけの範囲。
    #[must_use]
    pub fn last(self, length: usize) -> Self {
        let length = u32::try_from(length).unwrap_or(u32::MAX);
        Self {
            start: self.end.saturating_sub(length).max(self.start),
            end: self.end,
        }
    }
}

/// ファイルの書き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Php,
    Blade,
}

impl Syntax {
    #[must_use]
    pub fn of(path: &Path) -> Self {
        if path.as_os_str().as_encoded_bytes().ends_with(b".blade.php") {
            Self::Blade
        } else {
            Self::Php
        }
    }

    /// `source` の構文木。位置は、どの書き方でも `source` のもの。
    #[must_use]
    pub fn parse<'arena>(
        self,
        arena: &'arena LocalArena,
        source: &[u8],
    ) -> &'arena Program<'arena> {
        let settings = ParserSettings {
            recover_incomplete: true,
            ..ParserSettings::default()
        };
        match self {
            Self::Php => parse_file_content_with_settings(arena, FILE, source, settings),
            Self::Blade => {
                let source = arena.alloc_slice_copy(source);
                let tokens = blade::tokens(source);
                parse_tokens_with_settings(arena, FILE, source, tokens, settings)
            }
        }
    }

    /// `source` の字句。
    pub(crate) fn lexer(self, source: &[u8]) -> Lexer<'_> {
        match self {
            Self::Php => Lexer::new(Input::new(FILE, source), LexerSettings::default()),
            Self::Blade => Lexer::replay(FILE, blade::tokens(source)),
        }
    }
}

/// 1 つの木は 1 つのファイルだけを指すので、番号で見分ける必要はない。
const FILE: FileId = FileId::zero();

/// PHP のソースの構文木。
#[must_use]
pub fn parse<'arena>(arena: &'arena LocalArena, source: &[u8]) -> &'arena Program<'arena> {
    Syntax::Php.parse(arena, source)
}
