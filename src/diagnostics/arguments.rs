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

/// 引数のそれぞれと、受け取る宣言。展開（`...$list`）からは、位置が分からないので含まない。
pub(super) fn pairs<'a>(
    received: &Received<'a>,
) -> impl Iterator<Item = (&'a Argument<'a>, Option<&'a Parameter>)> {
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
        Some((argument, parameter.or(variadic)))
    })
}

fn is_required(parameter: &Parameter) -> bool {
    parameter.default.is_none() && !parameter.variadic
}

/// 呼び出しが、必ずこの宣言に届くか。
///
/// 子クラスは、引数を省けるようにも、ほかの型を受け取るようにも変えられる。
pub(super) fn is_certain(index: &Index, called: &Symbol, is_exact: bool) -> bool {
    match called {
        Symbol::Function(name) => index.functions(name).count() == 1,
        Symbol::Method { class, name } => {
            let overrides = |class: &Class| {
                let mut methods = class.methods.iter();
                methods.any(|method| method.name.eq_ignore_ascii_case(name))
            };
            index.classes(class).count() == 1
                && (is_exact
                    || !index
                        .descendants(class)
                        .iter()
                        .any(|(_, class)| overrides(class)))
        }
        _ => false,
    }
}

/// PHP の標準の関数かメソッドか。
pub(super) fn is_builtin(index: &Index, called: &Symbol) -> bool {
    match called {
        Symbol::Function(name) => index.functions(name).any(|(path, _)| path.is_none()),
        Symbol::Method { class, .. } => index.classes(class).any(|(path, _)| path.is_none()),
        _ => false,
    }
}
