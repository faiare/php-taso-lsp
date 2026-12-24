//! 意味による色分け。
//!
//! 名前だけを答える。文字列・キーワード・`$this`・コメントの文章は、書き方だけで分かるので含まない。名前の
//! 場所は構文木から集め、指すものは 1 回の推論から得る。指すものの分からない名前は除く。

use std::ops::BitOr;

use foldhash::{HashMap, HashSet, HashSetExt};
use mago_syntax::cst::{
    Expression, FunctionLikeParameterList, Identifier, MethodBody, Modifier, Node, Program,
    PropertyItem, Sequence, Variable,
};

use crate::index::{ClassKind, FileSummary, Index, summarize};
use crate::infer::{Observer, Symbol, analyze};
use crate::parse::TextRange;
use crate::references::{Named, braced_name, constant_name, documented};
use crate::types::Type;

/// 色を分ける名前 1 つ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// 変数とプロパティの宣言では `$` を含む。改行は含まない。
    pub range: TextRange,
    pub kind: TokenKind,
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Namespace,
    /// トレイトも含む。
    Class,
    Interface,
    Enum,
    /// `@template` の型引数。
    TypeParameter,
    Function,
    Method,
    /// クラスの定数も含む（`static` と `readonly` を付ける）。
    Property,
    EnumMember,
    Parameter,
    /// クラスの外の定数も含む（`readonly` を付ける）。
    Variable,
}

/// 修飾の集まり。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const DECLARATION: Self = Self(1);
    pub const READONLY: Self = Self(1 << 1);
    pub const STATIC: Self = Self(1 << 2);
    pub const DEPRECATED: Self = Self(1 << 3);
    pub const ABSTRACT: Self = Self(1 << 4);
    /// docblock の中。
    pub const DOCUMENTATION: Self = Self(1 << 5);
    /// PHP の標準の宣言。
    pub const DEFAULT_LIBRARY: Self = Self(1 << 6);

    #[must_use]
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    fn when(self, holds: bool) -> Self {
        if holds { self } else { Self::default() }
    }
}

impl BitOr for Modifiers {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// `program` の名前すべて。ソースの順で、重ならない。
#[must_use]
pub fn tokens(program: &Program, index: &Index) -> Vec<Token> {
    let mut names = Names::default();
    analyze(program, index, &mut names);
    let mut collector = Collector {
        source: program.source_text,
        index,
        names,
        marks: marks(&summarize(program)),
        parameters: HashSet::new(),
        found: Vec::new(),
    };
    Node::Program(program).visit_children(|child| collector.visit(child));
    collector.docblocks(program);
    let mut found = collector.found;
    found.sort_by_key(|token| token.range);
    let mut end = 0;
    found.retain(|token| {
        let is_apart = token.range.start >= end && token.range.start < token.range.end;
        if is_apart {
            end = token.range.end;
        }
        is_apart
    });
    found
}

/// 推論の答え。名前の終わりから引く（名前空間と `$` を含むかは、知らせる所によって違う）。
#[derive(Default)]
struct Names {
    symbols: HashMap<u32, Symbol>,
    /// `@method` と `@property` だけにあるもの。
    documented: HashMap<u32, Symbol>,
}

impl Observer for Names {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        if let Some(symbol) = symbol {
            self.symbols.insert(range.end, symbol.clone());
        }
    }

    fn documented(&mut self, range: TextRange, symbol: &Symbol) {
        self.documented.insert(range.end, symbol.clone());
    }
}

/// 宣言の名前の始まりから、宣言の書き方だけでは決めにくい修飾。
fn marks(summary: &FileSummary) -> HashMap<u32, Modifiers> {
    let deprecated = |holds| Modifiers::DEPRECATED.when(holds);
    let mut found = HashMap::default();
    let mut add = |range: TextRange, modifiers| {
        if modifiers != Modifiers::default() {
            found.insert(range.start, modifiers);
        }
    };
    for function in &summary.functions {
        add(function.range, deprecated(function.deprecated));
    }
    for constant in &summary.constants {
        add(constant_name(constant), deprecated(constant.deprecated));
    }
    for class in &summary.classes {
        add(class.range, deprecated(class.deprecated));
        for method in &class.methods {
            add(method.range, deprecated(method.deprecated));
        }
        for property in &class.properties {
            let readonly = Modifiers::READONLY.when(property.readonly);
            add(property.range, deprecated(property.deprecated) | readonly);
        }
        for constant in &class.constants {
            add(constant.range, deprecated(constant.deprecated));
        }
    }
    found
}

struct Collector<'a> {
    source: &'a [u8],
    index: &'a Index,
    names: Names,
    marks: HashMap<u32, Modifiers>,
    /// いまの場所で、引数を指す変数の名前（`$` を含む）。
    parameters: HashSet<&'a [u8]>,
    found: Vec<Token>,
}

impl<'a> Collector<'a> {
    fn visit(&mut self, node: Node<'a, 'a>) {
        match node {
            Node::Namespace(namespace) => {
                if let Some(name) = &namespace.name {
                    self.namespace(TextRange::of(name));
                }
                return self.visit(Node::NamespaceBody(&namespace.body));
            }
            Node::TypedUseItemList(list) => {
                self.namespace(TextRange::of(&list.namespace));
                let items = list.items.iter();
                return items.for_each(|item| self.visit(Node::UseItem(item)));
            }
            Node::MixedUseItemList(list) => {
                self.namespace(TextRange::of(&list.namespace));
                let items = list.items.iter();
                return items.for_each(|item| self.visit(Node::MaybeTypedUseItem(item)));
            }
            Node::Identifier(name) => return self.identifier(name),
            Node::LocalIdentifier(name) => return self.member(TextRange::of(name)),
            Node::DirectVariable(variable) => {
                return self.variable(variable.name, TextRange::of(variable));
            }
            Node::IndirectVariable(variable) => {
                // 文字列の中の `${name}`。`name` はクラスの名前ではない。
                if let Some(name) = braced_name(variable) {
                    let is_parameter = self.parameters.iter().any(|p| &p[1..] == name.value());
                    let kind = variable_kind(is_parameter);
                    self.add(TextRange::of(name), kind, Modifiers::default());
                    if let Expression::ArrayAccess(access) = variable.expression {
                        self.visit(Node::Expression(access.index));
                    }
                    return;
                }
            }
            Node::StaticPropertyAccess(access) => {
                self.visit(Node::Expression(access.class));
                return match &access.property {
                    Variable::Direct(property) => self.member(TextRange::of(property)),
                    property => self.visit(Node::Variable(property)),
                };
            }
            Node::NamedArgument(argument) => {
                let range = TextRange::of(&argument.name);
                self.add(range, TokenKind::Parameter, Modifiers::default());
                return self.visit(Node::Expression(argument.value));
            }
            Node::NamedPlaceholderArgument(argument) => {
                let range = TextRange::of(&argument.name);
                return self.add(range, TokenKind::Parameter, Modifiers::default());
            }
            // テンプレートの `<x-alert :post="$a">`。属性の名前は、HTML のもの。
            Node::FunctionCall(call) if is_component(call.function) => {
                self.visit(Node::Expression(call.function));
                for argument in &call.argument_list.arguments {
                    self.visit(Node::Expression(argument.value()));
                }
                return;
            }
            Node::Class(class) => {
                let r#abstract = class.modifiers.iter().any(Modifier::is_abstract);
                let modifiers = Modifiers::ABSTRACT.when(r#abstract);
                self.declare(TextRange::of(&class.name), TokenKind::Class, modifiers);
            }
            Node::Interface(class) => {
                let range = TextRange::of(&class.name);
                self.declare(range, TokenKind::Interface, Modifiers::default());
            }
            Node::Trait(class) => {
                let range = TextRange::of(&class.name);
                self.declare(range, TokenKind::Class, Modifiers::default());
            }
            Node::Enum(class) => {
                let range = TextRange::of(&class.name);
                self.declare(range, TokenKind::Enum, Modifiers::default());
            }
            Node::EnumCaseUnitItem(case) => {
                let range = TextRange::of(&case.name);
                self.declare(range, TokenKind::EnumMember, Modifiers::default());
            }
            Node::EnumCaseBackedItem(case) => {
                let range = TextRange::of(&case.name);
                self.declare(range, TokenKind::EnumMember, Modifiers::default());
            }
            Node::ClassLikeConstantItem(constant) => {
                let modifiers = Modifiers::STATIC | Modifiers::READONLY;
                let range = TextRange::of(&constant.name);
                self.declare(range, TokenKind::Property, modifiers);
            }
            Node::ConstantItem(constant) => {
                let range = TextRange::of(&constant.name);
                self.declare(range, TokenKind::Variable, Modifiers::READONLY);
            }
            Node::PlainProperty(property) => {
                let items = property.items.iter();
                items.for_each(|item| self.property(item, &property.modifiers));
            }
            Node::HookedProperty(property) => self.property(&property.item, &property.modifiers),
            Node::PropertyAbstractItem(_) => return,
            Node::PropertyConcreteItem(item) => {
                return self.visit(Node::Expression(item.value));
            }
            Node::Function(function) => {
                let range = TextRange::of(&function.name);
                self.declare(range, TokenKind::Function, Modifiers::default());
                return self.function(node, Some(&function.parameter_list), HashSet::new());
            }
            Node::Method(method) => {
                let range = TextRange::of(&method.name);
                // インターフェースのメソッドは、`abstract` と書かなくても抽象。
                let r#abstract = matches!(method.body, MethodBody::Abstract(_));
                let modifiers = written(&method.modifiers) | Modifiers::ABSTRACT.when(r#abstract);
                self.declare(range, TokenKind::Method, modifiers);
                return self.function(node, Some(&method.parameter_list), HashSet::new());
            }
            Node::PropertyHook(hook) => {
                return self.function(node, hook.parameter_list.as_ref(), HashSet::new());
            }
            Node::Closure(closure) => {
                let used = closure.use_clause.iter().flat_map(|c| c.variables.iter());
                let used = used.map(|used| used.variable.name);
                let outer = used.filter(|name| self.parameters.contains(name)).collect();
                return self.function(node, Some(&closure.parameter_list), outer);
            }
            Node::ArrowFunction(function) => {
                let outer = self.parameters.clone();
                return self.function(node, Some(&function.parameter_list), outer);
            }
            _ => {}
        }
        node.visit_children(|child| self.visit(child));
    }

    /// 関数の中。`outer` は、外側の引数のうち、中でも見えるもの。
    fn function(
        &mut self,
        node: Node<'a, 'a>,
        list: Option<&'a FunctionLikeParameterList<'a>>,
        outer: HashSet<&'a [u8]>,
    ) {
        let outside = std::mem::replace(&mut self.parameters, outer);
        let own = list.into_iter().flat_map(|list| list.parameters.iter());
        self.parameters
            .extend(own.map(|parameter| parameter.variable.name));
        node.visit_children(|child| self.visit(child));
        self.parameters = outside;
    }

    fn add(&mut self, range: TextRange, kind: TokenKind, modifiers: Modifiers) {
        self.found.push(Token {
            range,
            kind,
            modifiers,
        });
    }

    fn declare(&mut self, range: TextRange, kind: TokenKind, modifiers: Modifiers) {
        let marks = self.marks.get(&range.start).copied().unwrap_or_default();
        self.add(range, kind, modifiers | marks | Modifiers::DECLARATION);
    }

    fn property(&mut self, item: &PropertyItem, modifiers: &Sequence<Modifier>) {
        let variable = match item {
            PropertyItem::Abstract(item) => &item.variable,
            PropertyItem::Concrete(item) => &item.variable,
        };
        let range = TextRange::of(variable);
        self.declare(range, TokenKind::Property, written(modifiers));
    }

    /// 名前空間だけを書いた所。
    fn namespace(&mut self, range: TextRange) {
        self.add(range, TokenKind::Namespace, Modifiers::default());
    }

    fn identifier(&mut self, name: &Identifier) {
        let last = self.qualified(TextRange::of(name));
        self.member(last);
    }

    /// 名前空間の部分を加えて、最後の部分の範囲を返す。
    fn qualified(&mut self, range: TextRange) -> TextRange {
        let written = &self.source[range.start as usize..range.end as usize];
        let Some(separator) = written.iter().rposition(|byte| *byte == b'\\') else {
            return range;
        };
        // 先頭の `\` と `namespace\` は、名前空間の名前ではない。
        const RELATIVE: &[u8] = b"namespace\\";
        let start = if written.starts_with(b"\\") {
            1
        } else if written.len() >= RELATIVE.len()
            && written[..RELATIVE.len()].eq_ignore_ascii_case(RELATIVE)
        {
            RELATIVE.len()
        } else {
            0
        };
        if start < separator {
            let before = TextRange::at(range.start as usize + start, separator - start);
            self.namespace(before);
        }
        range.last(written.len() - separator - 1)
    }

    /// 推論が指すものを決めた名前。
    fn member(&mut self, range: TextRange) {
        let symbols = [&self.names.symbols, &self.names.documented];
        let symbol = symbols.iter().find_map(|names| names.get(&range.end));
        if let Some((kind, modifiers)) = symbol.and_then(|symbol| described(self.index, symbol)) {
            self.add(range, kind, modifiers);
        }
    }

    fn variable(&mut self, name: &[u8], range: TextRange) {
        if name == b"$this" {
            return;
        }
        let first = self.names.symbols.get(&range.end);
        let is_first = first == Some(&Symbol::Variable(range));
        let kind = variable_kind(self.parameters.contains(name));
        self.add(range, kind, Modifiers::DECLARATION.when(is_first));
    }

    fn docblocks(&mut self, program: &Program) {
        for name in documented(program, |_| true) {
            let described = match name.named {
                Named::TypeParameter => Some((TokenKind::TypeParameter, Modifiers::default())),
                _ => {
                    let symbol = name.symbol(self.index);
                    symbol.and_then(|symbol| described(self.index, &symbol))
                }
            };
            if let Some((kind, modifiers)) = described {
                let before = self.found.len();
                let last = self.qualified(name.written);
                self.add(last, kind, modifiers);
                for token in &mut self.found[before..] {
                    token.modifiers = token.modifiers | Modifiers::DOCUMENTATION;
                }
            }
        }
    }
}

fn variable_kind(is_parameter: bool) -> TokenKind {
    if is_parameter {
        TokenKind::Parameter
    } else {
        TokenKind::Variable
    }
}

/// メンバーの宣言に書かれた修飾。
fn written(modifiers: &Sequence<Modifier>) -> Modifiers {
    let modifiers = modifiers.iter().map(|modifier| match modifier {
        Modifier::Static(_) => Modifiers::STATIC,
        Modifier::Abstract(_) => Modifiers::ABSTRACT,
        Modifier::Readonly(_) => Modifiers::READONLY,
        _ => Modifiers::default(),
    });
    modifiers.fold(Modifiers::default(), BitOr::bitor)
}

/// テンプレートの `<x-…>` か、その終わり。
fn is_component(function: &Expression) -> bool {
    matches!(function, Expression::Identifier(name)
        if name.value().starts_with(b"x-") || name.value().starts_with(b"/"))
}

/// `symbol` の種類と、宣言から分かる修飾。変数は [`Collector::variable`] が決める。
fn described(index: &Index, symbol: &Symbol) -> Option<(TokenKind, Modifiers)> {
    let library = |is_builtin| Modifiers::DEFAULT_LIBRARY.when(is_builtin);
    let deprecated = |holds| Modifiers::DEPRECATED.when(holds);
    let is_builtin = |class: &str| {
        let used = index.classes(class).next();
        used.is_some_and(|(path, _)| path.is_none())
    };
    Some(match symbol {
        Symbol::Class(name) => {
            let (path, class) = index.classes(name).next()?;
            let kind = match class.kind {
                ClassKind::Class | ClassKind::Trait => TokenKind::Class,
                ClassKind::Interface => TokenKind::Interface,
                ClassKind::Enum => TokenKind::Enum,
            };
            let modifiers = Modifiers::ABSTRACT.when(class.r#abstract)
                | deprecated(class.deprecated)
                | library(path.is_none());
            (kind, modifiers)
        }
        Symbol::Function(name) => {
            let (path, function) = index.functions(name).next()?;
            let modifiers = deprecated(function.deprecated) | library(path.is_none());
            (TokenKind::Function, modifiers)
        }
        Symbol::GlobalConstant(name) => {
            let (path, constant) = index.constants(name).next()?;
            let modifiers = deprecated(constant.deprecated) | library(path.is_none());
            (TokenKind::Variable, modifiers | Modifiers::READONLY)
        }
        Symbol::Method { class, name } => {
            let method = index.method(class, name)?.member;
            // `cases` などの中身は、PHP が列挙型ごとに作る。
            let is_given = ["UnitEnum", "BackedEnum"]
                .iter()
                .any(|given| class.eq_ignore_ascii_case(given));
            let modifiers = Modifiers::STATIC.when(method.r#static)
                | Modifiers::ABSTRACT.when(method.r#abstract && !is_given)
                | deprecated(method.deprecated)
                | library(is_builtin(class));
            (TokenKind::Method, modifiers)
        }
        Symbol::Property { class, name } => {
            let property = index.property(class, name)?.member;
            let modifiers = Modifiers::STATIC.when(property.r#static)
                | Modifiers::READONLY.when(property.readonly)
                | deprecated(property.deprecated)
                | library(is_builtin(class));
            (TokenKind::Property, modifiers)
        }
        Symbol::Constant { class, name } => {
            let constant = index.constant(class, name)?.member;
            let modifiers = deprecated(constant.deprecated) | library(is_builtin(class));
            let is_case =
                matches!(constant.r#type, Type::EnumCase { .. }) && constant.value.is_none();
            if is_case {
                (TokenKind::EnumMember, modifiers)
            } else {
                let fixed = Modifiers::STATIC | Modifiers::READONLY;
                (TokenKind::Property, modifiers | fixed)
            }
        }
        Symbol::Variable(_) => return None,
    })
}
