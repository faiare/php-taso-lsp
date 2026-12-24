//! 属性の値の種類。

use super::tree::{Part, Tag, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 空白で区切った名前。空白の数と改行に意味がない。
    Names,
    /// 文字列の外の、字下げと行末の空白に意味がないもの。
    Code(Language),
    /// 空白を変えてはならないか、分からないもの。
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Script,
    Style,
    Php,
}

/// 値が JavaScript の、Alpine の属性。`x-ref`・`x-transition:enter` などの値は、ただの文字列。
const ALPINE: [&str; 17] = [
    "anchor",
    "bind",
    "data",
    "effect",
    "for",
    "html",
    "id",
    "if",
    "init",
    "intersect",
    "model",
    "modelable",
    "on",
    "resize",
    "show",
    "text",
    "trap",
];

/// `tag` の属性 `name` の、`value` の種類。
pub fn kind(tag: &Tag, name: &str, value: &Value) -> Kind {
    if name.eq_ignore_ascii_case("class") {
        // PHP は `?>` のすぐ後の改行を取り除く。そこを空白にすると、つながっていた名前が分かれる。
        return if is_glued(&value.parts) {
            Kind::Text
        } else {
            Kind::Names
        };
    }
    if name.eq_ignore_ascii_case("style") {
        return Kind::Code(Language::Style);
    }
    // コンポーネントの `:name` は PHP の式で、`::name` は `:name` として出力される。
    let is_component = tag.name.starts_with("x-") || tag.name.contains(':');
    if is_component && name.starts_with(':') && !name.starts_with("::") {
        return Kind::Code(Language::Php);
    }
    let is_script = name.starts_with([':', '@', '#'])
        || name.starts_with("v-")
        || name.starts_with("x-mask:dynamic")
        || name.strip_prefix("x-").is_some_and(|name| {
            let name = &name[..name.find([':', '.']).unwrap_or(name.len())];
            ALPINE.contains(&name)
        });
    if is_script {
        Kind::Code(Language::Script)
    } else {
        Kind::Text
    }
}

/// PHP が取り除く改行の後に、空白がない所があるか。
fn is_glued(parts: &[Part]) -> bool {
    let mut before = false;
    parts.iter().any(|part| {
        let Part::Text(text) = part else {
            before = ends_island(part);
            return false;
        };
        let mut lines = text.split('\n');
        let mut line = lines.next().unwrap_or_default();
        let mut is_first = true;
        for next in lines {
            let is_eaten = if is_first && line.is_empty() {
                before
            } else {
                ends_directive(line)
            };
            if is_eaten && !next.is_empty() && !next.starts_with([' ', '\t', '\r']) {
                return true;
            }
            (line, is_first) = (next, false);
        }
        false
    })
}

/// 出力される PHP の `?>` で終わるか。
pub fn ends_island(part: &Part) -> bool {
    match part {
        Part::Echo(echo) => echo.close == "?>",
        Part::Directive(_) => true,
        Part::Other(text) => text.ends_with("?>"),
        Part::Text(_) => false,
    }
}

/// `@endif` などの、引数のないディレクティブで終わるか。
pub fn ends_directive(text: &str) -> bool {
    let is_word = |next: char| next.is_ascii_alphanumeric() || next == '_';
    let before = text.trim_end_matches(is_word);
    before.len() < text.len() && before.ends_with('@')
}
