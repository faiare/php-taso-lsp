//! 呼び出しに足りない引数。

use mago_syntax::cst::Argument;

use crate::index::{Class, Index, Parameter};
use crate::infer::{Received, Symbol};
use crate::names::text;

/// 渡していない、省けない引数の名前。展開（`...$list`）があれば、何を渡すか分からないので `None`。
pub(super) fn missing(received: &Received) -> Option<String> {
    let arguments = received.arguments.iter();
    let mut names = Vec::new();
    let mut count = 0;
    for argument in arguments {
        match argument {
            Argument::Positional(argument) if argument.ellipsis.is_some() => return None,
            Argument::Positional(_) => count += 1,
            Argument::Named(argument) => names.push(text(argument.name.value)),
        }
    }
    let mut rest = received.parameters.iter().skip(count);
    let missing = rest.find(|parameter| {
        is_required(parameter) && !names.iter().any(|name| **name == *parameter.name)
    })?;
    Some(missing.name.to_string())
}

/// 引数のそれぞれと、参照で渡すか。展開（`...$list`）からは、位置が分からないので含まない。
pub(super) fn passed<'a>(
    received: &Received<'a>,
) -> impl Iterator<Item = (&'a Argument<'a>, bool)> {
    let parameters = received.parameters;
    let variadic = parameters.last().filter(|last| last.variadic);
    let arguments = received.arguments.iter().enumerate();
    arguments.map_while(move |(at, argument)| {
        let parameter = match argument {
            Argument::Positional(argument) if argument.ellipsis.is_some() => return None,
            Argument::Positional(_) => parameters.get(at),
            Argument::Named(argument) => {
                let name = text(argument.name.value);
                parameters.iter().find(|p| *p.name == *name)
            }
        };
        let parameter = parameter.or(variadic);
        Some((argument, parameter.is_some_and(|p| p.by_reference)))
    })
}

fn is_required(parameter: &Parameter) -> bool {
    parameter.default.is_none() && !parameter.variadic
}

/// 呼び出しが、必ずこの宣言に届くか。
///
/// 標準の宣言は、省ける引数を省けないと書いているものがあるので、届くとしない。
pub(super) fn is_certain(index: &Index, called: &Symbol, is_exact: bool) -> bool {
    match called {
        Symbol::Function(name) => {
            let mut declared = index.functions(name);
            declared.next().is_some_and(|(path, _)| path.is_some()) && declared.next().is_none()
        }
        Symbol::Method { class, name } => {
            let mut declared = index.classes(class);
            let is_own = declared.next().is_some_and(|(path, _)| path.is_some());
            let overrides = |class: &Class| {
                let mut methods = class.methods.iter();
                methods.any(|method| method.name.eq_ignore_ascii_case(name))
            };
            is_own
                && declared.next().is_none()
                // 子クラスは、引数を省けるように変えられる。
                && (is_exact || !index.descendants(class).iter().any(|(_, class)| overrides(class)))
        }
        _ => false,
    }
}
