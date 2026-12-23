//! 位置に合うキーワード。

use mago_syntax::token::{Token, TokenKind as T};

use super::frame::{Around, Frames};
use super::place::{is_complete_control, is_modifier};

/// クラスの中で使えるクラスの名前。
const OWN: [&str; 2] = ["self", "parent"];

pub const MAGIC_METHODS: [&str; 17] = [
    "__construct",
    "__call",
    "__callStatic",
    "__clone",
    "__debugInfo",
    "__destruct",
    "__get",
    "__invoke",
    "__isset",
    "__serialize",
    "__set",
    "__set_state",
    "__sleep",
    "__toString",
    "__unserialize",
    "__unset",
    "__wakeup",
];

/// 型。`returned` は、戻り値の型か。
pub fn types(frames: &Frames, returned: bool) -> Vec<&'static str> {
    let mut found = vec![
        "array", "bool", "callable", "false", "float", "int", "iterable", "mixed", "null",
        "object", "string", "true",
    ];
    if returned {
        found.extend(["never", "void"]);
    }
    if frames.enclosing_class().is_some() {
        found.extend(OWN);
        if returned {
            found.push("static");
        }
    }
    found
}

/// `instanceof` の後に書けるもの。
pub fn class_names(frames: &Frames) -> Vec<&'static str> {
    match frames.enclosing_class() {
        Some(_) => vec!["self", "parent", "static"],
        None => Vec::new(),
    }
}

/// `new` の後に書けるもの。
pub fn instantiated(frames: &Frames) -> Vec<&'static str> {
    let mut found = class_names(frames);
    found.push("class");
    found
}

/// コンストラクターの引数に付ける修飾子のうち、まだ書いていないもの。
pub fn promotions(head: &[Token]) -> Vec<&'static str> {
    unused(head, &["public", "protected", "private", "readonly"])
}

pub fn class_modifiers(head: &[Token]) -> Vec<&'static str> {
    let mut found = unused(head, &["abstract", "final", "readonly"]);
    found.push("class");
    found
}

/// クラスの本体で、メンバーを始めるもの。`head` は、書いてある修飾子。
pub fn members(head: &[Token], class: T) -> Vec<&'static str> {
    let modifiers = [
        "public",
        "protected",
        "private",
        "static",
        "abstract",
        "final",
        "readonly",
    ];
    let mut found = unused(head, &modifiers);
    found.extend(["function", "const"]);
    if head.is_empty() {
        found.push("use");
        if class == T::Enum {
            found.push("case");
        }
    }
    found
}

/// `head` にない修飾子。見える範囲は 1 つしか書けない。
fn unused(head: &[Token], modifiers: &[&'static str]) -> Vec<&'static str> {
    let is_visibility = |name: &str| ["public", "protected", "private"].contains(&name);
    let written = |name: &str| {
        let mut head = head.iter().filter(|token| is_modifier(token.kind));
        head.any(|token| token.value.eq_ignore_ascii_case(name.as_bytes()))
    };
    let has_visibility = modifiers
        .iter()
        .any(|name| is_visibility(name) && written(name));
    let modifiers = modifiers.iter().copied();
    modifiers
        .filter(|name| !written(name) && !(has_visibility && is_visibility(name)))
        .collect()
}

/// 値を始めるもの。
pub fn values(frames: &Frames) -> Vec<&'static str> {
    let mut found = vec![
        "array",
        "clone",
        "empty",
        "exit",
        "false",
        "fn",
        "function",
        "include",
        "include_once",
        "isset",
        "list",
        "match",
        "new",
        "null",
        "print",
        "require",
        "require_once",
        "static",
        "throw",
        "true",
        "__DIR__",
        "__FILE__",
        "__LINE__",
        "__NAMESPACE__",
    ];
    if in_function(frames) {
        found.extend(["yield", "__FUNCTION__", "__METHOD__"]);
    }
    if frames.enclosing_class().is_some() {
        found.extend(OWN);
        found.push("__CLASS__");
    }
    found
}

/// 文を始めるもの。
pub fn statements(frames: &Frames) -> Vec<&'static str> {
    let mut found = values(frames);
    found.extend([
        "abstract",
        "class",
        "declare",
        "do",
        "echo",
        "enum",
        "final",
        "for",
        "foreach",
        "global",
        "goto",
        "if",
        "interface",
        "readonly",
        "return",
        "switch",
        "trait",
        "try",
        "unset",
        "while",
    ]);
    let frame = frames.last();
    if !in_function(frames) {
        found.extend(["const", "namespace", "use"]);
    }
    let (mut in_loop, mut in_switch) = (false, false);
    for frame in frames.inner_first() {
        let Around::Block(opener) = frame.around else {
            break;
        };
        // `foreach (...)` のすぐ後は、まだ見出しとして残っている。
        let header = frame
            .head
            .first()
            .filter(|_| is_complete_control(&frame.head));
        let kinds = frame.open.iter().copied().chain(opener);
        for kind in kinds.chain(header.map(|token| token.kind)) {
            in_loop |= matches!(kind, T::For | T::Foreach | T::While | T::Do);
            in_switch |= kind == T::Switch;
        }
        if opener == Some(T::Function) {
            break;
        }
    }
    if in_loop || in_switch {
        found.extend(["break", "continue"]);
    }
    let opened = frame.open.last().copied();
    let closest = match frame.around {
        Around::Block(opener) => opened.or(opener),
        _ => None,
    };
    if closest == Some(T::Switch) {
        found.extend(["case", "default"]);
    }
    match opened {
        Some(T::If) => found.extend(["else", "elseif", "endif"]),
        Some(T::While) => found.push("endwhile"),
        Some(T::For) => found.push("endfor"),
        Some(T::Foreach) => found.push("endforeach"),
        Some(T::Switch) => found.push("endswitch"),
        Some(T::Declare) => found.push("enddeclare"),
        _ => {}
    }
    match frame.closed {
        Some(T::If | T::ElseIf) if opened != Some(T::If) => found.extend(["else", "elseif"]),
        Some(T::Try | T::Catch) => found.extend(["catch", "finally"]),
        _ => {}
    }
    found
}

fn in_function(frames: &Frames) -> bool {
    let mut frames = frames.inner_first();
    frames.any(|frame| frame.around == Around::Block(Some(T::Function)))
}
