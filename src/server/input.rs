//! 標準入力から、メッセージを 1 つずつ読む。
//!
//! `lsp_server::Message::read` は、知らされた長さの領域を本文が届く前に確保するので、大きすぎる
//! `Content-Length` でプロセスごと落ちる。対のないサロゲートを含むメッセージも断る。

use std::io::{self, BufRead, Read as _};

use lsp_server::Message;
use memchr::memchr;

/// 本文が届く前に確保する大きさの上限。ほとんどのメッセージは、伸ばさずに収まる。
const FIRST_CAPACITY: u64 = 8 << 10;

/// メッセージを 1 つ読む。入力が閉じていれば、途中まで届いていても `None`。
///
/// # Errors
///
/// 読めないメッセージは `InvalidData`。続きから、次のメッセージを読める。ほかは、入力を読めないとき。
pub(super) fn read(input: &mut impl BufRead) -> io::Result<Option<Message>> {
    let Some(length) = content_length(input)? else {
        return Ok(None);
    };
    // 長さは相手の言い値なので、先に確保するのは少しだけにし、あとは届いた分だけを持つ。
    let mut body = Vec::with_capacity(length.min(FIRST_CAPACITY) as usize);
    input.take(length).read_to_end(&mut body)?;
    if (body.len() as u64) < length {
        return Ok(None);
    }
    let body = String::from_utf8(body).map_err(invalid)?;
    let message = serde_json::from_str(&body).or_else(|error| {
        // 普通のメッセージを遅くしないよう、読めなかったときだけ調べる。
        match replace_lone_surrogates(&body) {
            Some(replaced) => serde_json::from_str(&replaced),
            None => Err(error),
        }
    });
    message.map(Some).map_err(invalid)
}

/// ヘッダーを空行まで読み、本文の長さを返す。入力が閉じていれば `None`。
fn content_length(input: &mut impl BufRead) -> io::Result<Option<u64>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let malformed = || invalid(format!("malformed header: {line:?}"));
        let header = line.strip_suffix("\r\n").ok_or_else(malformed)?;
        if header.is_empty() {
            return length.map(Some).ok_or_else(|| invalid("no Content-Length"));
        }
        let (name, value) = header.split_once(": ").ok_or_else(malformed)?;
        if name.eq_ignore_ascii_case("Content-Length") {
            length = Some(value.parse().map_err(invalid)?);
        }
    }
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

/// JSON の中の、対のないサロゲートのエスケープを `\uFFFD` に置き換える。なければ `None`。
///
/// JavaScript の文字列は、絵文字の片側だけを持てて、`JSON.stringify` はそれを `\ud83d` のように書く。
/// Rust の文字列では表せない。`U+FFFD` も UTF-16 で 1 つ分なので、後ろの位置はずれない。
fn replace_lone_surrogates(json: &str) -> Option<String> {
    let mut replaced = String::new();
    // `json` のうち、`replaced` に写し終えた所。
    let mut copied = 0;
    let mut at = 0;
    while let Some(found) = memchr(b'\\', &json.as_bytes()[at..]) {
        at += found;
        at += match escaped_unit(json, at) {
            Some(0xD800..=0xDBFF)
                if matches!(escaped_unit(json, at + 6), Some(0xDC00..=0xDFFF)) =>
            {
                12
            }
            Some(0xD800..=0xDFFF) => {
                replaced.push_str(&json[copied..at]);
                replaced.push_str("\\uFFFD");
                copied = at + 6;
                6
            }
            Some(_) => 6,
            // `\\` の 2 つ目を、次のエスケープの始まりと読まない。
            None => 2,
        };
        // 書きかけのエスケープで終わる、壊れた JSON。
        if at >= json.len() {
            break;
        }
    }
    if copied == 0 {
        return None;
    }
    replaced.push_str(&json[copied..]);
    Some(replaced)
}

/// `json` の `at` から始まる `\uXXXX` の値。
fn escaped_unit(json: &str, at: usize) -> Option<u16> {
    let digits = json.get(at..at + 6)?.strip_prefix("\\u")?;
    u16::from_str_radix(digits, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(body: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    /// `escaped`（JSON の文字列の中身）を持つ知らせを読み、その文字列を返す。
    fn decoded(escaped: &str) -> String {
        let body = format!(r#"{{"jsonrpc":"2.0","method":"m","params":["{escaped}"]}}"#);
        match read(&mut framed(&body).as_slice()) {
            Ok(Some(Message::Notification(sent))) => sent.params[0].as_str().unwrap().to_owned(),
            other => panic!("{escaped}: {other:?}"),
        }
    }

    #[test]
    fn a_lone_surrogate_is_read_as_one_replacement_character() {
        for escaped in [r"\ud800", r"\uD800", r"\udc00"] {
            assert_eq!(decoded(&format!("a{escaped}b")), "a\u{FFFD}b", "{escaped}");
            assert_eq!(decoded(escaped), "\u{FFFD}", "{escaped}");
        }
    }

    #[test]
    fn only_the_first_of_two_high_surrogates_is_replaced_before_a_low_one() {
        assert_eq!(decoded(r"\ud800\ud83d\ude00"), "\u{FFFD}😀");
    }

    #[test]
    fn surrogates_in_the_reverse_order_are_replaced_separately() {
        assert_eq!(decoded(r"\udc00\ud800"), "\u{FFFD}\u{FFFD}");
    }

    #[test]
    fn the_rest_of_a_message_with_a_lone_surrogate_is_unchanged() {
        assert_eq!(
            decoded(r"\ud800|\ud83d\ude00|\\ud800|\n\u3042|日本語"),
            "\u{FFFD}|😀|\\ud800|\nあ|日本語"
        );
        // エスケープされた逆スラッシュのすぐ後の、本物のエスケープ。
        assert_eq!(decoded(r"\\\ud800"), "\\\u{FFFD}");
    }

    #[test]
    fn broken_escapes_are_invalid_data_and_the_next_message_is_read() {
        let start = r#"{"jsonrpc":"2.0","method":"m","params":[""#;
        for end in [
            r"\",
            r"\ud8",
            r"\ud800",
            r"\ud800\",
            r#"\u日本語"]}"#,
            r#"\ud800\u日本語"]}"#,
        ] {
            let mut bytes = framed(&format!("{start}{end}"));
            bytes.extend(framed(r#"{"jsonrpc":"2.0","method":"next"}"#));
            let mut input = bytes.as_slice();

            let error = read(&mut input).expect_err(end);
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{end}");

            match read(&mut input) {
                Ok(Some(Message::Notification(sent))) => assert_eq!(sent.method, "next", "{end}"),
                other => panic!("{end}: {other:?}"),
            }
        }
    }

    #[test]
    fn an_input_closed_before_the_whole_body_has_no_message() {
        for length in ["100", "9999999999999999", "18446744073709551615"] {
            let bytes = format!("Content-Length: {length}\r\n\r\n{{}}");
            let message = read(&mut bytes.as_bytes());
            assert!(matches!(message, Ok(None)), "{length}: {message:?}");
        }
    }

    #[test]
    fn a_length_beyond_u64_is_invalid_data() {
        let bytes = "Content-Length: 18446744073709551616\r\n\r\n{}";
        let error = read(&mut bytes.as_bytes()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
