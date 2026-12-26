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
        self.locate(text, position).0
    }

    /// [`Self::offset`] と、そこにある文字のサロゲートペアの間を指しているか。
    fn locate(self, text: &str, position: Position) -> (usize, bool) {
        let start = match position.line.checked_sub(1) {
            None => 0,
            Some(before) => match text.match_indices('\n').nth(before as usize) {
                Some((newline, _)) => newline + 1,
                None => return (text.len(), false),
            },
        };
        let line = text[start..].split('\n').next().unwrap_or_default();
        let line = line.trim_end_matches('\r');
        let mut column = 0;
        for (at, character) in line.char_indices() {
            let before = column;
            column += self.units(character);
            if column > position.character as usize {
                let is_between = self == Self::Utf16 && before < position.character as usize;
                return (start + at, is_between);
            }
        }
        (start + line.len(), false)
    }

    /// ディスクのファイルは UTF-8 とは限らないので、バイトのまま受け取る。
    pub fn position(self, source: &[u8], offset: usize) -> Position {
        let before = &source[..offset.min(source.len())];
        let start = before
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |newline| newline + 1);
        let line = before.iter().filter(|byte| **byte == b'\n').count();
        written(line, self.length(&before[start..]))
    }

    /// 1 行の中の `text` の長さ。
    fn length(self, text: &[u8]) -> usize {
        let text = String::from_utf8_lossy(text);
        text.chars().map(|character| self.units(character)).sum()
    }

    pub fn range(self, source: &[u8], range: TextRange) -> Range {
        Range::new(
            self.position(source, range.start as usize),
            self.position(source, range.end as usize),
        )
    }

    /// `didChange` の変更を 1 つ当てる。範囲がなければ、全体を置き換える。
    ///
    /// 範囲の端がサロゲートペアの間にあれば、相手には片側が残る。Rust の文字列では表せないので、UTF-16 の
    /// 長さが同じ `U+FFFD` を残し、後ろの位置をずらさない。
    pub fn apply(self, text: &mut String, change: &TextDocumentContentChangeEvent) {
        let Some(range) = change.range else {
            text.clone_from(&change.text);
            return;
        };
        let from = self.locate(text, range.start);
        let ((start, splits_first), (mut end, splits_last)) =
            (from, self.locate(text, range.end).max(from));
        if !splits_first && !splits_last {
            text.replace_range(start..end, &change.text);
            return;
        }
        // 残る片側どうしが隣り合えば、相手の側と同じく 1 つの文字になる。
        let mut units = Vec::new();
        if splits_first {
            units.extend(text[start..].encode_utf16().next());
        }
        units.extend(change.text.encode_utf16());
        if splits_last {
            units.extend(text[end..].encode_utf16().nth(1));
            end += text[end..].chars().next().map_or(0, char::len_utf8);
        }
        text.replace_range(start..end, &String::from_utf16_lossy(&units));
    }
}

fn written(line: usize, column: usize) -> Position {
    Position::new(
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(column).unwrap_or(u32::MAX),
    )
}

/// 1 つのソースの、多くの位置をまとめて変換したもの。[`Encoding::position`] は、呼ぶたびに先頭から数える。
pub struct Positions(Vec<(u32, Position)>);

impl Positions {
    /// `offsets` は、後で尋ねる位置のすべて。順は問わない。
    pub fn new(encoding: Encoding, source: &[u8], mut offsets: Vec<u32>) -> Self {
        offsets.sort_unstable();
        offsets.dedup();
        let (mut before, mut line, mut column) = (0, 0, 0);
        let positions = offsets.into_iter().map(|offset| {
            let end = (offset as usize).min(source.len());
            let passed = &source[before..end];
            before = end;
            let mut last = passed;
            if let Some(newline) = passed.iter().rposition(|byte| *byte == b'\n') {
                line += passed.iter().filter(|byte| **byte == b'\n').count();
                column = 0;
                last = &passed[newline + 1..];
            }
            column += encoding.length(last);
            (offset, written(line, column))
        });
        Self(positions.collect())
    }

    /// `new` に渡していない位置は、渡したもののうちすぐ後のものになる。
    pub fn position(&self, offset: u32) -> Position {
        let at = self.0.partition_point(|(known, _)| *known < offset);
        self.0
            .get(at)
            .map(|(_, position)| *position)
            .unwrap_or_default()
    }

    pub fn range(&self, range: TextRange) -> Range {
        Range::new(self.position(range.start), self.position(range.end))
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
    fn many_positions_are_the_same_as_one_by_one() {
        let source = [TEXT.as_bytes(), b"\xe9 \n\xff"].concat();
        let ends = TEXT.char_indices().map(|(at, _)| at);
        let ends: Vec<usize> = ends.chain(TEXT.len()..=source.len() + 1).collect();
        for encoding in [Encoding::Utf8, Encoding::Utf16] {
            let offsets = ends.iter().rev().map(|at| u32::try_from(*at).unwrap());
            let positions = Positions::new(encoding, &source, offsets.collect());
            for pair in ends.windows(2) {
                let range = TextRange::at(pair[0], pair[1] - pair[0]);
                assert_eq!(positions.range(range), encoding.range(&source, range));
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
    fn a_half_left_of_a_surrogate_pair_becomes_a_replacement_character() {
        // 「😀」と「😁」は UTF-16 で 2。列 1〜3 と 4〜6 にある。
        for (range, inserted, expected) in [
            ([0, 1, 0, 2], "", "a\u{FFFD}b😁c"),
            ([0, 2, 0, 3], "", "a\u{FFFD}b😁c"),
            ([0, 2, 0, 2], "x", "a\u{FFFD}x\u{FFFD}b😁c"),
            ([0, 2, 0, 5], "x", "a\u{FFFD}x\u{FFFD}c"),
            // 終わりが始まりより前にある、壊れた範囲。
            ([0, 2, 0, 0], "x", "a\u{FFFD}x\u{FFFD}b😁c"),
            ([0, 5, 0, 2], "x", "a😀b\u{FFFD}x\u{FFFD}c"),
        ] {
            let mut text = "a😀b😁c".to_owned();
            Encoding::Utf16.apply(&mut text, &change(Some(range), inserted));
            assert_eq!(text, expected, "{range:?} {inserted:?}");
        }
    }

    #[test]
    fn both_ends_inside_surrogate_pairs_on_different_lines_are_kept() {
        let mut text = "a😀b\nc😁d".to_owned();
        Encoding::Utf16.apply(&mut text, &change(Some([0, 2, 1, 2]), "x"));
        assert_eq!(text, "a\u{FFFD}x\u{FFFD}d");
    }

    #[test]
    fn every_utf16_change_matches_the_editor() {
        let original = "a😀😁\nあ😀b\n\n😁";
        let units: Vec<u16> = original.encode_utf16().collect();
        let position = |at: usize| {
            let before = &units[..at];
            let newline = |unit: &u16| *unit == u16::from(b'\n');
            let line = before.iter().filter(|unit| newline(unit)).count();
            let start = before
                .iter()
                .rposition(newline)
                .map_or(0, |found| found + 1);
            written(line, at - start)
        };
        for start in 0..=units.len() {
            for end in 0..=units.len() {
                for inserted in ["", "x", "😂\n"] {
                    // エディターの持つ UTF-16 の列を、そのまま切り貼りする。
                    let mut expected = units.clone();
                    expected.splice(start..end.max(start), inserted.encode_utf16());
                    let mut change = change(None, inserted);
                    change.range = Some(Range::new(position(start), position(end)));
                    let mut text = original.to_owned();
                    Encoding::Utf16.apply(&mut text, &change);
                    assert_eq!(
                        text,
                        String::from_utf16_lossy(&expected),
                        "{start}..{end} {inserted:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn utf8_is_chosen_only_when_accepted() {
        let choose = |accepted| Encoding::choose(&accepted);
        assert_eq!(choose(Value::Null), Encoding::Utf16);
        assert_eq!(choose(json!(["utf-32", "utf-16"])), Encoding::Utf16);
        assert_eq!(choose(json!(["utf-16", "utf-8"])), Encoding::Utf8);
    }
}
