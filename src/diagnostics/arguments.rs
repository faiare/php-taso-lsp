//! 呼び出しに足りない引数。

use mago_syntax::cst::{Argument, NamedArgument};

use crate::index::{Class, Function, Index, Parameter};
use crate::infer::{Received, Symbol};
use crate::names::text;

/// 渡していない、省けない引数。展開（`...$list`）があれば、何を渡すか分からないので `None`。
pub(super) fn missing<'a>(received: &Received<'a>) -> Option<&'a Parameter> {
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
    rest.find(|parameter| {
        is_required(parameter) && !names.iter().any(|name| **name == *parameter.name)
    })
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

/// 宣言にない名前を付けた引数。
pub(super) fn unknown<'a>(received: &Received<'a>) -> Option<&'a NamedArgument<'a>> {
    let mut arguments = received.arguments.iter();
    arguments.find_map(|argument| match argument {
        Argument::Named(argument) => {
            let is_unknown = !takes(received.parameters, &text(argument.name.value));
            is_unknown.then_some(argument)
        }
        Argument::Positional(_) => None,
    })
}

/// `name` という名前を付けて渡せるか。
pub(super) fn takes(parameters: &[Parameter], name: &str) -> bool {
    let mut parameters = parameters.iter();
    parameters.any(|parameter| parameter.variadic || *parameter.name == *name)
}

/// `function` も、引数 `name` を省けないか。
pub(super) fn requires(function: &Function, name: &str) -> bool {
    let mut parameters = function.parameters.iter();
    parameters.any(|parameter| *parameter.name == *name && is_required(parameter))
}

fn is_required(parameter: &Parameter) -> bool {
    parameter.default.is_none() && !parameter.variadic
}

/// 呼び出しが、必ず誤りになるか。
///
/// 子クラスは、引数を省けるようにも、ほかの型を受け取るようにも変えられる。上書きしたメソッドでも誤りになるかは、
/// `refuses` が決める。
pub(super) fn is_certain(
    index: &Index,
    called: &Symbol,
    is_exact: bool,
    refuses: impl Fn(&Class, &Function) -> bool,
) -> bool {
    match called {
        Symbol::Function(name) => index.functions(name).count() == 1,
        Symbol::Method { class, name } => {
            let accepts = |class: &Class| {
                let mut methods = class.methods.iter();
                methods
                    .any(|method| method.name.eq_ignore_ascii_case(name) && !refuses(class, method))
            };
            index.classes(class).count() == 1
                && (is_exact
                    || !index
                        .descendants(class)
                        .iter()
                        .any(|(_, class)| accepts(class)))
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
