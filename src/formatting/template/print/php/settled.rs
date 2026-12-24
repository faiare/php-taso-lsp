//! 整形しても変わらない、短い式。

use memchr::memchr;

/// 空白を 1 つずつ、前後に置く演算子。
const SPACED: [&str; 11] = [
    "=>", "??", "&&", "||", "===", "!==", "==", "!=", "?", ":", "as",
];

/// `code` が、整形しても変わらないと、字句を読まずに分かるか。
///
/// 変数・名前・数・`'…'`・`->`・`::`・括弧と、決まった演算子だけの 1 行を見分ける。ほとんどの断片はこれなので、
/// 解析と整形を省ける。
pub fn is_settled(code: &str) -> bool {
    let bytes = code.as_bytes();
    let mut at = 0;
    // 直前が、値の終わりか。
    let mut is_value = false;
    while let Some(&byte) = bytes.get(at) {
        let next = bytes.get(at + 1);
        match byte {
            b'\'' => {
                let Some(length) = memchr(b'\'', &bytes[at + 1..]) else {
                    return false;
                };
                if memchr::memchr2(b'\\', b'\n', &bytes[at + 1..at + 1 + length]).is_some() {
                    return false;
                }
                at += length + 2;
                is_value = true;
            }
            b'$' | b'_' | b'\\' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => {
                let is_word = |byte: &u8| byte.is_ascii_alphanumeric() || b"$_\\".contains(byte);
                let length = bytes[at..].iter().take_while(|byte| is_word(byte)).count();
                if is_value || is_rewritten(&code[at..at + length]) {
                    return false;
                }
                at += length;
                is_value = true;
            }
            b'-' if is_value && next == Some(&b'>') => {
                at += 2;
                is_value = false;
            }
            b':' if is_value && next == Some(&b':') => {
                at += 2;
                is_value = false;
            }
            b'(' | b'[' => {
                at += 1;
                is_value = false;
            }
            b')' | b']' if is_value || at > 0 && b"([".contains(&bytes[at - 1]) => {
                at += 1;
                is_value = true;
            }
            b',' if is_value && next == Some(&b' ') => {
                at += 2;
                is_value = false;
            }
            b' ' if is_value => {
                let Some(length) = memchr(b' ', &bytes[at + 1..]) else {
                    return false;
                };
                if !SPACED.contains(&&code[at + 1..at + 1 + length]) {
                    return false;
                }
                at += length + 2;
                is_value = false;
            }
            _ => return false,
        }
    }
    is_value
}

/// 大文字で書いたキーワードなど、書き換えるかもしれない名前か。
fn is_rewritten(word: &str) -> bool {
    ["true", "false", "null"]
        .iter()
        .any(|known| word.eq_ignore_ascii_case(known) && word != *known)
        || ["new", "function", "fn", "clone", "match", "static", "use"]
            .iter()
            .any(|known| word.eq_ignore_ascii_case(known))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_simple_expressions_are_settled() {
        for code in [
            "$name",
            "$post->author->name",
            "route('users.show', ['user' => $user, 'a, b' => 1])",
            "$a ?? 'b'",
            "$items as $key => $item",
            "\\App\\Models\\User::all()",
        ] {
            assert!(is_settled(code), "{code}");
        }
        for code in [
            "",
            "$a,$b",
            "$a  ?? $b",
            "$a ?? ",
            "f( $a )",
            "[$a, ]",
            "!$a",
            "$a . 'b'",
            "\"a\"",
            "NULL",
            "new A()",
            "$a\n->b",
            "$a $b",
            "'a",
        ] {
            assert!(!is_settled(code), "{code}");
        }
    }
}
