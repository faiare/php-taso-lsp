//! 位置を囲む括弧と、その中の書きかけの項目。

use mago_syntax::token::{Token, TokenKind as T};

use super::place::{class_header, is_complete_control};

/// 括弧の中に書くもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Around {
    /// 文。値は、始めたキーワード（`if`・`function` など）。
    Block(Option<T>),
    /// クラスの本体。値は `class`・`interface`・`trait`・`enum`。
    Class(T),
    /// `promotes` は、プロパティを宣言できるコンストラクターか。
    Parameters {
        promotes: bool,
    },
    Arguments,
    /// クロージャの `use (...)`。
    Captures,
    Catch,
    Foreach,
    For,
    /// `if`・`while`・`switch`・`match` などの括弧。
    Condition,
    /// ほかの括弧。
    Group,
    Array,
    Attribute,
    Match,
    /// `use A\{...}`。
    Uses,
    /// トレイトの `use A { ... }`。
    Adaptations,
    /// プロパティのフック。
    Hooks,
    /// 型の中の括弧。
    Types,
    /// 式を埋め込める文字列。
    Text,
}

#[derive(Debug)]
pub struct Frame<'a> {
    pub around: Around,
    /// 始めた括弧の位置。
    pub start: usize,
    close: T,
    /// 書きかけの文・引数・要素などの、ここまでの字句。閉じた括弧の中は含まず、閉じ括弧だけを残す。
    pub head: Vec<Token<'a>>,
    /// 終えた項目の数。
    pub items: usize,
    /// 閉じたら、外側の文や宣言も終わる。
    ends_statement: bool,
    /// すぐ前に終わった文を始めたキーワード。
    pub closed: Option<T>,
    /// `endif` などで閉じる、開いている文。
    pub open: Vec<T>,
    /// `Class` ではクラスの名前（無名なら `None`）、`Uses` では共通の名前空間。
    pub opener: Option<String>,
}

impl Frame<'_> {
    fn new(around: Around, start: usize, close: T) -> Self {
        Self {
            around,
            start,
            close,
            head: Vec::new(),
            items: 0,
            ends_statement: false,
            closed: None,
            open: Vec::new(),
            opener: None,
        }
    }
}

/// 位置を囲む括弧。最初のものはファイルの全体で、いつもある。
#[derive(Debug)]
pub struct Frames<'a> {
    stack: Vec<Frame<'a>>,
    /// いまの名前空間（なければ空）。
    pub namespace: String,
}

impl Default for Frames<'_> {
    fn default() -> Self {
        Self {
            stack: vec![Frame::new(Around::Block(None), 0, T::HaltCompiler)],
            namespace: String::new(),
        }
    }
}

impl<'a> Frames<'a> {
    #[must_use]
    pub fn last(&self) -> &Frame<'a> {
        &self.stack[self.stack.len() - 1]
    }

    fn top(&mut self) -> &mut Frame<'a> {
        let last = self.stack.len() - 1;
        &mut self.stack[last]
    }

    #[must_use]
    pub fn parent(&self) -> Option<&Frame<'a>> {
        self.inner_first().nth(1)
    }

    pub fn inner_first(&self) -> impl Iterator<Item = &Frame<'a>> {
        self.stack.iter().rev()
    }

    /// 囲んでいるクラスの完全な名前。無名のクラスの中と、クラスの外では `None`。
    #[must_use]
    pub fn class(&self) -> Option<String> {
        let class = self.enclosing_class()?;
        let name = class.opener.as_ref()?;
        Some(if self.namespace.is_empty() {
            name.clone()
        } else {
            format!("{}\\{name}", self.namespace)
        })
    }

    pub fn enclosing_class(&self) -> Option<&Frame<'a>> {
        self.inner_first()
            .find(|frame| matches!(frame.around, Around::Class(_)))
    }

    /// 位置を引数に含む、いちばん内側の呼び出し。クロージャの本体の外までは探さない。
    #[must_use]
    pub fn call(&self) -> Option<(&Frame<'a>, &Frame<'a>)> {
        let mut frames = self.inner_first().peekable();
        while let Some(frame) = frames.next() {
            match frame.around {
                Around::Arguments => return Some((frame, frames.peek()?)),
                Around::Block(_) | Around::Class(_) | Around::Hooks | Around::Parameters { .. } => {
                    return None;
                }
                _ => {}
            }
        }
        None
    }

    pub(super) fn push(&mut self, token: Token<'a>) {
        let kind = token.kind;
        let start = token.start.offset as usize;
        if self.last().around == Around::Text && kind == T::StringPart {
            self.top().head.clear();
            return;
        }
        if matches!(kind, T::Public | T::Protected | T::Private) {
            self.leave_unclosed_body();
        }
        match kind {
            T::LeftParenthesis => return self.open(self.parenthesis(), start, T::RightParenthesis),
            T::LeftBracket => return self.open(Around::Array, start, T::RightBracket),
            T::HashLeftBracket => {
                self.start_statement(kind);
                return self.open(Around::Attribute, start, T::RightBracket);
            }
            T::LeftBrace | T::DollarLeftBrace => return self.brace(token),
            T::DoubleQuote | T::Backtick if self.is_inside(kind) => return self.close(token),
            T::DoubleQuote | T::Backtick => return self.open(Around::Text, start, kind),
            T::DocumentStart(_) => return self.open(Around::Text, start, T::DocumentEnd),
            T::RightParenthesis | T::RightBracket | T::RightBrace | T::DocumentEnd => {
                return self.close(token);
            }
            T::Semicolon | T::CloseTag => return self.semicolon(),
            T::OpenTag | T::ShortOpenTag | T::InlineText | T::InlineShebang => {
                return self.top().head.clear();
            }
            T::Comma if !matches!(self.last().around, Around::Block(_) | Around::Class(_)) => {
                let frame = self.top();
                // `for` の項目は `;` で区切る。
                if frame.around != Around::For {
                    frame.items += 1;
                }
                return frame.head.clear();
            }
            T::Colon if self.colon() => return,
            _ => {}
        }
        self.start_statement(kind);
        self.top().head.push(token);
    }

    /// `if (...)` などの後の文を始める。
    fn start_statement(&mut self, kind: T) {
        let frame = self.top();
        if !matches!(frame.around, Around::Block(_)) {
            return;
        }
        if is_complete_control(&frame.head) {
            frame.head.clear();
        }
        if frame.head.is_empty() {
            frame.closed = None;
            if let Some(opened) = ended(kind)
                && frame.open.last() == Some(&opened)
            {
                frame.open.pop();
            }
        }
    }

    /// 閉じ括弧の欠けたメソッドの後に、次のメンバーがある。
    fn leave_unclosed_body(&mut self) {
        if !matches!(self.last().around, Around::Block(_) | Around::Arguments) {
            return;
        }
        let class = self
            .stack
            .iter()
            .rposition(|frame| matches!(frame.around, Around::Class(_)));
        if let Some(class) = class {
            self.stack.truncate(class + 1);
            self.top().head.clear();
        }
    }

    fn open(&mut self, around: Around, start: usize, close: T) {
        self.start_statement(close);
        self.stack.push(Frame::new(around, start, close));
    }

    /// `(` の後に書くもの。
    fn parenthesis(&self) -> Around {
        let frame = self.last();
        let head = frame.head.as_slice();
        let kind = |back: usize| Some(head.get(head.len().checked_sub(back)?)?.kind);
        let Some(last) = kind(1) else {
            return match frame.around {
                Around::Parameters { .. } | Around::Types => Around::Types,
                _ => Around::Group,
            };
        };
        let selects = |kind| {
            matches!(
                kind,
                Some(T::MinusGreaterThan | T::QuestionMinusGreaterThan | T::ColonColon)
            )
        };
        if selects(kind(2)) {
            return Around::Arguments;
        }
        // 関数の名前には、キーワードも使える。
        let mut signature = head.iter().rev().take(3);
        let function = signature.position(|token| matches!(token.kind, T::Function | T::Fn));
        if let Some(back) = function
            && head[head.len() - back..]
                .iter()
                .all(|token| !matches!(token.kind, T::RightParenthesis | T::Equal | T::Colon))
        {
            let is_constructor = last.is_name() && {
                let name = head[head.len() - 1].value;
                name.eq_ignore_ascii_case(b"__construct")
            };
            return Around::Parameters {
                promotes: is_constructor && matches!(frame.around, Around::Class(_)),
            };
        }
        match last {
            T::Foreach => Around::Foreach,
            T::For => Around::For,
            T::Catch => Around::Catch,
            T::If | T::ElseIf | T::While | T::Switch | T::Match | T::Declare => Around::Condition,
            T::Use => Around::Captures,
            T::Variable
            | T::Identifier
            | T::QualifiedIdentifier
            | T::FullyQualifiedIdentifier
            | T::Static
            | T::Self_
            | T::Parent
            | T::Class
            | T::RightParenthesis
            | T::RightBracket
            | T::RightBrace
            | T::Enum
            | T::From
            | T::Readonly => Around::Arguments,
            T::Question | T::Pipe | T::Ampersand | T::Colon
                if matches!(frame.around, Around::Parameters { .. } | Around::Class(_))
                    && !head.iter().any(|token| token.kind == T::Equal) =>
            {
                Around::Types
            }
            _ => Around::Group,
        }
    }

    fn brace(&mut self, token: Token<'a>) {
        let start = token.start.offset as usize;
        let frame = self.last();
        let head = frame.head.as_slice();
        let last = head.last().map(|token| token.kind);
        let mut opener = None;
        let mut ends_statement = true;
        let around = if token.kind == T::DollarLeftBrace
            || frame.around == Around::Text
            || matches!(
                last,
                Some(T::MinusGreaterThan | T::QuestionMinusGreaterThan | T::ColonColon | T::Dollar)
            ) {
            ends_statement = false;
            Around::Group
        } else if let Some((kind, header)) = class_header(head) {
            let is_declaration = !head.iter().any(|token| token.kind == T::New);
            if is_declaration && let Some(name) = header.first() {
                opener = Some(String::from_utf8_lossy(name.value).into_owned());
            }
            ends_statement = is_declaration;
            Around::Class(kind)
        } else if let [.., first, second] = head
            && first.kind == T::Match
            && second.kind == T::RightParenthesis
        {
            ends_statement = false;
            Around::Match
        } else {
            let first = head.first();
            let has = |kind| head.iter().any(|token| token.kind == kind);
            match frame.around {
                Around::Block(_) => match first.map(|token| token.kind) {
                    Some(T::Use) => {
                        let prefix = head.iter().rfind(|token| token.kind.is_name());
                        opener = prefix.map(|token| {
                            let name = String::from_utf8_lossy(token.value);
                            name.trim_matches('\\').to_owned()
                        });
                        Around::Uses
                    }
                    Some(T::Namespace) => {
                        self.namespace = declared_namespace(head);
                        Around::Block(None)
                    }
                    Some(T::Function)
                        if head.get(1).is_some_and(|t| t.kind != T::RightParenthesis) =>
                    {
                        Around::Block(Some(T::Function))
                    }
                    _ if has(T::Function) => {
                        ends_statement = false;
                        Around::Block(Some(T::Function))
                    }
                    first => Around::Block(first),
                },
                Around::Class(_) if first.is_some_and(|token| token.kind == T::Use) => {
                    Around::Adaptations
                }
                Around::Class(_) if has(T::Function) => Around::Block(Some(T::Function)),
                Around::Class(_) | Around::Parameters { .. } if has(T::Variable) => {
                    ends_statement = matches!(frame.around, Around::Class(_));
                    Around::Hooks
                }
                Around::Hooks => Around::Block(Some(T::Function)),
                _ => {
                    ends_statement = false;
                    Around::Block(Some(T::Function))
                }
            }
        };
        self.stack.push(Frame {
            ends_statement,
            opener,
            ..Frame::new(around, start, T::RightBrace)
        });
    }

    /// 開いている `close` があるか。波括弧の外までは探さない。
    fn is_inside(&self, close: T) -> bool {
        self.find(close).is_some()
    }

    fn find(&self, close: T) -> Option<usize> {
        let mut inner = self.stack.iter().enumerate().skip(1).rev();
        inner
            .find(|(_, frame)| {
                frame.close == close || (close != T::RightBrace && frame.close == T::RightBrace)
            })
            .filter(|(_, frame)| frame.close == close)
            .map(|(at, _)| at)
    }

    fn close(&mut self, token: Token<'a>) {
        let Some(at) = self.find(token.kind) else {
            // 余った閉じ括弧。
            return;
        };
        let ended = self.stack.swap_remove(at);
        self.stack.truncate(at);
        let frame = self.top();
        if ended.around == Around::Attribute {
            return;
        }
        if ended.ends_statement {
            frame.closed = match ended.around {
                Around::Block(opener) => opener,
                _ => None,
            };
            frame.head.clear();
        } else {
            frame.head.push(token);
        }
    }

    fn semicolon(&mut self) {
        while self.stack.len() > 1
            && !matches!(self.last().close, T::RightBrace)
            && self.last().around != Around::For
        {
            self.stack.pop();
        }
        let frame = self.top();
        if frame.around == Around::For {
            frame.items += 1;
        }
        if frame.head.first().is_some_and(|t| t.kind == T::Namespace) {
            let namespace = declared_namespace(&frame.head);
            frame.head.clear();
            self.namespace = namespace;
            return;
        }
        frame.head.clear();
        frame.closed = None;
    }

    /// 文を始める `:`（`if (...):`・`case 1:` など）なら、扱って `true`。
    fn colon(&mut self) -> bool {
        let frame = self.top();
        if !matches!(frame.around, Around::Block(_)) {
            return false;
        }
        let Some(first) = frame.head.first().map(|token| token.kind) else {
            return false;
        };
        if matches!(first, T::Case | T::Default) {
            // `case $a ? 1 : 2:`。
            let count = |kind| frame.head.iter().filter(|token| token.kind == kind).count();
            if count(T::Question) > count(T::Colon) {
                return false;
            }
        } else if is_complete_control(&frame.head) {
            match first {
                T::ElseIf | T::Else => {}
                _ => frame.open.push(first),
            }
        } else {
            return false;
        }
        frame.head.clear();
        true
    }

    /// 位置で終わるように、開いている括弧と文を閉じるソース。閉じられなければ `None`。
    #[must_use]
    pub fn closers(&self) -> Option<String> {
        let mut closers = String::new();
        // 内側の括弧を閉じた後に、外側の書きかけの文に要るもの。
        let mut rest = "";
        let mut frames = self.inner_first().peekable();
        while let Some(frame) = frames.next() {
            closers += rest;
            let has = |kind| frame.head.iter().any(|token| token.kind == kind);
            let is_arrow = || {
                let mut functions = frame.head.iter().rev();
                functions
                    .find(|token| matches!(token.kind, T::Function | T::Fn))
                    .is_some_and(|token| token.kind == T::Fn)
            };
            // 引数の並びだけを閉じた、アロー関数。
            if rest == " {}" && is_arrow() && !has(T::EqualGreaterThan) {
                closers.truncate(closers.len() - rest.len());
                closers += " => 0";
            }
            rest = "";
            match frame.around {
                Around::Block(opener) => {
                    closers += ";";
                    if frame.close == T::RightBrace {
                        closers += "}";
                        if frame.ends_statement {
                            rest = match opener {
                                Some(T::Do) => " while (0)",
                                Some(T::Try) => " finally {}",
                                _ => "",
                            };
                        }
                    }
                }
                Around::Class(_) | Around::Hooks | Around::Adaptations => closers += ";}",
                Around::Match if !has(T::EqualGreaterThan) => closers += " => 0}",
                Around::Match | Around::Uses => closers += "}",
                Around::Array => closers += "]",
                Around::Attribute => {
                    closers += "]";
                    rest = match frames.peek().map(|outer| outer.around) {
                        Some(Around::Parameters { .. }) => " $_",
                        _ => " function f() {}",
                    };
                }
                Around::Foreach if !has(T::As) => {
                    closers += " as $_)";
                    rest = " {}";
                }
                Around::For => {
                    closers += &";".repeat(2_usize.saturating_sub(frame.items));
                    closers += ")";
                    rest = " {}";
                }
                Around::Parameters { .. }
                | Around::Captures
                | Around::Catch
                | Around::Foreach
                | Around::Condition => {
                    closers += ")";
                    rest = " {}";
                }
                Around::Text => match frame.close {
                    T::DoubleQuote => closers += "\"",
                    T::Backtick => closers += "`",
                    _ => return None,
                },
                Around::Group if frame.close == T::RightBrace => closers += "}",
                Around::Arguments | Around::Group | Around::Types => closers += ")",
            }
        }
        Some(closers)
    }
}

trait Named {
    fn is_name(&self) -> bool;
}

impl Named for T {
    fn is_name(&self) -> bool {
        matches!(
            self,
            Self::Identifier | Self::QualifiedIdentifier | Self::FullyQualifiedIdentifier
        )
    }
}

/// 後に括弧と文が続くキーワードか。
pub(super) fn is_control(kind: T) -> bool {
    matches!(
        kind,
        T::If | T::ElseIf | T::While | T::For | T::Foreach | T::Switch | T::Declare
    )
}

/// `endif` などが閉じる文。
fn ended(kind: T) -> Option<T> {
    Some(match kind {
        T::EndIf => T::If,
        T::EndWhile => T::While,
        T::EndFor => T::For,
        T::EndForeach => T::Foreach,
        T::EndSwitch => T::Switch,
        T::EndDeclare => T::Declare,
        _ => return None,
    })
}

fn declared_namespace(head: &[Token]) -> String {
    let name = head.get(1).map(|token| token.value).unwrap_or_default();
    String::from_utf8_lossy(name).into_owned()
}
