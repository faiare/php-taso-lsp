//! 宣言に書かれた型。

use mago_syntax::cst::Hint;

use crate::names::NameScope;
use crate::types::Type;

/// `self` と `static` は、使われる場所で決まるので、そのまま残す（[`Type::bind`]）。
#[must_use]
pub fn hint_type(hint: &Hint, names: &NameScope) -> Type {
    let of = |hint: &Hint| hint_type(hint, names);
    match hint {
        Hint::Identifier(name) => Type::class(&names.class(name)),
        Hint::Parenthesized(inner) => of(inner.hint),
        Hint::Nullable(inner) => Type::Nullable(Box::new(of(inner.hint))),
        Hint::Union(_) => {
            // 右の 2 つを先にまとめると、`null` の順が変わる。
            let mut types = Vec::new();
            let mut rest = hint;
            while let Hint::Union(union) = rest {
                types.push(of(union.left));
                rest = union.right;
            }
            types.push(of(rest));
            Type::union(types).reduce()
        }
        Hint::Intersection(hint) => Type::intersection([of(hint.left), of(hint.right)]).reduce(),
        Hint::Null(_) => Type::Null,
        Hint::True(_) => Type::BoolLiteral(true),
        Hint::False(_) => Type::BoolLiteral(false),
        Hint::Array(_) => Type::array_of(Type::Missing),
        Hint::Callable(_) => Type::Callable,
        Hint::Self_(_) => Type::SelfClass,
        Hint::Static(_) => Type::Static,
        Hint::Parent(_) => Type::Missing,
        Hint::Void(_) => Type::Void,
        Hint::Never(_) => Type::Never,
        Hint::Float(_) => Type::Float,
        Hint::Bool(_) => Type::Bool,
        Hint::Integer(_) => Type::Int,
        Hint::String(_) => Type::String,
        Hint::Object(_) => Type::Object,
        Hint::Mixed(_) => Type::Mixed,
        Hint::Iterable(_) => Type::Iterable,
    }
}
