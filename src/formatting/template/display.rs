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

/// 画面に出ず、前後の空白がつながる要素。
const HIDDEN: [&str; 11] = [
    "base", "head", "link", "meta", "param", "script", "source", "style", "template", "title",
    "track",
];

/// `<p>` の閉じタグを省ける、次のタグ。
const AFTER_PARAGRAPH: [&str; 38] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "details",
    "dialog",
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
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "search",
    "section",
    "table",
    "td",
    "th",
    "tr",
    "ul",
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

/// `<open>` を閉じる名前。小文字で返す。`<h{{ $level }}>` は、`</h>` でも閉じるとみなす。
pub fn closing_names(open: &str) -> Vec<String> {
    let mut names = vec![open.to_ascii_lowercase()];
    let fixed = fixed(open);
    if !fixed.is_empty() && fixed != open {
        names.push(fixed.to_ascii_lowercase());
    }
    if open.starts_with("x-slot:") {
        names.push("x-slot".to_owned());
    }
    names
}

pub fn is_slot(name: &str) -> bool {
    name == "x-slot" || name.starts_with("x-slot:")
}

/// `open` の閉じタグを、親の終わりの前で省けるか。
pub fn omits_close(open: &str) -> bool {
    let names = [
        "dd", "dt", "li", "optgroup", "option", "p", "tbody", "td", "tfoot", "th", "thead", "tr",
    ];
    is_in(&names, open)
}

/// `open` の閉じタグを、`<next>` の前で省けるか。
pub fn is_ended_by(open: &str, next: &str) -> bool {
    let after: &[&str] = match fixed(open).to_ascii_lowercase().as_str() {
        "li" => &["li"],
        "dt" | "dd" => &["dt", "dd"],
        "option" => &["option", "optgroup"],
        "optgroup" => &["optgroup"],
        "td" | "th" => &["td", "th", "tr", "thead", "tbody", "tfoot"],
        "tr" => &["tr", "thead", "tbody", "tfoot"],
        "thead" | "tbody" | "tfoot" => &["thead", "tbody", "tfoot"],
        "p" => &AFTER_PARAGRAPH,
        _ => &[],
    };
    is_in(after, next)
}

fn is_in(names: &[&str], name: &str) -> bool {
    let name = fixed(name);
    names.iter().any(|known| known.eq_ignore_ascii_case(name))
}

/// HTML の要素の名前か。よく使うものだけを見る。
pub fn is_known(name: &str) -> bool {
    let inline = [
        "a", "b", "code", "em", "i", "iframe", "input", "img", "br", "label", "small", "span",
        "strong", "svg", "textarea",
    ];
    is_in(&BLOCK, name) || is_in(&INLINE_BLOCK, name) || is_in(&inline, name)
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

/// 画面に出ず、前後の空白がつながるか。
pub fn is_hidden(name: &str) -> bool {
    is_in(&HIDDEN, name)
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
