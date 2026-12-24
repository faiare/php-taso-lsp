//! 要素の種類。CSS の `display` の初期値と、HTML の仕様による。

/// 閉じタグのない要素。
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// 中身を文字のまま残す要素。
const RAW: [&str; 4] = ["pre", "script", "style", "textarea"];

/// 前後の空白が、表示に影響しない要素。
const BLOCK: [&str; 67] = [
    "address",
    "article",
    "aside",
    "base",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "link",
    "listing",
    "main",
    "menu",
    "meta",
    "nav",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "plaintext",
    "pre",
    "script",
    "search",
    "section",
    "source",
    "style",
    "summary",
    "table",
    "tbody",
    "td",
    "template",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
    "xmp",
    "noframes",
];

/// 中の端の空白だけが、表示に影響しない要素。
const INLINE_BLOCK: [&str; 7] = [
    "audio", "button", "meter", "object", "progress", "select", "video",
];

/// 子を、いつも 1 つずつの行にする要素。
const LISTS: [&str; 12] = [
    "body", "colgroup", "head", "html", "ol", "select", "table", "tbody", "tfoot", "thead", "tr",
    "ul",
];

/// タグの名前のうち、続けて書いた式を除いた部分。
pub fn fixed(name: &str) -> &str {
    &name[..name.find(['{', '<']).unwrap_or(name.len())]
}

/// `<open>` が `</close>` で閉じるか。
pub fn is_closed_by(open: &str, close: &str) -> bool {
    let is_slot = close == "x-slot" && open.starts_with("x-slot:");
    let is_fixed = !close.is_empty() && fixed(open).eq_ignore_ascii_case(close);
    is_slot || is_fixed || open.eq_ignore_ascii_case(close)
}

pub fn is_slot(name: &str) -> bool {
    name == "x-slot" || name.starts_with("x-slot:")
}

fn is_in(names: &[&str], name: &str) -> bool {
    let name = fixed(name);
    names.iter().any(|known| known.eq_ignore_ascii_case(name))
}

pub fn is_void(name: &str) -> bool {
    is_in(&VOID, name)
}

pub fn is_raw(name: &str) -> bool {
    is_in(&RAW, name)
}

/// 空白を 1 つも変えてはならない要素か。
pub fn is_preformatted(name: &str) -> bool {
    is_in(&["pre", "textarea"], name)
}

/// 前後に空白を足したり、除いたりできるか。
pub fn is_block(name: &str) -> bool {
    is_in(&BLOCK, name) || is_slot(name)
}

/// 中の両端に空白を足したり、除いたりできるか。
pub fn trims_inside(name: &str) -> bool {
    is_block(name) || is_in(&INLINE_BLOCK, name)
}

/// 子を、いつも 1 つずつの行にするか。
pub fn breaks_children(name: &str) -> bool {
    is_in(&LISTS, name)
}

/// 中身を 1 段深くするか。
pub fn indents_children(name: &str) -> bool {
    !is_in(&["html"], name)
}
