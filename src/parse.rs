//! 構文解析の入口。書きかけのコードも読めるように、設定を 1 か所に揃える。

use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_span::HasSpan;
use mago_syntax::cst::Program;
use mago_syntax::parser::parse_file_content_with_settings;
use mago_syntax::settings::ParserSettings;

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

#[must_use]
pub fn parse<'arena>(arena: &'arena LocalArena, source: &'arena [u8]) -> &'arena Program<'arena> {
    let settings = ParserSettings {
        recover_incomplete: true,
        ..ParserSettings::default()
    };
    // 1 つの木は 1 つのファイルだけを指すので、番号で見分ける必要はない。
    parse_file_content_with_settings(arena, FileId::new(b""), source, settings)
}
