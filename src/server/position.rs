//! LSP の位置（行と列）と、ソースの中のバイトの位置の変換。
//!
//! 行は `\n` だけで区切る。使う側（Taso Code）のエディターと同じ数え方で、単独の `\r` は
//! 行の中の文字とみなす。

use lsp_types::{Position, PositionEncodingKind, Range, TextDocumentContentChangeEvent};

use serde_json::{Value, json};

use super::query::includes;
use crate::parse::TextRange;

/// 列の数え方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
}

impl Encoding {
    /// 相手が受け付ければ、変換の軽い UTF-8。だめなら、必ず使える UTF-16。
    ///
    /// `accepted` は、相手の宣言した `positionEncodings`。
    pub fn choose(accepted: &Value) -> Self {
        if includes(accepted, &json!(PositionEncodingKind::UTF8)) {
            Self::Utf8
        } else {
            Self::Utf16
        }
    }

    pub fn kind(self) -> PositionEncodingKind {
        match self {
            Self::Utf8 => PositionEncodingKind::UTF8,
            Self::Utf16 => PositionEncodingKind::UTF16,
        }
    }

    fn units(self, character: char) -> usize {
        match self {
            Self::Utf8 => character.len_utf8(),
            Self::Utf16 => character.len_utf16(),
        }
    }

    /// 行や列が足りなければ行末か末尾に、文字の途中ならその文字の先頭に丸める。
    pub fn offset(self, text: &str, position: Position) -> usize {
        let start = match position.line.checked_sub(1) {
            None => 0,
            Some(before) => match text.match_indices('\n').nth(before as usize) {
                Some((newline, _)) => newline + 1,
                None => return text.len(),
            },
        };
        let line = text[start..].split('\n').next().unwrap_or_default();
        let line = line.trim_end_matches('\r');
        let mut column = 0;
        for (at, character) in line.char_indices() {
            column += self.units(character);
            if column > position.character as usize {
                return start + at;
            }
        }
        start + line.len()
    }

    /// ディスクのファイルは UTF-8 とは限らないので、バイトのまま受け取る。
    pub fn position(self, source: &[u8], offset: usize) -> Position {
        let before = &source[..offset.min(source.len())];
        let start = before
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |newline| newline + 1);
        let line = before.iter().filter(|byte| **byte == b'\n').count();
        let column: usize = String::from_utf8_lossy(&before[start..])
            .chars()
            .map(|character| self.units(character))
            .sum();
        Position::new(
            u32::try_from(line).unwrap_or(u32::MAX),
            u32::try_from(column).unwrap_or(u32::MAX),
        )
    }

    pub fn range(self, source: &[u8], range: TextRange) -> Range {
        Range::new(
            self.position(source, range.start as usize),
            self.position(source, range.end as usize),
        )
    }

    /// `didChange` の変更を 1 つ当てる。範囲がなければ、全体を置き換える。
    pub fn apply(self, text: &mut String, change: &TextDocumentContentChangeEvent) {
        let Some(range) = change.range else {
            text.clone_from(&change.text);
            return;
        };
        let start = self.offset(text, range.start);
        let end = self.offset(text, range.end).max(start);
        text.replace_range(start..end, &change.text);
    }
}

/// 前から順に位置を求める。[`Encoding::position`] は、そのたびに先頭から数える。
pub struct Cursor<'a> {
    encoding: Encoding,
    source: &'a [u8],
    offset: usize,
    position: Position,
}

impl<'a> Cursor<'a> {
    pub fn new(encoding: Encoding, source: &'a [u8]) -> Self {
        Self {
            encoding,
            source,
            offset: 0,
            position: Position::default(),
        }
    }

    /// `offset` の位置。前に求めたものより手前なら、前のものと同じ。
    pub fn to(&mut self, offset: u32) -> Position {
        let offset = self.source.len().min(offset as usize).max(self.offset);
        let passed = self
            .encoding
            .position(&self.source[self.offset..offset], usize::MAX);
        self.offset = offset;
        self.position = if passed.line == 0 {
            Position::new(
                self.position.line,
                self.position.character + passed.character,
            )
        } else {
            Position::new(self.position.line + passed.line, passed.character)
        };
        self.position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 「あ」は UTF-8 で 3・UTF-16 で 1、「😀」は UTF-8 で 4・UTF-16 で 2。
    const TEXT: &str = "<?php\r\n$aあ😀 = 1;\n\n終";

    fn change(range: Option<[u32; 4]>, text: &str) -> TextDocumentContentChangeEvent {
        TextDocumentContentChangeEvent {
            range: range.map(|[line, column, end_line, end_column]| {
                Range::new(
                    Position::new(line, column),
                    Position::new(end_line, end_column),
                )
            }),
            range_length: None,
            text: text.into(),
        }
    }

    #[test]
    fn every_character_round_trips() {
        for encoding in [Encoding::Utf8, Encoding::Utf16] {
            for (at, character) in TEXT.char_indices() {
                // 改行の `\r` の後ろには、カーソルを置けない。
                if character == '\n' && TEXT[..at].ends_with('\r') {
                    continue;
                }
                let position = encoding.position(TEXT.as_bytes(), at);
                assert_eq!(encoding.offset(TEXT, position), at, "{encoding:?} {at}");
            }
        }
    }

    #[test]
    fn a_cursor_agrees_with_single_positions() {
        for encoding in [Encoding::Utf8, Encoding::Utf16] {
            for step in [1, 2, 5] {
                let mut cursor = Cursor::new(encoding, TEXT.as_bytes());
                for (at, _) in TEXT.char_indices().step_by(step) {
                    let expected = encoding.position(TEXT.as_bytes(), at);
                    assert_eq!(cursor.to(u32::try_from(at).unwrap()), expected, "{at}");
                }
            }
        }
    }

    #[test]
    fn columns_are_counted_in_the_chosen_unit() {
        let at = TEXT.find(" = 1").unwrap();
        let position = |encoding: Encoding| encoding.position(TEXT.as_bytes(), at);
        assert_eq!(position(Encoding::Utf8), Position::new(1, 9));
        assert_eq!(position(Encoding::Utf16), Position::new(1, 5));
    }

    #[test]
    fn positions_outside_the_text_are_clamped() {
        let offset = |line, column| Encoding::Utf16.offset(TEXT, Position::new(line, column));
        // `\r` の手前。
        assert_eq!(offset(0, 99), "<?php".len());
        // サロゲートペアの途中は、その文字の先頭。
        assert_eq!(offset(1, 4), TEXT.find('😀').unwrap());
        assert_eq!(offset(2, 5), TEXT.find('終').unwrap() - 1);
        assert_eq!(offset(99, 0), TEXT.len());
        // UTF-8 の文字の途中。
        let middle = Encoding::Utf8.offset(TEXT, Position::new(1, 3));
        assert_eq!(middle, TEXT.find('あ').unwrap());
    }

    #[test]
    fn sources_that_are_not_utf8_have_positions() {
        assert_eq!(
            Encoding::Utf16.position(b"a\n\xe9b", 3),
            Position::new(1, 1)
        );
        assert_eq!(Encoding::Utf16.position(b"a", 9), Position::new(0, 1));
    }

    #[test]
    fn changes_are_applied_in_the_chosen_unit() {
        let mut text = TEXT.to_owned();
        Encoding::Utf16.apply(&mut text, &change(Some([1, 3, 1, 5]), "b"));
        assert_eq!(text, "<?php\r\n$aあb = 1;\n\n終");
        Encoding::Utf8.apply(&mut text, &change(Some([1, 2, 1, 5]), ""));
        assert_eq!(text, "<?php\r\n$ab = 1;\n\n終");
        Encoding::Utf16.apply(&mut text, &change(Some([0, 5, 2, 0]), " "));
        assert_eq!(text, "<?php \n終");
        // 終わりが始まりより前にある、壊れた範囲。
        Encoding::Utf16.apply(&mut text, &change(Some([0, 5, 0, 1]), "!"));
        assert_eq!(text, "<?php! \n終");
        Encoding::Utf16.apply(&mut text, &change(None, "全体"));
        assert_eq!(text, "全体");
    }

    #[test]
    fn utf8_is_chosen_only_when_accepted() {
        let choose = |accepted| Encoding::choose(&accepted);
        assert_eq!(choose(Value::Null), Encoding::Utf16);
        assert_eq!(choose(json!(["utf-32", "utf-16"])), Encoding::Utf16);
        assert_eq!(choose(json!(["utf-16", "utf-8"])), Encoding::Utf8);
    }
}
