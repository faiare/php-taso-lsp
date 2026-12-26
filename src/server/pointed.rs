//! 尋ねられた位置にある名前と、その指すもの。

use std::sync::Arc;

use mago_syntax::cst::{Expression, Hint, Node, Program};

use crate::framework::Framework;
use crate::index::{FileSummary, Index, summarize};
use crate::infer::{KeyKind, Observer, Role, Symbol, analyze};
use crate::keys::{Sought, Written};
use crate::parse::TextRange;
use crate::references::{Scopes, constant_name, documented};
use crate::types::Type;

/// 1 つの名前について分かったこと。
pub struct Pointed {
    /// 書かれた全体（名前空間と `$` を含む）。
    pub name: TextRange,
    /// 指すものが分からなければ `None`。
    pub symbol: Option<Symbol>,
    /// `symbol` が分からないとき、`@method` か `@property` で書いたもの。参照と改名には使わない。
    pub documented: Option<Symbol>,
    /// 列の名前なら、その値を持つモデルと、値の型。文字列に書いた列では、`symbol` がアクセサーでも入れる。
    pub column: Option<(Arc<str>, Type)>,
    /// この名前で終わる、いちばん短い式（`$a` や `A::B`）と、その型。
    pub expression: Option<TextRange>,
    pub r#type: Type,
}

/// 尋ねられた位置にあるもの。
pub struct Spot {
    pub pointed: Option<Pointed>,
    /// 設定やビューの名前。
    pub key: Option<Written>,
}

impl Spot {
    /// `offset` にあるもの。名前の直後も含める。推論は 1 回だけ動かす。
    pub fn at(program: &Program, index: &Index, offset: u32) -> Self {
        let mut key = Sought {
            offset,
            found: None,
        };
        let pointed = Pointed::at(program, index, &mut key);
        Self {
            pointed,
            key: key.found,
        }
    }
}

impl Pointed {
    /// `key` の位置にある名前。空白・文章・ただの文字列の中では `None`。同じ推論で `key` も探す。
    fn at(program: &Program, index: &Index, key: &mut Sought) -> Option<Self> {
        let offset = key.offset;
        let Some(name) = name_at(program, offset) else {
            return Self::in_docblock(program, index, offset)
                .or_else(|| Self::in_define(program, offset))
                .or_else(|| Self::in_string(program, index, key));
        };
        let mut pointed = Self::new(name, None);
        analyze(
            program,
            index,
            &mut Named {
                pointed: &mut pointed,
                key,
            },
        );
        if pointed.symbol.is_none() && pointed.documented.is_none() {
            // 宣言している名前そのもの。
            pointed.symbol = declarations(&summarize(program))
                .into_iter()
                .find_map(|(range, symbol)| (range == name).then_some(symbol));
        }
        Some(pointed)
    }

    fn new(name: TextRange, symbol: Option<Symbol>) -> Self {
        Self {
            name,
            symbol,
            documented: None,
            column: None,
            expression: None,
            r#type: Type::Missing,
        }
    }

    fn in_docblock(program: &Program, index: &Index, offset: u32) -> Option<Self> {
        let contains = |range: TextRange| range.start <= offset && offset <= range.end;
        let names = documented(program, |docblock| contains(TextRange::of(docblock)));
        let mut here = names.iter().filter(|name| contains(name.written));
        // 文章としても読めるものは、タグとして読んだ方を先に返してくる。
        let name = here.next()?;
        Some(Self::new(name.written, name.symbol(index)))
    }

    /// `define('NAME', 値)` の文字列。
    fn in_define(program: &Program, offset: u32) -> Option<Self> {
        let summary = summarize(program);
        let mut constants = summary.constants.iter();
        let here = |range: TextRange| range.start <= offset && offset <= range.end;
        let constant = constants.find(|constant| here(constant.range))?;
        Some(Self::new(
            constant_name(constant),
            Some(Symbol::GlobalConstant(constant.name.clone())),
        ))
    }

    /// `with('author.posts')` のように、推論が指すものを決めた文字列の中の名前と、`where('title')` のような列。
    fn in_string(program: &Program, index: &Index, key: &mut Sought) -> Option<Self> {
        let mut here = Here {
            key,
            found: None,
            column: None,
        };
        analyze(program, index, &mut here);
        if let Some((name, symbol)) = here.found {
            return Some(Self::new(name, Some(symbol)));
        }
        let (name, model) = here.column?;
        let written = program
            .source_text
            .get(name.start as usize..name.end as usize)?;
        let written = str::from_utf8(written).ok()?;
        let (column, documented) = Framework::of(index).written_column(&model, written)?;
        Some(Self {
            documented,
            column: Some((model, column.r#type)),
            ..Self::new(name, column.symbol)
        })
    }

    /// 参照を探す記号。[`Self::symbol`] に、推論が評価しない場所の変数を加えたもの。列は、参照として探さない。
    pub fn searched(&self, program: &Program) -> Option<Symbol> {
        if self.column.is_some() {
            return None;
        }
        self.symbol.clone().or_else(|| {
            let variable = Scopes::of(program).at(self.name)?;
            Some(Symbol::Variable(*variable.ranges.first()?))
        })
    }
}

/// 名前 `pointed` について分かったことと、同じ位置の `key`。
struct Named<'a> {
    pointed: &'a mut Pointed,
    key: &'a mut Sought,
}

impl Observer for Named<'_> {
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        let ends_here =
            range.end == self.pointed.name.end && range.start <= self.pointed.name.start;
        if ends_here
            && self
                .pointed
                .expression
                .is_none_or(|known| range.start >= known.start)
        {
            self.pointed.expression = Some(range);
            self.pointed.r#type = r#type.clone();
        }
    }

    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        // `App\Models\Post` の指すものは、最後の `Post` の範囲で知らせてくる。
        if range.end == self.pointed.name.end && range.start >= self.pointed.name.start {
            self.pointed.symbol = symbol.cloned();
            self.pointed.documented = None;
            self.pointed.column = None;
        }
    }

    fn documented(&mut self, range: TextRange, symbol: &Symbol) {
        if range.end == self.pointed.name.end && range.start >= self.pointed.name.start {
            self.pointed.documented = Some(symbol.clone());
        }
    }

    fn column(&mut self, range: TextRange, model: &Arc<str>, r#type: &Type) {
        if range == self.pointed.name {
            self.pointed.column = Some((model.clone(), r#type.clone()));
        }
    }

    fn key(&mut self, range: TextRange, kind: KeyKind, name: &str, is_required: bool) {
        self.key.key(range, kind, name, is_required);
    }
}

/// 推論が知らせてくる、文字列の中の名前。
struct Here<'a> {
    key: &'a mut Sought,
    found: Option<(TextRange, Symbol)>,
    /// 列かもしれない名前と、そのモデル。
    column: Option<(TextRange, Arc<str>)>,
}

impl Here<'_> {
    fn is_in(&self, range: TextRange) -> bool {
        range.start <= self.key.offset && self.key.offset <= range.end
    }
}

impl Observer for Here<'_> {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        if self.is_in(range)
            && let Some(symbol) = symbol
        {
            self.found = Some((range, symbol.clone()));
        }
    }

    fn key(&mut self, range: TextRange, kind: KeyKind, name: &str, is_required: bool) {
        self.key.key(range, kind, name, is_required);
    }

    fn member_name(&mut self, range: TextRange, role: Role, class: &Arc<str>) {
        if self.is_in(range) && matches!(role, Role::Column | Role::Key) {
            self.column = Some((range, class.clone()));
        }
    }
}

/// `offset` にある名前。名前の直後も含める。コメント・空白・文字列の中では `None`。
fn name_at(program: &Program, offset: u32) -> Option<TextRange> {
    let mut before = None;
    find_name(Node::Program(program), offset, &mut before).or(before)
}

/// `offset` を含む名前。すぐ前で終わる名前は `before` に入れる。
fn find_name(node: Node, offset: u32, before: &mut Option<TextRange>) -> Option<TextRange> {
    let mut found = None;
    node.visit_children(|child| {
        let range = TextRange::of(&child);
        if found.is_some() || offset < range.start || range.end < offset {
            return;
        }
        if !is_name(&child) {
            found = find_name(child, offset, before);
        } else if offset < range.end {
            found = Some(range);
        } else if range.start < range.end {
            *before = Some(range);
        }
    });
    found
}

fn is_name(node: &Node) -> bool {
    matches!(
        node,
        Node::Identifier(_)
            | Node::LocalIdentifier(_)
            | Node::DirectVariable(_)
            | Node::Expression(
                Expression::Self_(_) | Expression::Static(_) | Expression::Parent(_)
            )
            | Node::Hint(Hint::Self_(_) | Hint::Static(_) | Hint::Parent(_))
    )
}

/// ファイルの宣言の、名前の範囲と記号。
pub fn declarations(summary: &FileSummary) -> Vec<(TextRange, Symbol)> {
    let mut found = Vec::new();
    for function in &summary.functions {
        found.push((function.range, Symbol::Function(function.name.clone())));
    }
    for constant in &summary.constants {
        let symbol = Symbol::GlobalConstant(constant.name.clone());
        found.push((constant_name(constant), symbol));
    }
    for class in &summary.classes {
        let owner = || class.name.clone();
        found.push((class.range, Symbol::Class(owner())));
        found.extend(class.methods.iter().map(|method| {
            let name = method.name.clone();
            let class = owner();
            (method.range, Symbol::Method { class, name })
        }));
        found.extend(class.properties.iter().map(|property| {
            let name = property.name.clone();
            let class = owner();
            (property.range, Symbol::Property { class, name })
        }));
        found.extend(class.constants.iter().map(|constant| {
            let name = constant.name.clone();
            let class = owner();
            (constant.range, Symbol::Constant { class, name })
        }));
    }
    found
}

/// 実際の宣言のない `@method` と `@property` の、名前の範囲と記号。
pub fn documented_members(summary: &FileSummary) -> Vec<(TextRange, Symbol)> {
    let mut found = Vec::new();
    for class in &summary.classes {
        let Some(docs) = &class.documented else {
            continue;
        };
        let owner = || class.name.clone();
        found.extend(docs.methods.iter().map(|method| {
            let name = method.name.clone();
            let class = owner();
            (method.range, Symbol::Method { class, name })
        }));
        found.extend(docs.properties.iter().map(|property| {
            let name = property.name.clone();
            let class = owner();
            (property.range, Symbol::Property { class, name })
        }));
    }
    found
}

#[cfg(test)]
mod tests {
    use mago_allocator::LocalArena;

    use super::*;
    use crate::parse::parse;

    const SOURCE: &str = r#"<?php
// $comment
# foo
/** @var Foo $doc */
$a = 'text $a' . "in $b {$c->d}";
namespace\foo(/* bar */ $e);
$f = <<<TXT
here $g doc
TXT;
?> html $h
"#;

    /// `marker` の先頭から `after` バイト後ろにある名前。
    fn name(marker: &str, after: usize) -> Option<&'static str> {
        let arena = LocalArena::new();
        let offset = SOURCE.find(marker).unwrap() + after;
        let range = name_at(
            parse(&arena, SOURCE.as_bytes()),
            u32::try_from(offset).unwrap(),
        )?;
        Some(&SOURCE[range.start as usize..range.end as usize])
    }

    #[test]
    fn names_include_their_ends() {
        assert_eq!(name("$a =", 0), Some("$a"));
        assert_eq!(name("$a =", 2), Some("$a"));
        assert_eq!(name("$a =", 3), None);
        assert_eq!(name("namespace\\foo", 11), Some("namespace\\foo"));
        // 前の名前の終わりより、後の名前の始まりを選ぶ。
        assert_eq!(name("$c->d", 4), Some("d"));
        assert_eq!(name("$c->d", 5), Some("d"));
    }

    #[test]
    fn comments_strings_and_html_have_no_names() {
        for marker in ["comment", "foo\n", "Foo", "doc */", "text", "a' .", "in $b"] {
            assert_eq!(name(marker, 1), None, "{marker}");
        }
        for marker in ["bar", "here", "html", "h\n"] {
            assert_eq!(name(marker, 0), None, "{marker}");
        }
    }

    #[test]
    fn variables_in_strings_are_names() {
        assert_eq!(name("$b {", 1), Some("$b"));
        assert_eq!(name("$c->", 0), Some("$c"));
        assert_eq!(name("$g", 0), Some("$g"));
    }
}
