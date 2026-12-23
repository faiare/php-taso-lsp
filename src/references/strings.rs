//! 文字列に書かれた名前。
//!
//! 名前として読まれると言えるものだけを参照とする。同じ綴りなだけの文字列（配列のキー・翻訳のキー・
//! ビューの名前など）は、参照にも `maybe` にもしない。

use mago_syntax::cst::{
    Argument, ArrayElement, Expression, FunctionCall, Instantiation, Literal, LiteralString,
};

use super::scan::{Scanner, mentions};
use super::target::{Member, MemberKind, Reach, Target};
use super::variables::string_content;
use crate::names::text;
use crate::parse::TextRange;
use crate::types::Type;

/// クラスと、そのメンバーの名前を受け取る、標準の関数。
const TAKES_MEMBER: [(&str, MemberKind); 2] = [
    ("method_exists", MemberKind::Method),
    ("property_exists", MemberKind::Property),
];
/// クラスと、そのメンバーの名前を受け取る、標準のクラス。
const REFLECTIONS: [(&str, MemberKind); 3] = [
    ("ReflectionMethod", MemberKind::Method),
    ("ReflectionProperty", MemberKind::Property),
    ("ReflectionClassConstant", MemberKind::Constant),
];

impl Scanner<'_> {
    /// 推論とフレームワークの規則が、メンバーの名前と答えた文字列。
    pub fn known_strings(&mut self) {
        let Target::Member(member) = self.target else {
            return;
        };
        if self.strings.is_empty() {
            return;
        }
        for (range, symbol) in &self.answers.symbols {
            if self.is_whole_name(member, *range) {
                self.hits.maybe.retain(|maybe| maybe != range);
                if member.is(symbol) {
                    self.hits.references.push(*range);
                }
            }
        }
        for (range, mention) in &self.answers.mentions {
            let fits = |symbol| self.framework.fits(mention.role, &symbol);
            let reaches = |class: &str| {
                // `Model` の `__call` は、名前を文字列で渡すものに関わらない。
                member.reach(self.index, class, MemberKind::Property) != Reach::Not
                    || member.reach(self.index, class, member.kind) == Reach::Certain
            };
            if self.is_whole_name(member, *range)
                && member.symbols().any(fits)
                && mention.class.as_deref().is_none_or(reaches)
                && !self.answers.symbols.contains_key(range)
            {
                self.hits.maybe.push(*range);
            }
        }
    }

    /// `range` が、文字列の中の、探す名前か。
    fn is_whole_name(&self, member: &Member, range: TextRange) -> bool {
        let after = self.strings.partition_point(|s| s.start <= range.start);
        let Some(string) = after.checked_sub(1).map(|at| self.strings[at]) else {
            return false;
        };
        range.end <= string.end
            && self
                .source
                .get(range.start as usize..range.end as usize)
                .is_some_and(|written| member.kind.same_name(&member.name, &text(written)))
    }

    /// 完全な名前（`'App\Post'`）と、クラスの付いたメンバーの名前（`'Foo::bar'`・`'Foo@bar'`）。
    pub fn string(&mut self, string: &LiteralString) {
        let Some((content, range)) = string_content(string) else {
            return;
        };
        let value = text(string.value.unwrap_or(content));
        let name = self.target.name();
        if !mentions(value.as_bytes(), name) {
            return;
        }
        self.strings.push(range);
        let split = value.split_once("::").or_else(|| value.split_once('@'));
        let class = split.map_or(&*value, |(class, _)| class);
        let class = class.trim_start_matches('\\');
        let end = match (self.target, split) {
            (Target::Class(full), _)
                if full.eq_ignore_ascii_case(class)
                    // 名前空間のない名前は、ふつうの単語と見分けられない。
                    && (full.contains('\\') || split.is_some()) =>
            {
                let member = split.map_or(0, |(class, _)| value.len() - class.len());
                content.len().checked_sub(member)
            }
            (Target::Function(full) | Target::GlobalConstant(full), None)
                if self.target.is_named(class) && full.contains('\\') =>
            {
                Some(content.len())
            }
            (Target::Member(member), Some((_, written))) => {
                let written = written.trim_start_matches('$');
                let same = member.kind.same_name(&member.name, written);
                (same && member.reach_written(self.index, class) != Reach::Not)
                    .then_some(content.len())
            }
            _ => None,
        };
        if let Some(start) = end.and_then(|end| end.checked_sub(name.len())) {
            let start = range.start as usize + start;
            self.hits.maybe.push(TextRange::at(start, name.len()));
        }
    }

    /// `[Foo::class, 'bar']` と `[$foo, 'bar']`。
    pub fn callable(&mut self, elements: &[ArrayElement]) {
        if let [ArrayElement::Value(class), ArrayElement::Value(name)] = elements {
            self.member_name(class.value, name.value, MemberKind::Method);
        }
    }

    /// `new ReflectionMethod(Foo::class, 'bar')`。
    pub fn reflected(&mut self, new: &Instantiation) {
        if let Expression::Identifier(name) = new.class
            && let Some(list) = &new.argument_list
        {
            let class = self.block.names.class(name);
            let mut kinds = REFLECTIONS.iter();
            if let Some((_, kind)) = kinds.find(|(name, _)| name.eq_ignore_ascii_case(&class)) {
                self.named_member(list.arguments.as_slice(), *kind);
            }
        }
    }

    /// 名前を文字列で受け取る関数の引数。
    pub fn named_in_call(&mut self, call: &FunctionCall) {
        let Expression::Identifier(name) = call.function else {
            return;
        };
        let candidates = self.block.names.function(name);
        let called = candidates.iter().find_map(|name| self.index.function(name));
        let Some(called) = called else {
            return;
        };
        let arguments = call.argument_list.arguments.as_slice();
        let mut kinds = TAKES_MEMBER.iter();
        if let Some((_, kind)) = kinds.find(|(name, _)| *name == &*called.name) {
            self.named_member(arguments, *kind);
            return;
        }
        for (at, argument) in arguments.iter().enumerate() {
            let is_name = match self.target {
                Target::Function(_) => {
                    let last = called.parameters.last().filter(|last| last.variadic);
                    let parameter = called.parameters.get(at).or(last);
                    &*called.name == "function_exists"
                        || parameter.is_some_and(|parameter| takes_callable(&parameter.r#type))
                }
                Target::GlobalConstant(_) => ["defined", "constant"].contains(&&*called.name),
                // `define` の文字列は宣言。
                Target::Class(_) => [
                    "class_exists",
                    "interface_exists",
                    "enum_exists",
                    "is_a",
                    "is_subclass_of",
                ]
                .contains(&&*called.name),
                _ => false,
            };
            if is_name
                && let Expression::Literal(Literal::String(string)) = argument.value()
                && let Some((content, range)) = string_content(string)
                && let written = text(string.value.unwrap_or(content))
                && let written = written.trim_start_matches('\\')
                // 名前空間の付いたものは、どこに書いても `string` が答える。
                && !written.contains('\\')
                && self.target.is_named(written)
            {
                self.hits.maybe.push(range.last(written.len()));
            }
        }
    }

    fn named_member(&mut self, arguments: &[Argument], kind: MemberKind) {
        if let [class, name, ..] = arguments {
            self.member_name(class.value(), name.value(), kind);
        }
    }

    /// `class` のメンバーの名前 `name`。
    fn member_name(&mut self, class: &Expression, name: &Expression, kind: MemberKind) {
        let Target::Member(member) = self.target else {
            return;
        };
        let Expression::Literal(Literal::String(string)) = name else {
            return;
        };
        let Some((content, range)) = string_content(string) else {
            return;
        };
        if member.kind != kind || !kind.same_name(&member.name, &text(content)) {
            return;
        }
        let reach = match class {
            // `['draft', 'published']` は、値を並べただけのもの。
            Expression::Literal(Literal::String(class)) => {
                let class = text(class.value.unwrap_or_default());
                member.reach_written(self.index, class.trim_start_matches('\\'))
            }
            Expression::Literal(_) | Expression::Array(_) | Expression::LegacyArray(_) => {
                Reach::Not
            }
            class => self.reach_type(member, TextRange::of(class), kind),
        };
        self.found(range, reach.at_most_maybe());
    }
}

fn takes_callable(r#type: &Type) -> bool {
    match r#type {
        Type::Callable | Type::TypedCallable { .. } => true,
        Type::Nullable(inner) => takes_callable(inner),
        Type::Union(types) => types.iter().any(takes_callable),
        _ => false,
    }
}
