// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/DocblockParser/Parser.php @ 8244fb37

//! docblock のタグと型を読む。
//!
//! Phpactor と違い、タグの型は同じ行から始まるものだけを読む（次の行の説明を型と読まない）。
//! 読めない型は、一部だけを答えずに [`TypeSyntax::Unsupported`] にする。

use super::lexer::{Lexer, Token, is_word};
use super::{AssertWhen, Conditional, Name, ShapeItem, Tag, TagKind, TypeSyntax, Typed};

/// 型の入れ子の上限。壊れた docblock でスタックを使い切らないようにする。
const MAX_DEPTH: usize = 64;

/// `docblock`（`/**` と `*/` を含んでよい）のタグを、前から順に読む。
pub fn tags(docblock: &str) -> impl Iterator<Item = Tag<'_>> {
    let mut parser = Parser {
        lexer: Lexer {
            source: docblock.strip_suffix("*/").unwrap_or(docblock),
            position: 0,
        },
        depth: 0,
    };
    std::iter::from_fn(move || parser.next_tag())
}

struct Parser<'a> {
    lexer: Lexer<'a>,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn next_tag(&mut self) -> Option<Tag<'a>> {
        let source = self.lexer.source;
        loop {
            let start = self.lexer.position + self.lexer.rest().find(['@', '`'])?;
            self.lexer.position = start + 1;
            let rest = self.lexer.rest();
            if source[start..].starts_with('`') {
                // `@var` のように、コードとして書いたものはタグではない。
                if let Some(end) = rest.find(['`', '\n'])
                    && rest[end..].starts_with('`')
                {
                    self.lexer.position += end + 1;
                }
                continue;
            }
            // メールアドレスや `{@see}` はタグではない。
            if !source[..start].ends_with(|c: char| c.is_whitespace() || c == '*') && start > 0 {
                continue;
            }
            let length = rest.find(|c| !is_word(c) && c != '-').unwrap_or(rest.len());
            self.lexer.position += length;
            let written = &rest[..length];
            let specific = ["phpstan-", "psalm-", "phan-"]
                .iter()
                .find_map(|prefix| written.strip_prefix(prefix));
            let kind = self.tag(specific.unwrap_or(written), specific.is_some());
            return Some(Tag {
                range: start..self.lexer.position,
                is_specific: specific.is_some(),
                kind,
            });
        }
    }

    fn tag(&mut self, name: &str, is_specific: bool) -> TagKind<'a> {
        match name {
            // `@type` と `@assert` は、別の意味でも使われる。
            "type" if is_specific => self.type_alias(),
            "import-type" if is_specific => self.import_type(),
            "assert" if is_specific => self.assert(AssertWhen::Returned),
            "assert-if-true" if is_specific => self.assert(AssertWhen::True),
            "assert-if-false" if is_specific => self.assert(AssertWhen::False),
            "param" => TagKind::Param(self.typed()),
            "var" => TagKind::Var(self.typed()),
            "global" => TagKind::Global(self.typed()),
            "return" => {
                self.skip_spaces();
                TagKind::Return(self.nested_type())
            }
            "property" | "property-read" | "property-write" => TagKind::Property {
                r#type: self.leading_type(),
                name: self.variable(),
            },
            "method" => self.method(),
            "mixin" => {
                let r#type = self.leading_type();
                TagKind::Mixin(r#type.filter(|r#type| {
                    matches!(r#type, TypeSyntax::Name(_) | TypeSyntax::Generic { .. })
                }))
            }
            "template" | "template-covariant" | "template-contravariant" => self.template(),
            "extends" | "template-extends" => TagKind::Extends(self.leading_type()),
            "implements" | "template-implements" => {
                let mut types = Vec::from_iter(self.leading_type());
                while !types.is_empty() && self.accept(',') {
                    self.skip_blank();
                    types.extend(self.nested_type());
                }
                TagKind::Implements(types)
            }
            "use" | "template-use" => TagKind::Use(self.leading_type()),
            "throws" => TagKind::Throws(self.leading_type()),
            "deprecated" => TagKind::Deprecated,
            _ => TagKind::Unknown,
        }
    }

    fn typed(&mut self) -> Typed<'a> {
        Typed {
            r#type: self.leading_type(),
            name: self.variable().map(|name| name.text),
        }
    }

    fn method(&mut self) -> TagKind<'a> {
        self.skip_spaces();
        let start = self.lexer;
        let mut is_static = false;
        if self.lexer.next() == Token::Label("static") && self.lexer.peek() == Token::Space {
            is_static = true;
            self.skip_spaces();
        } else {
            self.lexer = start;
        }
        // 型を書かないもの。`static foo()` の `static` は、修飾子でなく戻り値の型。
        let mut returned = is_static.then_some(TypeSyntax::Name("static"));
        let mut name = self.called_name();
        if name.is_none() {
            returned = self.nested_type();
            self.skip_spaces();
            name = self.label();
        }
        let mut parameters = Vec::new();
        match self.lexer.peek() {
            Token::Symbol('(') if name.is_some() => {
                self.lexer.next();
                parameters = self.method_parameters();
            }
            // メソッドの型引数（`foo<T>()`）は、クラスの名前と見分けられない。
            Token::Symbol('<') => returned = Some(TypeSyntax::Unsupported),
            _ => {}
        }
        TagKind::Method {
            returned,
            name,
            parameters,
            is_static,
        }
    }

    /// すぐ後ろに `(` のある名前。
    fn called_name(&mut self) -> Option<Name<'a>> {
        let start = self.lexer;
        let name = self.label();
        let is_type = name.is_some_and(|name| is_callable(name.text));
        if !is_type && self.lexer.peek() == Token::Symbol('(') {
            return name;
        }
        self.lexer = start;
        None
    }

    fn method_parameters(&mut self) -> Vec<Typed<'a>> {
        let mut parameters = Vec::new();
        loop {
            self.skip_blank();
            if self.lexer.peek() == Token::Symbol(')') {
                self.lexer.next();
                return parameters;
            }
            parameters.push(Typed {
                r#type: self.nested_type(),
                name: self.variable().map(|name| name.text),
            });
            if !self.skip_to_comma() {
                return parameters;
            }
        }
    }

    /// 初期値などを飛ばして、次の `,` まで進む。閉じ括弧か終わりに着いたら `false`。
    fn skip_to_comma(&mut self) -> bool {
        let mut depth = 0_usize;
        loop {
            match self.lexer.peek() {
                Token::End | Token::Symbol('@') => return false,
                Token::Symbol('(' | '[' | '{') => depth += 1,
                Token::Symbol(')' | ']' | '}') => {
                    if depth == 0 {
                        self.lexer.next();
                        return false;
                    }
                    depth -= 1;
                }
                Token::Symbol(',') if depth == 0 => {
                    self.lexer.next();
                    return true;
                }
                _ => {}
            }
            self.lexer.next();
        }
    }

    fn template(&mut self) -> TagKind<'a> {
        self.skip_spaces();
        let name = self.label().map(|name| name.text);
        let bound = self.accept_label(&["of", "as"]);
        TagKind::Template {
            name,
            bound: if bound { self.leading_type() } else { None },
        }
    }

    fn type_alias(&mut self) -> TagKind<'a> {
        self.skip_spaces();
        let name = self.label().map(|name| name.text);
        self.accept('=');
        self.skip_blank();
        TagKind::TypeAlias {
            name,
            r#type: self.nested_type(),
        }
    }

    fn import_type(&mut self) -> TagKind<'a> {
        self.skip_spaces();
        let imported = self.label();
        let mut name = imported;
        let mut class = None;
        if self.accept_label(&["from"]) {
            self.skip_spaces();
            class = self.label();
            if self.accept_label(&["as"]) {
                self.skip_spaces();
                name = self.label();
            }
        }
        TagKind::ImportType {
            imported: imported.map(|name| name.text),
            class: class.map(|name| name.text),
            name: name.map(|name| name.text),
        }
    }

    fn assert(&mut self, when: AssertWhen) -> TagKind<'a> {
        self.skip_spaces();
        let mut operator = |symbol| {
            let found = self.lexer.peek() == Token::Symbol(symbol);
            if found {
                self.lexer.next();
            }
            found
        };
        TagKind::Assert {
            when,
            negated: operator('!'),
            equality: operator('='),
            r#type: self.leading_type(),
            name: self.asserted(),
        }
    }

    /// 変数か `$this->プロパティ`。メソッドの戻り値などは読まない。
    fn asserted(&mut self) -> Option<&'a str> {
        let name = self.variable()?;
        let Some(member) = self.lexer.rest().strip_prefix("->") else {
            return Some(name.text);
        };
        let length = member.find(|c| !is_word(c)).unwrap_or(member.len());
        let after = &member[length..];
        if name.text != "this" || length == 0 || after.starts_with(['(', '[', '-']) {
            return None;
        }
        self.lexer.position += "->".len() + length;
        Some(&self.lexer.source[name.start..self.lexer.position])
    }

    /// タグと同じ行から始まる型。
    fn leading_type(&mut self) -> Option<TypeSyntax<'a>> {
        self.skip_spaces();
        // `@var $this` の `$this` は変数。
        if matches!(self.lexer.peek(), Token::Variable(_)) {
            return None;
        }
        self.nested_type()
    }

    /// ここから型が始まれば、その型。
    fn nested_type(&mut self) -> Option<TypeSyntax<'a>> {
        let starts = matches!(
            self.lexer.peek(),
            Token::Label(_)
                | Token::Quoted(_)
                | Token::Integer(_)
                | Token::Float(_)
                | Token::Variable("$this")
                | Token::Symbol('?' | '(')
        );
        starts.then(|| self.types())
    }

    /// `|` か `&` でつないだ型。
    fn types(&mut self) -> TypeSyntax<'a> {
        let first = self.single_type();
        let mut operator = None;
        let mut types = vec![first];
        loop {
            let before = self.lexer;
            self.skip_blank();
            let next = self.lexer.next();
            if !matches!(next, Token::Symbol('|' | '&')) || self.is_reference(next) {
                self.lexer = before;
                break;
            }
            self.skip_blank();
            types.push(self.single_type());
            if *operator.get_or_insert(next) != next {
                // 括弧のない `A&B|C` は、どちらを先に結ぶか決まらない。
                types.push(TypeSyntax::Unsupported);
            }
        }
        match operator {
            None => types.remove(0),
            Some(Token::Symbol('&')) if !types.contains(&TypeSyntax::Unsupported) => {
                TypeSyntax::Intersection(types)
            }
            Some(_) => TypeSyntax::Union(types),
        }
    }

    /// `Foo &$foo` の `&`。
    fn is_reference(&self, operator: Token) -> bool {
        operator == Token::Symbol('&')
            && match self.lexer.peek() {
                Token::Variable(name) => name != "$this",
                other => other == Token::Ellipsis,
            }
    }

    fn single_type(&mut self) -> TypeSyntax<'a> {
        if self.depth == MAX_DEPTH {
            return TypeSyntax::Unsupported;
        }
        self.depth += 1;
        let r#type = self.undecorated_type();
        self.depth -= 1;
        r#type
    }

    fn undecorated_type(&mut self) -> TypeSyntax<'a> {
        let before = self.lexer;
        let r#type = match self.lexer.next() {
            Token::Variable("$this") => TypeSyntax::This,
            Token::Variable(subject) => return self.conditional(subject),
            Token::Symbol('?') => return TypeSyntax::Nullable(Box::new(self.single_type())),
            Token::Symbol('(') => self.parenthesized(),
            Token::Quoted(value) => TypeSyntax::String(value),
            Token::Integer(value) => TypeSyntax::Integer(value),
            Token::Float(value) => TypeSyntax::Float(value),
            Token::Label(name) => match self.lexer.peek() {
                Token::Symbol('(') => return self.callable(name),
                Token::Symbol('<') => self.generic(name),
                Token::Symbol('{') => self.shape(name),
                Token::DoubleColon => self.constant(name),
                _ => TypeSyntax::Name(name),
            },
            _ => {
                self.lexer = before;
                return TypeSyntax::Unsupported;
            }
        };
        self.dimensions(r#type)
    }

    fn dimensions(&mut self, mut r#type: TypeSyntax<'a>) -> TypeSyntax<'a> {
        let mut depth = self.depth;
        while self.lexer.peek() == Token::Symbol('[') {
            self.lexer.next();
            if self.lexer.peek() != Token::Symbol(']') || depth == MAX_DEPTH {
                // `T['key']` のような、要素の型。
                self.skip_to_comma();
                return TypeSyntax::Unsupported;
            }
            self.lexer.next();
            depth += 1;
            r#type = TypeSyntax::List(Box::new(r#type));
        }
        r#type
    }

    fn parenthesized(&mut self) -> TypeSyntax<'a> {
        self.skip_blank();
        let mut inner = self.types();
        if let TypeSyntax::Name(subject) = inner {
            let before = self.lexer;
            self.skip_blank();
            // 型引数による条件（`T is Foo ? Bar : Baz`）。
            if self.lexer.peek() == Token::Label("is") {
                inner = self.conditional(subject);
            } else {
                self.lexer = before;
            }
        }
        if self.accept(')') {
            TypeSyntax::Parenthesized(Box::new(inner))
        } else {
            TypeSyntax::Unsupported
        }
    }

    fn conditional(&mut self, subject: &'a str) -> TypeSyntax<'a> {
        let mut conditional = Conditional {
            subject,
            negated: false,
            is: None,
            branches: None,
        };
        let before = self.lexer;
        self.skip_blank();
        if self.lexer.next() == Token::Label("is") {
            self.skip_blank();
            let is = self.lexer;
            if self.lexer.next() == Token::Label("not") {
                conditional.negated = true;
                self.skip_blank();
            } else {
                self.lexer = is;
            }
            conditional.is = Some(self.types());
            if self.accept('?') {
                self.skip_blank();
                let then = self.types();
                if self.accept(':') {
                    self.skip_blank();
                    conditional.branches = Some((then, self.types()));
                }
            }
        } else {
            self.lexer = before;
        }
        TypeSyntax::Conditional(Box::new(conditional))
    }

    fn generic(&mut self, name: &'a str) -> TypeSyntax<'a> {
        self.lexer.next();
        let mut arguments = Vec::new();
        loop {
            self.skip_blank();
            if self.lexer.peek() == Token::Symbol('>') && !arguments.is_empty() {
                self.lexer.next();
                return TypeSyntax::Generic { name, arguments };
            }
            self.accept_label(&["covariant", "contravariant", "invariant", "bivariant"]);
            self.skip_blank();
            if self.lexer.peek() == Token::Symbol('*') {
                self.lexer.next();
                arguments.push(TypeSyntax::Unsupported);
            } else {
                arguments.push(self.types());
            }
            if !self.accept(',') {
                return if self.accept('>') {
                    TypeSyntax::Generic { name, arguments }
                } else {
                    TypeSyntax::Unsupported
                };
            }
        }
    }

    fn shape(&mut self, name: &'a str) -> TypeSyntax<'a> {
        self.lexer.next();
        let mut items = Vec::new();
        let mut sealed = true;
        loop {
            if self.accept('}') {
                return TypeSyntax::Shape {
                    name,
                    items,
                    sealed,
                };
            }
            self.skip_blank();
            if self.lexer.peek() == Token::Ellipsis {
                self.lexer.next();
                sealed = false;
                if self.lexer.peek() == Token::Symbol('<') {
                    self.generic(name);
                }
            } else {
                let key = self.shape_key();
                self.skip_blank();
                let value = self.types();
                items.push(ShapeItem { key, value });
            }
            if !self.accept(',') {
                return if self.accept('}') {
                    TypeSyntax::Shape {
                        name,
                        items,
                        sealed,
                    }
                } else {
                    TypeSyntax::Unsupported
                };
            }
        }
    }

    fn shape_key(&mut self) -> Option<&'a str> {
        let before = self.lexer;
        if let Token::Label(key) | Token::Integer(key) | Token::Quoted(key) = self.lexer.next() {
            if self.lexer.peek() == Token::Symbol('?') {
                self.lexer.next();
            }
            if self.lexer.next() == Token::Symbol(':') {
                return Some(key);
            }
        }
        self.lexer = before;
        None
    }

    fn callable(&mut self, name: &'a str) -> TypeSyntax<'a> {
        self.lexer.next();
        let mut parameters = Vec::new();
        loop {
            self.skip_blank();
            parameters.extend(self.nested_type());
            // 引数の名前と、可変長や省略できることの印は読み飛ばす。
            loop {
                match self.lexer.peek() {
                    Token::End | Token::Symbol('@') => return TypeSyntax::Unsupported,
                    Token::Symbol(',' | ')') => break,
                    _ => self.lexer.next(),
                };
            }
            if self.lexer.next() == Token::Symbol(')') {
                break;
            }
        }
        let before = self.lexer;
        self.skip_spaces();
        let mut returned = None;
        if self.lexer.next() == Token::Symbol(':') {
            self.skip_spaces();
            returned = self.nested_type().map(Box::new);
        } else {
            self.lexer = before;
        }
        TypeSyntax::Callable {
            name,
            parameters,
            returned,
        }
    }

    fn constant(&mut self, class: &'a str) -> TypeSyntax<'a> {
        self.lexer.next();
        let start = self.lexer.position;
        match self.lexer.peek() {
            Token::Label(_) | Token::Symbol('*') => {
                self.lexer.next();
                TypeSyntax::Constant {
                    class,
                    constant: &self.lexer.source[start..self.lexer.position],
                }
            }
            _ => TypeSyntax::Unsupported,
        }
    }

    /// 同じ行の、次の変数。`&` と `...` は読み飛ばす。
    fn variable(&mut self) -> Option<Name<'a>> {
        let before = self.lexer;
        self.skip_spaces();
        for mark in [Token::Symbol('&'), Token::Ellipsis] {
            if self.lexer.peek() == mark {
                self.lexer.next();
            }
        }
        let start = self.lexer.position + 1;
        if let Token::Variable(name) = self.lexer.next() {
            return Some(Name {
                text: &name[1..],
                start,
            });
        }
        self.lexer = before;
        None
    }

    fn label(&mut self) -> Option<Name<'a>> {
        let start = self.lexer.position;
        let Token::Label(text) = self.lexer.peek() else {
            return None;
        };
        self.lexer.next();
        Some(Name { text, start })
    }

    /// 同じ行の次の名前が `labels` のどれかで、後ろに空白があれば読む。
    fn accept_label(&mut self, labels: &[&str]) -> bool {
        let before = self.lexer;
        self.skip_spaces();
        let accepted = matches!(self.lexer.next(), Token::Label(label) if labels.contains(&label))
            && matches!(self.lexer.peek(), Token::Space | Token::Newline);
        if !accepted {
            self.lexer = before;
        }
        accepted
    }

    /// 空白と改行の後が `symbol` なら読む。
    fn accept(&mut self, symbol: char) -> bool {
        let before = self.lexer;
        self.skip_blank();
        let accepted = self.lexer.next() == Token::Symbol(symbol);
        if !accepted {
            self.lexer = before;
        }
        accepted
    }

    fn skip_spaces(&mut self) {
        while self.lexer.peek() == Token::Space {
            self.lexer.next();
        }
    }

    fn skip_blank(&mut self) {
        while matches!(self.lexer.peek(), Token::Space | Token::Newline) {
            self.lexer.next();
        }
    }
}

/// `callable(...)` や `Closure(...)` と書く名前。
pub(crate) fn is_callable(name: &str) -> bool {
    let name = name.trim_start_matches('\\');
    ["callable", "Closure", "pure-callable", "pure-Closure"].contains(&name)
}
