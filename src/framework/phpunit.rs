//! PHPUnit の規則。

use mago_syntax::cst::{
    Access, ClassLikeConstantSelector, ClassLikeMember, Expression, Literal, PartialArgument,
};

use crate::index::Index;
use crate::infer::Symbol;
use crate::names::{NameScope, text};
use crate::parse::TextRange;

const ATTRIBUTES: &str = "PHPUnit\\Framework\\Attributes\\";

/// テストのメソッドに付け、同じクラスのメソッドの名前を渡す属性。
const TAKES_METHOD: [&str; 4] = [
    "DataProvider",
    "Depends",
    "DependsUsingDeepClone",
    "DependsUsingShallowClone",
];
/// クラスと、そのメソッドの名前を渡す属性。
const TAKES_CLASS_AND_METHOD: [&str; 4] = [
    "DataProviderExternal",
    "DependsExternal",
    "DependsExternalUsingDeepClone",
    "DependsExternalUsingShallowClone",
];

/// `#[DataProvider('cases')]` など。
pub(super) fn names_in_class(
    index: &Index,
    class: &str,
    members: &[ClassLikeMember],
    names: &NameScope,
    found: &mut Vec<(TextRange, Symbol)>,
) {
    let methods = members.iter().filter_map(|member| match member {
        ClassLikeMember::Method(method) => Some(method),
        _ => None,
    });
    let lists = methods.flat_map(|method| method.attribute_lists.iter());
    for attribute in lists.flat_map(|list| list.attributes.iter()) {
        let name = names.class(&attribute.name);
        let Some(short) = name.strip_prefix(ATTRIBUTES) else {
            continue;
        };
        let list = attribute.argument_list.iter();
        let mut arguments = list
            .flat_map(|list| list.arguments.iter())
            .filter_map(PartialArgument::value);
        let method = if TAKES_METHOD.contains(&short) {
            arguments.next().map(|method| (class.to_owned(), method))
        } else if TAKES_CLASS_AND_METHOD.contains(&short) {
            let class = arguments.next().and_then(|class| written(class, names));
            class.zip(arguments.next())
        } else {
            None
        };
        if let Some((class, method)) = method
            && let Expression::Literal(Literal::String(string)) = method
            && let Some(value) = string.value
            && let Some(method) = index.method(&class, &text(value)).filter(|m| m.is_declared)
        {
            let mut range = TextRange::of(string);
            range.end -= 1;
            let symbol = Symbol::Method {
                class: method.owner.name.clone(),
                name: method.member.name.clone(),
            };
            found.push((range.last(value.len()), symbol));
        }
    }
}

/// `Foo::class`。
fn written(class: &Expression, names: &NameScope) -> Option<String> {
    match class {
        Expression::Access(Access::ClassConstant(access)) => {
            match (access.class, &access.constant) {
                (Expression::Identifier(class), ClassLikeConstantSelector::Identifier(name))
                    if name.value.eq_ignore_ascii_case(b"class") =>
                {
                    Some(names.class(class))
                }
                _ => None,
            }
        }
        _ => None,
    }
}
