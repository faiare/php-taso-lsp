//! 利用者に見せる文の言語。
//!
//! 文は、使う所で [`localized!`] にすべての言語を並べて書く。言語を足すと、訳のない所がコンパイルエラーになる。

/// 相手の画面の言語。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    English,
    Japanese,
}

impl Locale {
    /// IETF の言語タグ（`ja-JP` など）の言語。扱わない言語なら英語。
    #[must_use]
    pub fn of(tag: &str) -> Self {
        let language = tag.split('-').next().unwrap_or_default();
        if language.eq_ignore_ascii_case("ja") {
            Self::Japanese
        } else {
            Self::English
        }
    }
}

/// `$locale` の言語の文。埋め込む値は `{name}` の形だけで書く。
macro_rules! localized {
    ($locale:expr, $english:literal, $japanese:literal $(,)?) => {
        match $locale {
            $crate::locale::Locale::English => format!($english),
            $crate::locale::Locale::Japanese => format!($japanese),
        }
    };
}
pub(crate) use localized;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_part_of_the_tag_decides() {
        for tag in ["ja", "ja-JP", "JA-jp", "ja-Jpan-JP"] {
            assert_eq!(Locale::of(tag), Locale::Japanese, "{tag}");
        }
        for tag in ["", "en", "en-US", "fr", "jav", "en-JA", "zh-Hans"] {
            assert_eq!(Locale::of(tag), Locale::English, "{tag}");
        }
    }
}
