//! docblock に書かれた、クラスとメンバーの名前。

use mago_span::HasSpan;
use mago_syntax::comments::docblock::get_docblock_before_position;
use mago_syntax::cst::{Extends, Node, Program, Trivia, TriviaKind};

use super::target::{MemberKind, short};
use crate::docblock::{Mention, TagKind, TypeSyntax, mentions, offset_of, tags};
use crate::documented::{DocScope, LocalNames};
use crate::index::Index;
use crate::infer::Symbol;
use crate::names::{NameScope, text};
use crate::parse::TextRange;
use crate::types::Type;

/// docblock の中の名前 1 つ。
#[derive(Debug)]
pub(crate) struct Documented {
    /// 書かれた全体。クラスでは名前空間を含む。
    pub written: TextRange,
    /// 名前空間を除いた、最後の部分。
    pub range: TextRange,
    pub named: Named,
    /// 型かタグとして書かれている。文章の中のものは `false`。
    pub is_certain: bool,
}

#[derive(Debug)]
pub(crate) enum Named {
    /// 完全な名前。
    Class(String),
    /// `@template` の型引数。
    TypeParameter,
    Member {
        /// 完全な名前。
        class: String,
        name: String,
        /// 書き方から分からなければ `None`。
        kind: Option<MemberKind>,
    },
    /// `foo()`。関数か、囲んでいるクラスのメソッド。
    Call {
        /// 関数だとしたときの、完全な名前の候補。
        functions: Vec<String>,
        class: Option<String>,
        name: String,
    },
}

impl Documented {
    /// 指すもの。1 つに決まらなければ `None`。
    pub(crate) fn symbol(&self, index: &Index) -> Option<Symbol> {
        if !self.is_certain {
            return None;
        }
        match &self.named {
            Named::Class(name) => Some(Symbol::Class(index.class(name)?.name.clone())),
            Named::Member { class, name, kind } => {
                let kinds: &[MemberKind] = match kind {
                    Some(kind) => std::slice::from_ref(kind),
                    None => &[MemberKind::Method, MemberKind::Constant],
                };
                let mut found = kinds.iter().filter_map(|kind| {
                    let (owner, declared) = kind.owner(index, class, name)?;
                    Some(kind.symbol(&owner.name, declared))
                });
                found.next().filter(|_| found.next().is_none())
            }
            Named::TypeParameter | Named::Call { .. } => None,
        }
    }
}

/// `wanted` の選んだ docblock の中の名前。同じ場所を 2 度返すことがある。
pub(crate) fn documented(program: &Program, wanted: impl Fn(&Trivia) -> bool) -> Vec<Documented> {
    let docblocks = program.trivia.iter();
    let docblocks: Vec<&Trivia> = docblocks
        .filter(|trivia| trivia.kind == TriviaKind::DocBlockComment && wanted(trivia))
        .collect();
    if docblocks.is_empty() {
        return Vec::new();
    }
    let mut contexts = Contexts {
        trivia: program.trivia.as_slice(),
        blocks: vec![(0, NameScope::default())],
        block: 0,
        scopes: vec![Scope::default()],
        scope: 0,
    };
    Node::Program(program).visit_children(|child| contexts.visit(child));
    let mut found = Vec::new();
    for docblock in docblocks {
        // UTF-8 でなければ、位置を決められない。
        if let Ok(text) = str::from_utf8(docblock.value) {
            contexts.read(text, TextRange::of(docblock), &mut found);
        }
    }
    found
}

/// docblock の中の名前の決まり方。
struct Contexts<'a> {
    trivia: &'a [Trivia<'a>],
    /// 名前空間の始まりと、その中の名前の解決。先頭は、名前空間の外。
    blocks: Vec<(u32, NameScope)>,
    block: usize,
    /// クラスと関数。内側のものほど後ろにある。先頭は、ファイル全体。
    scopes: Vec<Scope>,
    scope: usize,
}

#[derive(Clone, Default)]
struct Scope {
    /// 前に付いた docblock も含む。先頭のものでは使わない。
    range: TextRange,
    /// 囲んでいるクラスと、その親の完全な名前。無名クラスの名前はない。
    class: Option<String>,
    parent: Option<String>,
    /// 型引数と、型の別名。
    local: LocalNames,
}

impl Contexts<'_> {
    fn visit(&mut self, node: Node) {
        let names = &self.blocks[self.block].1;
        let class = |name: &[u8]| Some(names.qualify(&text(name)));
        let (name, extends) = match node {
            Node::Namespace(namespace) => {
                let start = TextRange::of(namespace).start;
                let outer = self.block;
                self.blocks.push((start, NameScope::of(namespace)));
                self.block = self.blocks.len() - 1;
                node.visit_children(|child| self.visit(child));
                self.block = outer;
                return;
            }
            Node::Use(r#use) => return self.blocks[self.block].1.import(r#use),
            Node::Class(syntax) => (class(syntax.name.value), syntax.extends.as_ref()),
            Node::Interface(syntax) => (class(syntax.name.value), None),
            Node::Trait(syntax) => (class(syntax.name.value), None),
            Node::Enum(syntax) => (class(syntax.name.value), None),
            Node::AnonymousClass(syntax) => (None, syntax.extends.as_ref()),
            Node::Function(_) | Node::Method(_) => {
                let outer = &self.scopes[self.scope];
                let (class, parent) = (outer.class.clone(), outer.parent.clone());
                return self.enter(node, class, parent);
            }
            _ => return node.visit_children(|child| self.visit(child)),
        };
        let parent = extends.and_then(|extends: &Extends| extends.types.iter().next());
        let parent = parent.map(|parent| names.class(parent));
        self.enter(node, name, parent);
    }

    fn enter(&mut self, node: Node, class: Option<String>, parent: Option<String>) {
        let mut range = TextRange::of(&node);
        let mut local = self.scopes[self.scope].local.clone();
        if let Some(docblock) = get_docblock_before_position(self.trivia, node.span().start.offset)
        {
            range.start = TextRange::of(docblock).start;
            let text = String::from_utf8_lossy(docblock.value);
            for tag in tags(&text) {
                match tag.kind {
                    TagKind::Template {
                        name: Some(name), ..
                    } => local.push((name.into(), Type::Template(name.into()))),
                    TagKind::TypeAlias {
                        name: Some(name), ..
                    }
                    | TagKind::ImportType {
                        name: Some(name), ..
                    } => local.push((name.into(), Type::Missing)),
                    _ => {}
                }
            }
        }
        self.scopes.push(Scope {
            range,
            class,
            parent,
            local,
        });
        let outer = std::mem::replace(&mut self.scope, self.scopes.len() - 1);
        node.visit_children(|child| self.visit(child));
        self.scope = outer;
    }

    fn read(&self, text: &str, at: TextRange, found: &mut Vec<Documented>) {
        let around = |scope: &&Scope| scope.range.start <= at.start && at.end <= scope.range.end;
        let scope = self.scopes.iter().skip(1).rfind(around);
        let scope = scope.unwrap_or(&self.scopes[0]);
        let block = self.blocks.iter().rfind(|(start, _)| *start <= at.start);
        let Some((_, names)) = block else {
            return;
        };
        let mut reader = Reader {
            text,
            start: at.start as usize,
            names,
            scope,
            found,
        };
        for tag in tags(text) {
            reader.tag(&tag.kind);
        }
        for mention in mentions(text) {
            reader.mention(&mention);
        }
    }
}

/// 1 つの docblock を読む。
struct Reader<'a, 'b> {
    text: &'a str,
    /// ファイルの中の、docblock の始まり。
    start: usize,
    names: &'b NameScope,
    scope: &'b Scope,
    found: &'b mut Vec<Documented>,
}

impl Reader<'_, '_> {
    fn tag(&mut self, tag: &TagKind) {
        match tag {
            TagKind::Param(typed) | TagKind::Var(typed) | TagKind::Global(typed) => {
                self.optional(typed.r#type.as_ref())
            }
            TagKind::Return(r#type)
            | TagKind::Mixin(r#type)
            | TagKind::Extends(r#type)
            | TagKind::Use(r#type)
            | TagKind::Throws(r#type)
            | TagKind::TypeAlias { r#type, .. }
            | TagKind::Assert { r#type, .. } => self.optional(r#type.as_ref()),
            TagKind::Template { name, bound } => {
                if let Some(name) = name {
                    self.add(name, Named::TypeParameter, true);
                }
                self.optional(bound.as_ref());
            }
            TagKind::Implements(types) => types.iter().for_each(|r#type| self.r#type(r#type)),
            TagKind::Property { r#type, name } => {
                self.optional(r#type.as_ref());
                if let Some(name) = name {
                    self.declared(name.text, MemberKind::Property);
                }
            }
            TagKind::Method {
                returned,
                name,
                parameters,
                ..
            } => {
                self.optional(returned.as_ref());
                for parameter in parameters {
                    self.optional(parameter.r#type.as_ref());
                }
                if let Some(name) = name {
                    self.declared(name.text, MemberKind::Method);
                }
            }
            TagKind::ImportType { class, .. } => {
                if let Some(class) = class {
                    self.class(class, true);
                }
            }
            TagKind::Deprecated | TagKind::Unknown => {}
        }
    }

    /// `@method` と `@property` の名前。
    fn declared(&mut self, name: &str, kind: MemberKind) {
        if let Some(class) = self.scope.class.clone() {
            self.member(class, name, Some(kind), true);
        }
    }

    fn optional(&mut self, r#type: Option<&TypeSyntax>) {
        if let Some(r#type) = r#type {
            self.r#type(r#type);
        }
    }

    fn r#type(&mut self, r#type: &TypeSyntax) {
        match r#type {
            TypeSyntax::Name(name) => self.class(name, true),
            TypeSyntax::Nullable(inner)
            | TypeSyntax::Parenthesized(inner)
            | TypeSyntax::List(inner) => self.r#type(inner),
            TypeSyntax::Generic { name, arguments } => {
                self.class(name, true);
                arguments.iter().for_each(|argument| self.r#type(argument));
            }
            TypeSyntax::Shape { items, .. } => {
                items.iter().for_each(|item| self.r#type(&item.value));
            }
            TypeSyntax::Callable {
                parameters,
                returned,
                ..
            } => {
                parameters.iter().for_each(|r#type| self.r#type(r#type));
                self.optional(returned.as_deref());
            }
            TypeSyntax::Constant { class, constant } => {
                self.class(class, true);
                if !constant.contains('*')
                    && let Some(class) = self.resolve(class)
                {
                    self.member(class, constant, Some(MemberKind::Constant), true);
                }
            }
            TypeSyntax::Conditional(conditional) => {
                self.optional(conditional.is.as_ref());
                if let Some((then, otherwise)) = &conditional.branches {
                    self.r#type(then);
                    self.r#type(otherwise);
                }
            }
            TypeSyntax::Union(types) | TypeSyntax::Intersection(types) => {
                types.iter().for_each(|r#type| self.r#type(r#type));
            }
            TypeSyntax::This
            | TypeSyntax::String(_)
            | TypeSyntax::Integer(_)
            | TypeSyntax::Float(_)
            | TypeSyntax::Unsupported => {}
        }
    }

    fn mention(&mut self, mention: &Mention) {
        if let Some(class) = mention.class {
            self.class(class, mention.is_tagged);
        }
        let Some(name) = mention.member else {
            return;
        };
        let kind = match (mention.is_call, mention.is_property) {
            (true, false) => Some(MemberKind::Method),
            (false, true) => Some(MemberKind::Property),
            (false, false) => None,
            // `Foo::$bar()` は、メソッドの名前が変数の値。
            (true, true) => return,
        };
        match mention.class {
            Some(class) => {
                if let Some(class) = self.resolve(class) {
                    self.member(class, name, kind, mention.is_tagged);
                }
            }
            None => {
                let named = Named::Call {
                    functions: self.names.documented_function(name),
                    class: self.scope.class.clone(),
                    name: short(name).to_owned(),
                };
                self.add(name, named, mention.is_tagged);
            }
        }
    }

    /// クラスか型引数の名前。`self` などのキーワードは除く。
    fn class(&mut self, name: &str, is_certain: bool) {
        match self.named(name) {
            Type::Class { name: full, .. } => {
                self.add(name, Named::Class(full.to_string()), is_certain);
            }
            Type::Template(_) => self.add(name, Named::TypeParameter, is_certain),
            _ => {}
        }
    }

    fn member(&mut self, class: String, name: &str, kind: Option<MemberKind>, is_certain: bool) {
        let named = Named::Member {
            class,
            name: name.to_owned(),
            kind,
        };
        self.add(name, named, is_certain);
    }

    fn add(&mut self, written: &str, named: Named, is_certain: bool) {
        let start = self.start + offset_of(self.text, written);
        let range = TextRange::at(start, written.len());
        self.found.push(Documented {
            written: range,
            range: range.last(short(written).len()),
            named,
            is_certain,
        });
    }

    fn named(&self, name: &str) -> Type {
        let scope = DocScope {
            names: self.names,
            local: &self.scope.local,
        };
        scope.written(&TypeSyntax::Name(name))
    }

    /// `::` の左の、完全な名前。
    fn resolve(&self, class: &str) -> Option<String> {
        if class.eq_ignore_ascii_case("parent") {
            return self.scope.parent.clone();
        }
        match self.named(class) {
            Type::Class { name, .. } => Some(name.to_string()),
            Type::SelfClass | Type::Static => self.scope.class.clone(),
            _ => None,
        }
    }
}
