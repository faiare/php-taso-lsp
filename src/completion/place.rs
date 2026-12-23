// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/Completion/Bridge/TolerantParser/CompletionContext.php @ 8244fb37

//! 書きかけの位置に、何を書けるか。
//!
//! 位置より前の字句だけから決める。書きかけの文は木に残らないことがあり、後ろの文とも混ざるが、
//! 前の字句は変わらない。

use mago_syntax::lexer::Lexer;
use mago_syntax::token::{Token, TokenKind as T};

use super::frame::{Around, Frame, Frames, is_control};
use super::keywords;
use crate::index::attribute_target as target;
use crate::names::ImportKind;
use crate::parse::Syntax;

/// クラスの使い方。使える種類が違う。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassUse {
    New,
    /// クラスの `extends`。
    Extends,
    /// `implements` と、インターフェースの `extends`。
    Implements,
    Trait,
    Catch,
    /// 付ける相手（[`target`] の和）。
    Attribute(u8),
    Instanceof,
    Type,
    /// 式の中や docblock。どの種類でもよい。
    Any,
}

/// `::` の左。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Left {
    /// 書かれたクラスの名前。
    Named(String),
    /// `self` か `static`。
    Own,
    Parent,
    /// 評価しないと分からない式。
    Expression,
}

/// 書けるもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    Nothing,
    /// `->` の後。
    Member,
    /// `::` の後。
    StaticMember(Left),
    /// トレイトの `use A { A::` の後。値は、書かれたトレイトの名前。
    TraitMethod(String),
    /// `::$` の後。
    StaticProperty,
    Variable,
    /// キーワードだけ。
    Keywords(Vec<&'static str>),
    /// 値の始まり。`arguments` は、引数の名前（`name:`）も書けるか。
    Value {
        arguments: bool,
        keywords: Vec<&'static str>,
    },
    Class(ClassUse, Vec<&'static str>),
    /// `use` の後。`group` は、`use A\{` の `A`。
    Import {
        kind: ImportKind,
        group: Option<String>,
        keywords: Vec<&'static str>,
    },
    MagicMethod,
    /// テンプレートの、このコンポーネントのタグの属性の名前。
    Attribute(String),
    /// 文字列の中。テンプレートの `<x-` の後も含む。
    Text,
    /// docblock の中。内容は先頭（`/**`）から位置まで。
    Docblock(String),
}

/// 書きかけの位置。
#[derive(Debug)]
pub struct Place<'a> {
    pub what: What,
    /// 打ちかけの語の始まり。`$` と名前空間を含む。
    pub start: usize,
    pub frames: Frames<'a>,
}

/// `source` は、位置 `offset` に印の名前を差し込んだもの。
#[must_use]
pub fn place<'a>(syntax: Syntax, source: &'a [u8], offset: usize) -> Place<'a> {
    let mut lexer = syntax.lexer(source);
    let mut frames = Frames::default();
    let mut previous: Option<Token> = None;
    let nothing = |frames| Place {
        what: What::Nothing,
        start: offset,
        frames,
    };
    loop {
        let before = lexer.current_position().offset;
        let token = match lexer.advance() {
            Some(Ok(token)) => token,
            Some(Err(_)) => {
                let end = lexer.current_position().offset as usize;
                if end > before as usize && end <= offset {
                    continue;
                }
                // 閉じていない docblock。
                let mut place = nothing(frames);
                let rest = &source[before as usize..offset.max(before as usize)];
                if rest.starts_with(b"/**") {
                    place.what = What::Docblock(String::from_utf8_lossy(rest).into_owned());
                }
                return place;
            }
            None => return nothing(frames),
        };
        let start = token.start.offset as usize;
        if start + token.value.len() <= offset {
            if !token.kind.is_trivia() {
                frames.push(token);
                previous = Some(token);
            }
            continue;
        }
        if start > offset {
            return nothing(frames);
        }
        let touches = previous.is_some_and(|p| p.start.offset as usize + p.value.len() == start);
        let what = match token.kind {
            T::DocBlockComment => {
                What::Docblock(String::from_utf8_lossy(&source[start..offset]).into_owned())
            }
            T::Variable => variable(&frames, previous),
            T::LiteralString | T::PartialLiteralString => What::Text,
            // Blade のディレクティブの名前。
            T::Identifier if token.value.starts_with(b"@") => What::Nothing,
            T::Identifier if let Some(component) = attribute_of(&frames) => component,
            T::Identifier
                if [&b"x-"[..], b"/x-"]
                    .iter()
                    .any(|start| token.value.starts_with(start)) =>
            {
                What::Text
            }
            T::Identifier | T::QualifiedIdentifier | T::FullyQualifiedIdentifier => {
                match previous.map(|token| token.kind) {
                    // `<?ph`・`<<<TXT`・`12a`。
                    Some(
                        T::ShortOpenTag
                        | T::LessThan
                        | T::LiteralInteger
                        | T::LiteralFloat
                        | T::LiteralString,
                    ) if touches && !is_comparison(source, start) => What::Nothing,
                    _ => name(&frames, previous, &mut lexer),
                }
            }
            _ => What::Nothing,
        };
        let start = if what == What::Nothing { offset } else { start };
        return Place {
            what,
            start,
            frames,
        };
    }
}

/// テンプレートの `<x-alert …` の属性の名前を書く所か。
fn attribute_of(frames: &Frames) -> Option<What> {
    let frame = frames.last();
    if !matches!(frame.around, Around::Arguments) || !frame.head.is_empty() {
        return None;
    }
    let called = frames.parent()?.head.last()?.value;
    let component = called.strip_prefix(b"x-")?;
    Some(What::Attribute(
        String::from_utf8_lossy(component).into_owned(),
    ))
}

/// `start` の前の `<` が、ヒアドキュメント（`<<<`）の始まりではないか。
fn is_comparison(source: &[u8], start: usize) -> bool {
    let before = &source[..start];
    before.ends_with(b"<") && !before.ends_with(b"<<<")
}

fn variable(frames: &Frames, previous: Option<Token>) -> What {
    if previous.is_some_and(|token| token.kind == T::ColonColon) {
        return What::StaticProperty;
    }
    let frame = frames.last();
    let has = |kind| frame.head.iter().any(|token| token.kind == kind);
    match frame.around {
        // 名前を新しく付けるところ。
        Around::Parameters { .. } | Around::Class(_) if !has(T::Equal) => What::Nothing,
        Around::Catch | Around::Types | Around::Uses | Around::Adaptations => What::Nothing,
        Around::Foreach if has(T::As) => What::Nothing,
        _ => What::Variable,
    }
}

fn name(frames: &Frames, previous: Option<Token>, rest: &mut Lexer) -> What {
    let frame = frames.last();
    let head = frame.head.as_slice();
    match previous.map(|token| token.kind) {
        Some(T::MinusGreaterThan | T::QuestionMinusGreaterThan) => return What::Member,
        Some(T::ColonColon) => {
            let left = left(head);
            return match (frame.around, left) {
                (Around::Adaptations, Left::Named(name)) => What::TraitMethod(name),
                (_, left) => What::StaticMember(left),
            };
        }
        _ => {}
    }
    let of_type = |returns| What::Class(ClassUse::Type, keywords::types(frames, returns));
    match frame.around {
        Around::Class(kind) => class_member(frames, kind),
        Around::Parameters { promotes } => {
            let has = |kind| head.iter().any(|token| token.kind == kind);
            if has(T::Equal) {
                return value(frames, false);
            }
            if has(T::Variable) {
                return What::Nothing;
            }
            let modifiers = head.iter().take_while(|t| is_modifier(t.kind)).count();
            match head[modifiers..].last() {
                None => {
                    let mut keywords = keywords::types(frames, false);
                    if promotes {
                        keywords.extend(keywords::promotions(head));
                    }
                    What::Class(ClassUse::Type, keywords)
                }
                Some(last) if continues_type(last.kind) => of_type(false),
                Some(_) => What::Nothing,
            }
        }
        Around::Types => of_type(false),
        Around::Catch => match head.last() {
            None => What::Class(ClassUse::Catch, Vec::new()),
            Some(last) if last.kind == T::Pipe => What::Class(ClassUse::Catch, Vec::new()),
            Some(_) => What::Nothing,
        },
        Around::Attribute if head.is_empty() => {
            What::Class(ClassUse::Attribute(attributed(frames, rest)), Vec::new())
        }
        Around::Captures => What::Nothing,
        Around::Uses => {
            // `use function A\{` の種類は、外側に書いてある。
            let outer = frames.parent().and_then(|frame| frame.head.get(1));
            match (outer.map(|token| token.kind), head.is_empty()) {
                (Some(kind @ (T::Function | T::Const)), true) => What::Import {
                    kind: import_kind(Some(kind)),
                    group: frame.opener.clone(),
                    keywords: Vec::new(),
                },
                _ => import(head, frame.opener.as_deref()),
            }
        }
        Around::Adaptations => match head.last().map(|token| token.kind) {
            None => What::Class(ClassUse::Trait, Vec::new()),
            Some(T::Insteadof) => What::Class(ClassUse::Trait, Vec::new()),
            Some(T::As) => What::Keywords(vec!["public", "protected", "private"]),
            Some(T::Identifier) => What::Keywords(vec!["as", "insteadof"]),
            _ => What::Nothing,
        },
        Around::Hooks if head.is_empty() => What::Keywords(vec!["get", "set"]),
        Around::Match if head.is_empty() => {
            let mut what = value(frames, false);
            if let What::Value { keywords, .. } = &mut what {
                keywords.push("default");
            }
            what
        }
        Around::Arguments if head.is_empty() => value(frames, true),
        Around::Foreach if head.iter().any(|token| token.kind == T::As) => What::Nothing,
        Around::Block(_) => statement(frames),
        _ => value(frames, false),
    }
}

fn import_kind(keyword: Option<T>) -> ImportKind {
    match keyword {
        Some(T::Function) => ImportKind::Function,
        Some(T::Const) => ImportKind::Constant,
        _ => ImportKind::Class,
    }
}

/// `head` の最後の `::` の左。
fn left(head: &[Token]) -> Left {
    let mut before = head.iter().rev().skip(1);
    let Some(last) = before.next() else {
        return Left::Expression;
    };
    match last.kind {
        T::Self_ | T::Static => Left::Own,
        T::Parent => Left::Parent,
        T::Identifier | T::QualifiedIdentifier | T::FullyQualifiedIdentifier => {
            match before.next().map(|token| token.kind) {
                // `$a->b::`。
                Some(T::MinusGreaterThan | T::QuestionMinusGreaterThan | T::ColonColon) => {
                    Left::Expression
                }
                _ => Left::Named(String::from_utf8_lossy(last.value).into_owned()),
            }
        }
        _ => Left::Expression,
    }
}

/// `use` の後。`head` は、`use` より後の字句。
fn import(head: &[Token], group: Option<&str>) -> What {
    let kind = import_kind(head.first().map(|token| token.kind));
    match head.last().map(|token| token.kind) {
        None | Some(T::Function | T::Const | T::Comma) => What::Import {
            kind,
            group: group.map(str::to_owned),
            keywords: match head {
                [] => vec!["function", "const"],
                _ => Vec::new(),
            },
        },
        Some(T::Identifier | T::QualifiedIdentifier | T::FullyQualifiedIdentifier)
            if !head.iter().any(|token| token.kind == T::As) =>
        {
            What::Keywords(vec!["as"])
        }
        Some(_) => What::Nothing,
    }
}

/// クラスの本体のすぐ中。
fn class_member(frames: &Frames, kind: T) -> What {
    let head = frames.last().head.as_slice();
    let first = head.first().map(|token| token.kind);
    let last = head.last().map(|token| token.kind);
    if first == Some(T::Use) {
        return match last {
            Some(T::Use | T::Comma) => What::Class(ClassUse::Trait, Vec::new()),
            _ => What::Nothing,
        };
    }
    let has = |kind| head.iter().any(|token| token.kind == kind);
    if has(T::Equal) {
        return value(frames, false);
    }
    if let Some(signature) = signature(head) {
        return match signature {
            Signature::Name if has(T::Function) => What::MagicMethod,
            signature => signature.what(frames, false),
        };
    }
    if has(T::Const) || has(T::Case) || has(T::Variable) {
        return What::Nothing;
    }
    let modifiers = head
        .iter()
        .take_while(|token| is_modifier(token.kind))
        .count();
    match head[modifiers..].last() {
        None if head.is_empty() => What::Keywords(keywords::members(head, kind)),
        None => {
            let mut keywords = keywords::members(head, kind);
            keywords.extend(keywords::types(frames, false));
            What::Class(ClassUse::Type, keywords)
        }
        Some(last) if continues_type(last.kind) => {
            What::Class(ClassUse::Type, keywords::types(frames, false))
        }
        Some(_) => What::Nothing,
    }
}

/// 文の並びのすぐ中。
fn statement(frames: &Frames) -> What {
    let head = frames.last().head.as_slice();
    let begun = head.first().filter(|_| !is_complete_control(head));
    let Some(first) = begun.map(|token| token.kind) else {
        return What::Value {
            arguments: false,
            keywords: keywords::statements(frames),
        };
    };
    let last = head.last().map(|token| token.kind);
    match first {
        T::Use => import(&head[1..], None),
        T::Namespace | T::Goto | T::Global | T::Break | T::Continue => What::Nothing,
        T::Const if last != Some(T::Equal) && !head.iter().any(|t| t.kind == T::Equal) => {
            What::Nothing
        }
        T::Abstract | T::Final | T::Readonly if head.iter().all(|t| is_modifier(t.kind)) => {
            What::Keywords(keywords::class_modifiers(head))
        }
        _ => value(frames, false),
    }
}

/// 式の途中。
fn value(frames: &Frames, arguments: bool) -> What {
    let frame = frames.last();
    let head = frame.head.as_slice();
    if let Some(signature) = signature(head) {
        return signature.what(frames, true);
    }
    if let Some((kind, header)) = class_header(head) {
        return class_clause(kind, header);
    }
    let Some(last) = head.last().map(|token| token.kind) else {
        return What::Value {
            arguments,
            keywords: keywords::values(frames),
        };
    };
    match last {
        T::New => What::Class(ClassUse::New, keywords::instantiated(frames)),
        T::Instanceof => What::Class(ClassUse::Instanceof, keywords::class_names(frames)),
        T::Static => What::Keywords(vec!["function", "fn"]),
        T::Default | T::As => What::Nothing,
        last if ends_value(last) => {
            let mut infix = vec!["instanceof"];
            if frame.around == Around::Foreach {
                infix.insert(0, "as");
            }
            What::Keywords(infix)
        }
        _ => What::Value {
            arguments: false,
            keywords: keywords::values(frames),
        },
    }
}

/// 関数の見出しの、書きかけの場所。
enum Signature {
    Name,
    /// 引数の並びの後。
    Listed,
    /// 戻り値の型。
    Returned,
    /// 戻り値の型の後。
    Complete,
}

impl Signature {
    fn what(&self, frames: &Frames, is_closure: bool) -> What {
        match self {
            Self::Listed if is_closure => What::Keywords(vec!["use"]),
            Self::Returned => What::Class(ClassUse::Type, keywords::types(frames, true)),
            _ => What::Nothing,
        }
    }
}

/// `head` の終わりが関数の見出しなら、その場所。
fn signature(head: &[Token]) -> Option<Signature> {
    let at = head
        .iter()
        .rposition(|token| matches!(token.kind, T::Function | T::Fn))?;
    let rest = &head[at + 1..];
    if rest
        .iter()
        .any(|token| matches!(token.kind, T::EqualGreaterThan | T::RightBrace | T::Equal))
    {
        return None;
    }
    let Some(listed) = rest.iter().position(|t| t.kind == T::RightParenthesis) else {
        return Some(Signature::Name);
    };
    let rest = &rest[listed + 1..];
    let Some(colon) = rest.iter().position(|token| token.kind == T::Colon) else {
        return Some(if rest.is_empty() {
            Signature::Listed
        } else {
            Signature::Complete
        });
    };
    let last = rest[colon..].last().map(|token| token.kind);
    Some(
        if last == Some(T::Colon) || last.is_some_and(continues_type) {
            Signature::Returned
        } else {
            Signature::Complete
        },
    )
}

/// `head` の終わりがクラスの見出しなら、その種類と、`class` より後の字句。
pub(super) fn class_header<'h, 'a>(head: &'h [Token<'a>]) -> Option<(T, &'h [Token<'a>])> {
    let is_class = |kind| matches!(kind, T::Class | T::Interface | T::Trait | T::Enum);
    let at = head.iter().rposition(|token| is_class(token.kind))?;
    let before = &head[..at];
    let modifiers = before
        .iter()
        .rev()
        .take_while(|token| is_modifier(token.kind))
        .count();
    let start = before.len() - modifiers;
    // `Foo::class` ではなく、宣言か `new class`。
    if start > 0 && before[start - 1].kind != T::New {
        return None;
    }
    let rest = &head[at + 1..];
    let ended = rest.iter().any(|token| token.kind == T::RightBrace);
    (!ended).then_some((head[at].kind, rest))
}

fn class_clause(kind: T, header: &[Token]) -> What {
    let has = |kind| header.iter().any(|token| token.kind == kind);
    let clause = header
        .iter()
        .rfind(|token| matches!(token.kind, T::Extends | T::Implements));
    match header.last().map(|token| token.kind) {
        Some(T::Colon) if kind == T::Enum => What::Keywords(vec!["string", "int"]),
        Some(T::Extends | T::Implements | T::Comma) => {
            let r#use = if clause.is_some_and(|t| t.kind == T::Extends) && kind != T::Interface {
                ClassUse::Extends
            } else {
                ClassUse::Implements
            };
            What::Class(r#use, Vec::new())
        }
        None => What::Nothing,
        Some(_) => {
            let mut keywords = Vec::new();
            if matches!(kind, T::Class | T::Interface) && clause.is_none() {
                keywords.push("extends");
            }
            if matches!(kind, T::Class | T::Enum) && !has(T::Implements) {
                keywords.push("implements");
            }
            What::Keywords(keywords)
        }
    }
}

/// 属性を付ける相手。後ろに何も書いていなければ、その場所に書けるもの。
fn attributed(frames: &Frames, rest: &mut Lexer) -> u8 {
    let around = frames.parent().map(|frame| frame.around);
    let possible = match around {
        Some(Around::Class(_)) => target::METHOD | target::PROPERTY | target::CLASS_CONSTANT,
        Some(Around::Parameters { promotes: true }) => target::PARAMETER | target::PROPERTY,
        Some(Around::Parameters { promotes: false }) => target::PARAMETER,
        _ => target::CLASS | target::FUNCTION | target::CONSTANT,
    };
    if matches!(around, Some(Around::Parameters { .. })) {
        return possible;
    }
    // この属性を閉じるまで飛ばし、宣言のキーワードを探す。
    let mut depth = 1;
    while let Some(Ok(token)) = rest.advance() {
        match token.kind {
            T::LeftBracket | T::LeftParenthesis | T::HashLeftBracket => depth += 1,
            T::RightBracket | T::RightParenthesis => depth -= 1,
            T::Semicolon | T::LeftBrace | T::RightBrace => break,
            _ if depth > 0 => {}
            T::Function | T::Fn => return possible & (target::METHOD | target::FUNCTION),
            T::Class | T::Interface | T::Trait | T::Enum => return possible & target::CLASS,
            T::Const | T::Case => {
                return possible & (target::CLASS_CONSTANT | target::CONSTANT);
            }
            T::Variable => return possible & target::PROPERTY,
            _ => {}
        }
    }
    possible
}

pub(super) fn is_modifier(kind: T) -> bool {
    matches!(
        kind,
        T::Public
            | T::Protected
            | T::Private
            | T::PublicSet
            | T::ProtectedSet
            | T::PrivateSet
            | T::Static
            | T::Abstract
            | T::Final
            | T::Readonly
            | T::Var
    )
}

fn continues_type(kind: T) -> bool {
    matches!(kind, T::Question | T::Pipe | T::Ampersand)
}

/// 値の終わりになる字句か。
fn ends_value(kind: T) -> bool {
    matches!(
        kind,
        T::Variable
            | T::Identifier
            | T::QualifiedIdentifier
            | T::FullyQualifiedIdentifier
            | T::RightParenthesis
            | T::RightBracket
            | T::RightBrace
            | T::LiteralString
            | T::LiteralInteger
            | T::LiteralFloat
            | T::True
            | T::False
            | T::Null
            | T::Class
            | T::Self_
            | T::Parent
    )
}

/// `head` が、後に文を書く見出し（`if (...)` や `else`）だけか。
pub(super) fn is_complete_control(head: &[Token]) -> bool {
    match head {
        [only] => matches!(only.kind, T::Else | T::Do),
        [first, last] => is_control(first.kind) && last.kind == T::RightParenthesis,
        _ => false,
    }
}

impl Frame<'_> {
    /// 引数の名前を書いてあれば、その名前。
    pub fn argument_name(&self) -> Option<&[u8]> {
        match self.head.as_slice() {
            [name, colon, ..] if colon.kind == T::Colon => Some(name.value),
            _ => None,
        }
    }
}
