// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Bridge/TolerantParser/WorseReflection/WorseSignatureHelper.php @ 8244fb37

//! 書きかけの呼び出しと、その引数。

use super::frame::Frame;
use super::view::Marked;
use super::{Item, ItemKind, starts_with, written};
use crate::index::{Function, Index, Parameter};
use crate::infer::Symbol;

/// 呼び出しの案内。
#[derive(Debug, PartialEq, Eq)]
pub struct Signature {
    /// 呼ぶ関数かメソッド（`new` と属性では、コンストラクター）。
    pub symbol: Symbol,
    /// 位置にある引数の番号。引数の数を超えることもある。
    pub active: usize,
}

/// `offset` を囲む、いちばん内側の呼び出し。呼ぶものが分からなければ `None`。
#[must_use]
pub fn signature(index: &Index, source: &str, offset: usize) -> Option<Signature> {
    let marked = Marked::new(source, offset)?;
    let frames = marked.place().frames;
    let (arguments, _) = frames.call()?;
    let symbol = marked.callee(index, &frames, arguments.start)?;
    let parameters = &function(index, &symbol)?.parameters;
    let active = active(arguments, parameters);
    Some(Signature { symbol, active })
}

fn active(arguments: &Frame, parameters: &[Parameter]) -> usize {
    let named = arguments
        .argument_name()
        .and_then(|name| parameters.iter().position(|p| p.name.as_bytes() == name));
    let last = parameters.len().saturating_sub(1);
    match (named, parameters.last()) {
        (Some(named), _) => named,
        // 残りは、すべて可変長の引数に入る。
        (None, Some(parameter)) if parameter.variadic => arguments.items.min(last),
        (None, _) => arguments.items,
    }
}

fn function<'a>(index: &'a Index, symbol: &Symbol) -> Option<&'a Function> {
    match symbol {
        Symbol::Function(name) => index.function(name),
        Symbol::Method { class, name } => Some(index.method(class, name)?.member),
        _ => None,
    }
}

/// `callee` に渡す引数の、名前の候補。
pub fn named_arguments(index: &Index, callee: &Symbol, prefix: &str) -> Vec<Item> {
    let Some(function) = function(index, callee) else {
        return Vec::new();
    };
    let parameters = function.parameters.iter();
    parameters
        .filter(|parameter| !parameter.variadic && starts_with(&parameter.name, prefix))
        .map(|parameter| Item {
            text: format!("{}: ", parameter.name),
            detail: written(&parameter.r#type),
            ..Item::new(&format!("{}:", parameter.name), ItemKind::Argument)
        })
        .collect()
}
