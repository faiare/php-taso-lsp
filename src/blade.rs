//! Blade のテンプレートを、PHP の字句の列として読む。
//!
//! `@if` は `if`、`@endif` は `}`、`{{ … }}` は `echo … ;` の字句にする。字句の位置と値は元のテンプレートの
//! ものなので、構文木の位置もそのまま使える。対応する文字のない `(` や `{` は、長さ 0 の字句で補う。地の文は
//! 字句にしない。
//!
//! `<x-alert :post="$a" title="b">` は、属性を名前付き引数とする呼び出し `x-alert(post: $a, title: "b");` に
//! する。閉じタグは `/x-alert();`、`/>` は `/();` とし、`<x-slot>` がどのタグの中にあるかを分かるようにする。
//!
//! 中身の分からないディレクティブは、`@can('update', $post)` のように `@` の付いた名前の関数の呼び出しとする。
//! PHP の名前に `@` は使えないので、本物の関数と取り違えない。

use std::collections::{HashSet, VecDeque};
use std::path::Path;

use mago_database::file::FileId;
use mago_span::Position;
use mago_syntax::lexer::Lexer;
use mago_syntax::settings::LexerSettings;
use mago_syntax::token::{Token, TokenKind as T};
use mago_syntax_core::input::Input;
use memchr::{memchr, memchr2, memchr3, memmem};

/// `@end…` か `@endif` で閉じる、条件つきのディレクティブ。
const BRANCHES: [&[u8]; 16] = [
    b"auth",
    b"can",
    b"canany",
    b"cannot",
    b"context",
    b"env",
    b"error",
    b"guest",
    b"hassection",
    b"hasstack",
    b"once",
    b"prependonce",
    b"production",
    b"pushif",
    b"pushonce",
    b"sectionmissing",
];

/// `@end…` で閉じるが、中身をいつも実行するディレクティブ。
const SECTIONS: [&[u8]; 9] = [
    b"component",
    b"componentfirst",
    b"fragment",
    b"lang",
    b"prepend",
    b"push",
    b"section",
    b"slot",
    b"verbatim",
];

/// 引数を PHP の式として読む、そのほかのディレクティブ。
const CALLS: [&[u8]; 34] = [
    b"aware",
    b"bool",
    b"checked",
    b"choice",
    b"class",
    b"dd",
    b"disabled",
    b"dump",
    b"each",
    b"extends",
    b"extendsfirst",
    b"include",
    b"includefirst",
    b"includeif",
    b"includeisolated",
    b"includeunless",
    b"includewhen",
    b"inject",
    b"js",
    b"json",
    b"livewire",
    b"method",
    b"props",
    b"readonly",
    b"required",
    b"selected",
    b"stack",
    b"style",
    b"vite",
    b"yield",
    b"session",
    b"fonts",
    b"csrf",
    b"parent",
];

/// 補完に出す、Laravel のディレクティブ。
pub(crate) const DIRECTIVES: [&str; 120] = [
    "append",
    "auth",
    "aware",
    "bool",
    "break",
    "can",
    "canany",
    "cannot",
    "case",
    "checked",
    "choice",
    "class",
    "component",
    "componentFirst",
    "context",
    "continue",
    "csrf",
    "dd",
    "default",
    "disabled",
    "dump",
    "each",
    "else",
    "elseauth",
    "elsecan",
    "elsecanany",
    "elsecannot",
    "elseguest",
    "elseif",
    "empty",
    "endauth",
    "endcan",
    "endcanany",
    "endcannot",
    "endcomponent",
    "endcomponentFirst",
    "endcontext",
    "endempty",
    "endenv",
    "enderror",
    "endfor",
    "endforeach",
    "endforelse",
    "endfragment",
    "endguest",
    "endif",
    "endisset",
    "endlang",
    "endonce",
    "endphp",
    "endprepend",
    "endprependOnce",
    "endproduction",
    "endpush",
    "endPushIf",
    "endPushOnce",
    "endsection",
    "endsession",
    "endslot",
    "endswitch",
    "endunless",
    "endverbatim",
    "endwhile",
    "env",
    "error",
    "extends",
    "extendsFirst",
    "fonts",
    "for",
    "foreach",
    "forelse",
    "fragment",
    "guest",
    "hasSection",
    "hasStack",
    "if",
    "include",
    "includeFirst",
    "includeIf",
    "includeIsolated",
    "includeUnless",
    "includeWhen",
    "inject",
    "isset",
    "js",
    "json",
    "lang",
    "livewire",
    "method",
    "once",
    "overwrite",
    "parent",
    "php",
    "prepend",
    "prependOnce",
    "production",
    "props",
    "push",
    "pushIf",
    "pushOnce",
    "readonly",
    "required",
    "section",
    "sectionMissing",
    "selected",
    "session",
    "show",
    "slot",
    "stack",
    "stop",
    "style",
    "switch",
    "unless",
    "unset",
    "use",
    "verbatim",
    "vite",
    "viteReactRefresh",
    "while",
    "yield",
];

/// 属性の `:name="…"` を PHP の式として読むタグ。ほかのタグでは、Vue や Alpine の式。
const COMPONENTS: [&[u8]; 4] = [b"<x-", b"<x:", b"<livewire:", b"<flux:"];

/// 読んでから捨ててよい字句の数。閉じていない引数と、PHP でなかった引数で捨てる。同じ所を何度も読んで、
/// 時間がかかり続けないようにする。
const MAX_WASTED: usize = 100_000;

/// ビューの名前 `name`（`posts.index`）の番号。`/` で区切っても同じ。
pub(crate) fn view(name: &str) -> FileId {
    FileId::new(name.replace('/', ".").as_bytes())
}

/// `path` が Blade のテンプレートなら、そのビューの番号。`resources/views` の外のものは、名前では指せない。
pub(crate) fn view_at(path: &Path) -> Option<FileId> {
    let path = path.to_string_lossy();
    let name = path.strip_suffix(".blade.php")?;
    let inner = name
        .rsplit_once("/resources/views/")
        .map(|(_, inner)| inner);
    Some(view(inner.unwrap_or(name)))
}

/// `source` の PHP の字句。書きかけの所は、行の終わりまでとみなす。
pub(crate) fn tokens(source: &[u8]) -> VecDeque<Token<'_>> {
    let mut reader = Reader {
        source,
        at: 0,
        tokens: VecDeque::new(),
        blocks: Vec::new(),
        ends: ends(source),
        tag: Tag::Outside,
        is_component: false,
        echo_end: Close::new(b"}}"),
        raw_end: Close::new(b"!!}"),
        comment_end: Close::new(b"--}}"),
        php_end: Close::new(b"@endphp"),
        verbatim_end: Close::new(b"@endverbatim"),
        wasted: 0,
    };
    reader.read();
    reader.tokens
}

/// `@end…` の、`…` の部分。小文字。
fn ends(source: &[u8]) -> HashSet<Vec<u8>> {
    let found = memmem::find_iter(source, b"@end");
    found
        .map(|at| word(source, at + 4).to_ascii_lowercase())
        .collect()
}

/// `at` から続く、正規表現の `\w+`。
fn word(source: &[u8], at: usize) -> &[u8] {
    let rest = &source[at..];
    let length = rest.iter().take_while(|byte| is_word(**byte)).count();
    &rest[..length]
}

/// 属性の名前に使える文字か。
fn is_attribute(byte: u8) -> bool {
    is_word(byte) || b"-:.@%".contains(&byte)
}

/// `<x-slot:title>` は、囲んでいるコンポーネントに渡す中身。
fn is_slot(name: &[u8]) -> bool {
    name == b"x-slot" || name.starts_with(b"x-slot:")
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// 開いているブロック。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    If,
    Loop,
    /// `@empty` の後も含む。
    Forelse,
    Switch,
}

/// 読んでいる所が、[`COMPONENTS`] のタグの中か。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Outside,
    /// 属性を引数にしている、`<x-…` のタグの中。
    Called,
    Inside,
    /// この引用符で囲んだ、属性の値の中。
    Quoted(u8),
}

/// 前から順に探す閉じ括弧。見つけた場所を覚え、ファイルの終わりまで何度も探さない。
struct Close {
    text: &'static [u8],
    found: Option<usize>,
}

impl Close {
    fn new(text: &'static [u8]) -> Self {
        Self {
            text,
            found: Some(0),
        }
    }

    /// `from` から後ろの、最初の場所。
    fn find(&mut self, source: &[u8], from: usize) -> Option<usize> {
        // 0 は、まだ探していないことも表す。どの閉じ括弧も、先頭には来ない。
        if self.found? < from.max(1) {
            self.found = memmem::find(&source[from..], self.text).map(|at| from + at);
        }
        self.found
    }
}

/// ディレクティブの名前（`@` を含む）の範囲。
#[derive(Clone, Copy)]
struct Name {
    start: usize,
    end: usize,
    /// 引数の `(` の位置。
    arguments: Option<usize>,
}

struct Reader<'a> {
    source: &'a [u8],
    /// 次に読む位置。
    at: usize,
    tokens: VecDeque<Token<'a>>,
    /// 外側から順に並べる。
    blocks: Vec<Block>,
    ends: HashSet<Vec<u8>>,
    tag: Tag,
    /// 読んでいるタグが、`<x-slot>` でない `<x-…`。
    is_component: bool,
    echo_end: Close,
    raw_end: Close,
    comment_end: Close,
    php_end: Close,
    verbatim_end: Close,
    /// 読んでから捨てた字句の数。
    wasted: usize,
}

impl<'a> Reader<'a> {
    fn read(&mut self) {
        while self.at < self.source.len() {
            if self.tag == Tag::Outside {
                let rest = &self.source[self.at..];
                let Some(next) = memchr3(b'<', b'{', b'@', rest) else {
                    break;
                };
                self.at += next;
            }
            if self.tag == Tag::Called {
                self.argument();
                continue;
            }
            let at = self.at;
            let rest = &self.source[at..];
            match rest[0] {
                b'<' if is_php(rest) => self.raw_php(),
                b'<' if rest.starts_with(b"</x-") => self.closing(),
                b'<' if COMPONENTS.iter().any(|tag| rest.starts_with(tag)) => {
                    self.tag = Tag::Inside;
                    self.at += 1;
                    self.component();
                }
                b'{' if rest.starts_with(b"{{--") => self.comment(),
                b'{' if rest.starts_with(b"{{") || rest.starts_with(b"{!!") => self.echo(),
                b'@' if at == 0 || !is_word(self.source[at - 1]) => self.directive(),
                byte => {
                    self.at += 1;
                    self.attribute(byte);
                }
            }
        }
        if self.tag == Tag::Called {
            self.end_call();
        }
        while self.blocks.pop().is_some() {
            self.mark(T::RightBrace, self.source.len());
        }
    }

    fn push(&mut self, kind: T, start: usize, end: usize) {
        self.tokens.push_back(Token {
            kind,
            start: position(start),
            value: &self.source[start..end],
        });
    }

    /// 対応する文字のない字句。
    fn mark(&mut self, kind: T, at: usize) {
        self.push(kind, at, at);
    }

    /// `start` から `end` までを、PHP として読む。
    fn php(&mut self, start: usize, end: usize) {
        let input = Input::anchored_at(FILE, &self.source[start..end], position(start));
        let mut lexer = Lexer::scripting(input, LexerSettings::default());
        while let Some(token) = next(&mut lexer) {
            self.tokens.push_back(token);
        }
    }

    /// `at` のある行の終わり。
    fn line_end(&self, at: usize) -> usize {
        memchr(b'\n', &self.source[at..]).map_or(self.source.len(), |length| at + length)
    }

    /// `<?php … ?>` と `<?= … ?>`。
    fn raw_php(&mut self) {
        let input = Input::anchored_at(FILE, &self.source[self.at..], position(self.at));
        let mut lexer = Lexer::new(input, LexerSettings::default());
        self.at = self.source.len();
        while let Some(token) = next(&mut lexer) {
            match token.kind {
                // 残すと、すぐ後ろに `use` 文を足せることになる。Blade には PHP の始まりが何度もあり、
                // 前の部分には効かない。
                T::OpenTag => continue,
                T::CloseTag => {
                    self.at = end_of(&token);
                    self.tokens.push_back(token);
                    return;
                }
                _ => self.tokens.push_back(token),
            }
        }
        self.mark(T::Semicolon, self.at);
    }

    fn comment(&mut self) {
        let start = self.at;
        self.at = match self.comment_end.find(self.source, start + 4) {
            Some(end) => end + 4,
            None => self.line_end(start),
        };
        self.push(T::MultiLineComment, start, self.at);
    }

    /// `{{ … }}`・`{{{ … }}}`・`{!! … !!}`。
    fn echo(&mut self) {
        let start = self.at;
        let rest = &self.source[start..];
        let is_raw = rest.starts_with(b"{!!");
        let width = if is_raw || rest.starts_with(b"{{{") {
            3
        } else {
            2
        };
        let inside = start + width;
        let close = self.echo_close(inside, is_raw);
        let end = close.unwrap_or_else(|| self.line_end(inside));
        let first = self.tokens.len();
        self.push(T::Echo, start, inside);
        self.php(inside, end);
        let mut written = self.tokens.range(first + 1..);
        if written.all(|token| token.kind.is_trivia()) {
            self.tokens.truncate(first);
        } else {
            self.mark(T::Semicolon, end);
        }
        self.at = close.map_or(end, |close| (close + width).min(self.source.len()));
    }

    /// `inside` から始まる中身の終わり。次の `{{` より後ろなら、書きかけで閉じていない。
    fn echo_close(&mut self, inside: usize, is_raw: bool) -> Option<usize> {
        let (close, open): (_, &[u8]) = if is_raw {
            (&mut self.raw_end, b"{!!")
        } else {
            (&mut self.echo_end, b"{{")
        };
        let end = close.find(self.source, inside)?;
        memmem::find(&self.source[inside..end], open)
            .is_none()
            .then_some(end)
    }

    /// `at` から続く、`<x-…` の名前。
    fn component_name(&self, at: usize) -> &'a [u8] {
        let rest = &self.source[at..];
        let is_name = |byte: &u8| is_word(*byte) || b"-.:".contains(byte);
        &rest[..rest.iter().take_while(|byte| is_name(byte)).count()]
    }

    /// `<x-alert` の名前。`-` を含むので、本物の関数と混ざらない。
    fn component(&mut self) {
        let start = self.at;
        let name = self.component_name(start);
        self.is_component = name.starts_with(b"x-") && !is_slot(name);
        if !name.starts_with(b"x-") {
            return;
        }
        self.at += name.len();
        self.push(T::Identifier, start, self.at);
        self.mark(T::LeftParenthesis, self.at);
        self.tag = Tag::Called;
    }

    /// `</x-alert`。
    fn closing(&mut self) {
        let start = self.at + 1;
        let name = self.component_name(start + 1);
        self.at = start + 1 + name.len();
        self.tag = Tag::Inside;
        self.is_component = false;
        if !is_slot(name) {
            self.call(start, self.at);
        }
    }

    /// 引数のない呼び出し。
    fn call(&mut self, start: usize, end: usize) {
        self.push(T::Identifier, start, end);
        self.mark(T::LeftParenthesis, end);
        self.end_call();
    }

    fn end_call(&mut self) {
        self.mark(T::RightParenthesis, self.at);
        self.mark(T::Semicolon, self.at);
    }

    /// タグの終わりの `>`。
    fn end_tag(&mut self) {
        let end = self.at;
        self.tag = Tag::Outside;
        if self.is_component && self.source[..end].ends_with(b"/") {
            self.call(end - 1, end);
        }
        self.at = end + 1;
    }

    /// 属性ではないものがあるので、残りは 1 つずつの文として読む。どの属性を渡すかは分からないので、
    /// `...[]` を渡す。
    fn give_up_arguments(&mut self) {
        for kind in [T::DotDotDot, T::LeftBracket, T::RightBracket] {
            self.mark(kind, self.at);
        }
        self.end_call();
        self.tag = Tag::Inside;
    }

    /// 引数にしているタグの、次の属性。
    fn argument(&mut self) {
        let at = self.at;
        let rest = &self.source[at..];
        match rest[0] {
            b'>' => {
                // `/` は、呼び出しの後の字句になる。
                let is_closed = self.source[..at].ends_with(b"/");
                self.at -= usize::from(is_closed);
                self.end_call();
                self.at = at;
                self.end_tag();
            }
            b'{' if rest.starts_with(b"{{--") => self.comment(),
            b'{' if rest.starts_with(b"{{") => self.spread(),
            b'<' | b'{' | b'"' | b'\'' => self.give_up_arguments(),
            b'@' => {
                let name = word(self.source, at + 1);
                let end = at + 1 + name.len();
                let mut spaces = self.source[end..].iter();
                let spaces = spaces.position(|byte| !b" \t".contains(byte)).unwrap_or(0);
                let open = end + spaces;
                if name.is_empty() {
                    self.give_up_arguments();
                } else if self.source.get(open) != Some(&b'(') {
                    self.named();
                } else if [&b"class"[..], b"style"].contains(&name) {
                    self.push(T::Identifier, at, end);
                    self.arguments(open);
                    self.mark(T::Comma, self.at);
                } else {
                    self.give_up_arguments();
                }
            }
            b':' if rest.get(1) == Some(&b'$') => {
                let end = at + 2 + word(self.source, at + 2).len();
                self.at = end;
                self.php(at + 1, end);
                self.mark(T::Comma, end);
            }
            byte if is_attribute(byte) => self.named(),
            _ => self.at += 1,
        }
    }

    /// `{{ $attributes }}`。
    fn spread(&mut self) {
        let inside = self.at + 2;
        let close = self.echo_close(inside, false);
        let end = close.unwrap_or_else(|| self.line_end(inside));
        if !self.is_blank(inside, end) {
            self.mark(T::DotDotDot, inside);
            self.php(inside, end);
            self.mark(T::Comma, end);
        }
        self.at = close.map_or(end, |close| close + 2);
    }

    /// `name="…"`・`:name="式"`・`name`。
    fn named(&mut self) {
        let start = self.at;
        let rest = &self.source[start..];
        let is_bound = rest[0] == b':' && rest.get(1) != Some(&b':');
        let start = start + usize::from(is_bound);
        let rest = &self.source[start..];
        let end = start + rest.iter().take_while(|byte| is_attribute(**byte)).count();
        if start == end {
            self.at = end;
            return;
        }
        let value = (self.source.get(end) == Some(&b'=')).then_some(end + 1);
        let quote = value.and_then(|value| self.source.get(value).copied());
        let quote = quote.filter(|byte| b"\"'".contains(byte));
        let mut echoes = Vec::new();
        let mut close = None;
        if let (Some(value), Some(quote)) = (value, quote) {
            let inside = value + 1;
            close = if is_bound {
                memchr(quote, &self.source[inside..]).map(|length| inside + length)
            } else {
                self.quoted(inside, quote, &mut echoes)
            };
            if close.is_none() && !is_bound {
                // 閉じていない。
                self.at = value;
                self.give_up_arguments();
                return;
            }
        }
        self.push(T::Identifier, start, end);
        self.mark(T::Colon, end);
        self.at = match (value, quote) {
            (None, _) => {
                self.mark(T::True, end);
                end
            }
            (Some(value), None) => {
                let rest = self.source[value..].iter();
                let is_value = |byte: &&u8| !byte.is_ascii_whitespace() && **byte != b'>';
                let end = value + rest.take_while(is_value).count();
                self.text(value, end, &[]);
                end
            }
            (Some(value), Some(_)) if is_bound => {
                let end = close.unwrap_or_else(|| self.line_end(value + 1));
                if self.is_blank(value + 1, end) {
                    self.mark(T::Null, end);
                } else {
                    self.php(value + 1, end);
                }
                close.map_or(end, |close| close + 1)
            }
            (Some(value), Some(_)) => {
                let end = close.map_or(value, |close| close + 1);
                if echoes.is_empty() {
                    self.push(T::LiteralString, value, end);
                } else {
                    self.text(value, end, &echoes);
                }
                end
            }
        };
        self.mark(T::Comma, self.at);
    }

    /// 引用符の閉じる位置。中の `{{ … }}` の中身を `echoes` に入れる。
    fn quoted(
        &mut self,
        inside: usize,
        quote: u8,
        echoes: &mut Vec<(usize, usize)>,
    ) -> Option<usize> {
        let mut at = inside;
        loop {
            at += memchr2(quote, b'{', &self.source[at..])?;
            let rest = &self.source[at..];
            if rest[0] == quote {
                return Some(at);
            }
            let is_raw = rest.starts_with(b"{!!");
            if !is_raw && (!rest.starts_with(b"{{") || rest.starts_with(b"{{--")) {
                at += 1;
                continue;
            }
            let width = 2 + usize::from(is_raw);
            let close = self.echo_close(at + width, is_raw)?;
            echoes.push((at + width, close));
            at = close + width;
        }
    }

    /// 文字列の値。`echoes` は、中に書いた式。
    fn text(&mut self, start: usize, end: usize, echoes: &[(usize, usize)]) {
        self.mark(T::StringCast, start);
        self.mark(T::LeftParenthesis, start);
        let mut is_empty = true;
        for &(start, end) in echoes {
            if self.is_blank(start, end) {
                continue;
            }
            if !is_empty {
                self.mark(T::Dot, start);
            }
            is_empty = false;
            self.mark(T::LeftParenthesis, start);
            self.php(start, end);
            self.mark(T::RightParenthesis, end);
        }
        if is_empty {
            self.mark(T::Null, start);
        }
        self.mark(T::RightParenthesis, end);
    }

    fn is_blank(&self, start: usize, end: usize) -> bool {
        self.source[start..end].iter().all(u8::is_ascii_whitespace)
    }

    /// タグの中の `byte` を読んだ後。
    fn attribute(&mut self, byte: u8) {
        if (self.tag, byte) == (Tag::Inside, b'>') {
            self.at -= 1;
            self.end_tag();
            return;
        }
        self.tag = match (self.tag, byte) {
            (Tag::Inside, b'"' | b'\'') => Tag::Quoted(byte),
            (Tag::Quoted(quote), _) if quote == byte => Tag::Inside,
            (Tag::Inside, b':') if self.source[self.at - 2].is_ascii_whitespace() => {
                self.bound();
                Tag::Inside
            }
            (tag, _) => tag,
        };
    }

    /// `:name="式"` か `:$name` の、`:` の後ろ。
    fn bound(&mut self) {
        let start = self.at;
        let rest = &self.source[start..];
        if rest.first() == Some(&b'$') {
            let end = start + 1 + word(self.source, start + 1).len();
            self.value(start, end);
            self.at = end;
            return;
        }
        let length = rest.iter().take_while(|byte| is_attribute(**byte)).count();
        // `::name` は、Alpine などに渡す `:name` の書き方。
        let is_escaped = rest.first() == Some(&b':');
        self.at += length;
        let [b'=', quote @ (b'"' | b'\''), ..] = rest[length..] else {
            return;
        };
        let inside = start + length + 2;
        let close = memchr(quote, &self.source[inside..]).map(|length| inside + length);
        let end = close.unwrap_or_else(|| self.line_end(inside));
        if !is_escaped {
            self.value(inside, end);
        }
        self.at = close.map_or(end, |close| close + 1);
    }

    /// 式 1 つの文。
    fn value(&mut self, start: usize, end: usize) {
        if self.is_blank(start, end) {
            return;
        }
        self.php(start, end);
        self.mark(T::Semicolon, end);
    }

    fn directive(&mut self) {
        let start = self.at;
        let rest = &self.source[start + 1..];
        if rest.starts_with(b"@") {
            // `@@if` は、文字どおりの `@if`。
            self.at += 2 + word(self.source, start + 2).len();
            return;
        }
        if rest.starts_with(b"{{") || rest.starts_with(b"{!!") {
            let is_raw = rest.starts_with(b"{!!");
            let close = self.echo_close(start + 3 + usize::from(is_raw), is_raw);
            self.at = close.unwrap_or(start + 3);
            return;
        }
        let mut end = start + 1 + word(self.source, start + 1).len();
        if self.source[end..].starts_with(b"::") {
            end += 2 + word(self.source, end + 2).len();
        }
        self.at = end;
        let spaces = self.source[end..].iter();
        let open = end + spaces.take_while(|byte| b" \t".contains(byte)).count();
        let name = Name {
            start,
            end,
            arguments: (self.source.get(open) == Some(&b'(')).then_some(open),
        };
        let written = self.source[start + 1..end].to_ascii_lowercase();
        self.compile(&written, name);
    }

    fn compile(&mut self, written: &[u8], name: Name) {
        let top = self.blocks.last().copied();
        match (written, name.arguments) {
            (b"", _) => {}
            (b"php", None) => self.php_block(),
            (b"php", Some(open)) => {
                self.arguments(open);
                self.mark(T::Semicolon, self.at);
            }
            (b"verbatim", _) => {
                if let Some(end) = self.verbatim_end.find(self.source, self.at) {
                    self.at = end + self.verbatim_end.text.len();
                }
            }
            (b"use", Some(open)) => self.import(name, open),
            (b"if", Some(open)) => self.block(T::If, name, open, Block::If),
            (b"for", Some(open)) => self.block(T::For, name, open, Block::Loop),
            (b"foreach", Some(open)) => self.block(T::Foreach, name, open, Block::Loop),
            (b"forelse", Some(open)) => self.block(T::Foreach, name, open, Block::Forelse),
            (b"while", Some(open)) => self.block(T::While, name, open, Block::Loop),
            (b"switch", Some(open)) => self.block(T::Switch, name, open, Block::Switch),
            (b"unless", Some(open)) => {
                self.push(T::If, name.start, name.end);
                self.mark(T::LeftParenthesis, name.end);
                self.mark(T::Bang, name.end);
                self.arguments(open);
                self.mark(T::RightParenthesis, self.at);
                self.open(Block::If);
            }
            (b"isset", Some(_)) => self.branch(T::If, T::Isset, name),
            (b"empty", Some(_)) => self.branch(T::If, T::Empty, name),
            (b"empty", None) if top == Some(Block::Forelse) => {
                self.blocks.pop();
                self.mark(T::RightBrace, name.start);
                self.branch(T::If, T::Identifier, name);
                self.blocks.pop();
                self.blocks.push(Block::Forelse);
            }
            (b"elseif", Some(open)) if top == Some(Block::If) => {
                self.blocks.pop();
                self.mark(T::RightBrace, name.start);
                self.block(T::ElseIf, name, open, Block::If);
            }
            (b"else", _) if top == Some(Block::If) => {
                self.mark(T::RightBrace, name.start);
                self.push(T::Else, name.start, name.end);
                self.mark(T::LeftBrace, name.end);
            }
            // `@elsecan` や、`Blade::if` で作ったもの。
            (written, _) if written.starts_with(b"else") && top == Some(Block::If) => {
                self.blocks.pop();
                self.mark(T::RightBrace, name.start);
                self.branch(T::ElseIf, T::Identifier, name);
            }
            (b"case", Some(open)) if top == Some(Block::Switch) => {
                self.push(T::Case, name.start, name.end);
                self.arguments(open);
                self.mark(T::Colon, self.at);
            }
            (b"default", None) if top == Some(Block::Switch) => {
                self.push(T::Default, name.start, name.end);
                self.mark(T::Colon, name.end);
            }
            (b"break", _) => self.leave(T::Break, name),
            (b"continue", _) => self.leave(T::Continue, name),
            (b"unset", Some(open)) => {
                self.push(T::Unset, name.start, name.end);
                self.arguments(open);
                self.mark(T::Semicolon, self.at);
            }
            (written, _) => match written.strip_prefix(b"end") {
                Some(closed) => self.close(closed),
                None => self.other(written, name),
            },
        }
    }

    /// 決まった読み方のないディレクティブ。
    fn other(&mut self, written: &[u8], name: Name) {
        let is_known = CALLS.contains(&written) || SECTIONS.contains(&written);
        let is_branch = BRANCHES.contains(&written)
            // `@session` は、`@endsession` があるときだけ中身を持つ。`Blade::if` で作ったものも同じ。
            || !SECTIONS.contains(&written) && self.ends.contains(written);
        if is_branch {
            self.branch(T::If, T::Identifier, name);
            return;
        }
        let Some(open) = name.arguments else {
            return;
        };
        if !is_known && self.wasted > MAX_WASTED {
            return;
        }
        let first = self.tokens.len();
        self.push(T::Identifier, name.start, name.end);
        self.arguments(open);
        self.mark(T::Semicolon, self.at);
        // CSS の `@media (…)` などは PHP でない。作ったディレクティブなら、PHP の値を渡していることが多い。
        let is_php = |token: &Token| matches!(token.kind, T::Variable | T::ColonColon);
        if !is_known && !self.tokens.range(first..).any(is_php) {
            self.wasted += self.tokens.len() - first;
            self.tokens.truncate(first);
            self.at = name.end;
        }
    }

    /// `@php … @endphp`。
    fn php_block(&mut self) {
        let start = self.at;
        let end = self.php_end.find(self.source, start);
        self.php(start, end.unwrap_or(self.source.len()));
        self.at = end.map_or(self.source.len(), |end| end + self.php_end.text.len());
        if let Some(end) = end {
            self.push(T::CloseTag, end, self.at);
        } else {
            self.mark(T::Semicolon, self.at);
        }
    }

    /// `@if(…)` のように、PHP の同じ文になるもの。
    fn block(&mut self, kind: T, name: Name, open: usize, block: Block) {
        self.push(kind, name.start, name.end);
        self.arguments(open);
        self.open(block);
    }

    /// `if (called(…)) {`。`called` は、ディレクティブの名前を値とする字句の種類。
    fn branch(&mut self, keyword: T, called: T, name: Name) {
        self.mark(keyword, name.start);
        self.mark(T::LeftParenthesis, name.start);
        self.push(called, name.start, name.end);
        if let Some(open) = name.arguments {
            self.arguments(open);
        }
        self.mark(T::RightParenthesis, self.at);
        self.open(Block::If);
    }

    fn open(&mut self, block: Block) {
        self.mark(T::LeftBrace, self.at);
        self.blocks.push(block);
    }

    /// `@end…` の、`…` が `closed` のもの。閉じ忘れた内側のブロックも閉じる。
    fn close(&mut self, closed: &[u8]) {
        if closed == b"php" || SECTIONS.contains(&closed) {
            return;
        }
        let block = match closed {
            b"for" | b"foreach" | b"while" => Block::Loop,
            b"forelse" => Block::Forelse,
            b"switch" => Block::Switch,
            _ => Block::If,
        };
        let Some(outer) = self.blocks.iter().rposition(|open| *open == block) else {
            return;
        };
        for _ in outer..self.blocks.len() {
            self.mark(T::RightBrace, self.at);
        }
        self.blocks.truncate(outer);
    }

    /// `@break`・`@break(2)`・`@break($condition)`。
    fn leave(&mut self, kind: T, name: Name) {
        let Some(open) = name.arguments else {
            self.push(kind, name.start, name.end);
            self.mark(T::Semicolon, name.end);
            return;
        };
        let first = self.tokens.len();
        self.push(T::If, name.start, name.end);
        self.arguments(open);
        let mut written = self.tokens.range(first + 1..).map(|token| token.kind);
        let is_level = written.all(|kind| {
            let is_parenthesis = matches!(kind, T::LeftParenthesis | T::RightParenthesis);
            is_parenthesis || kind == T::LiteralInteger || kind.is_trivia()
        });
        if is_level {
            self.tokens[first].kind = kind;
        } else {
            self.mark(kind, self.at);
        }
        self.mark(T::Semicolon, self.at);
    }

    /// `@use('App\Models\Post', 'Alias')`。
    fn import(&mut self, name: Name, open: usize) {
        let first = self.tokens.len();
        self.arguments(open);
        let is_closed = self
            .tokens
            .back()
            .is_some_and(|last| !last.value.is_empty());
        self.tokens.truncate(first);
        let close = self.at - usize::from(is_closed);
        self.push(T::Use, name.start, name.end);
        let inside = &self.source[open + 1..close];
        let comma = memchr(b',', inside).filter(|_| memchr(b'{', inside).is_none());
        let path = comma.map_or(close, |comma| open + 1 + comma);
        self.unquoted(open + 1, path);
        if path < close {
            self.push(T::As, path, path + 1);
            self.unquoted(path + 1, close);
        }
        self.push(T::Semicolon, close, self.at);
    }

    /// 文字列の中身を、PHP として読む。
    fn unquoted(&mut self, mut start: usize, mut end: usize) {
        let is_around = |byte: u8| byte.is_ascii_whitespace() || byte == b'"' || byte == b'\'';
        while start < end && is_around(self.source[start]) {
            start += 1;
        }
        while start < end && is_around(self.source[end - 1]) {
            end -= 1;
        }
        self.php(start, end);
    }

    /// `open` の `(` から、対になる `)` までを読む。閉じていなければ、行の終わりまでとして `)` を補う。
    fn arguments(&mut self, open: usize) {
        let first = self.tokens.len();
        if self.wasted <= MAX_WASTED {
            if let Some(end) = balanced(self.source, open, |token| self.tokens.push_back(token)) {
                self.at = end;
                return;
            }
            self.wasted += self.tokens.len() - first;
        }
        self.tokens.truncate(first);
        self.at = self.line_end(open);
        self.php(open, self.at);
        let mut depth = 0_usize;
        for token in self.tokens.range(first..) {
            match token.kind {
                T::LeftParenthesis => depth += 1,
                T::RightParenthesis => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        for _ in 0..depth {
            self.mark(T::RightParenthesis, self.at);
        }
    }
}

/// `open` の `(` と対になる `)` の終わり。PHP の式に出てこないものがあれば、閉じていない。読んだ字句を
/// `seen` に渡す。
pub(crate) fn balanced<'a>(
    source: &'a [u8],
    open: usize,
    mut seen: impl FnMut(Token<'a>),
) -> Option<usize> {
    let input = Input::anchored_at(FILE, &source[open..], position(open));
    let mut lexer = Lexer::scripting(input, LexerSettings::default());
    let mut depth = 0_usize;
    let mut previous: Option<Token> = None;
    while let Some(Ok(token)) = lexer.advance() {
        let touched = previous.filter(|before| end_of(before) == token.start.offset as usize);
        match (touched.map(|token| token.kind), token.kind) {
            (_, T::CloseTag)
            | (Some(T::LeftBrace), T::LeftBrace)
            | (Some(T::LessThan), T::Slash) => return None,
            (Some(T::LeftBrace), T::Bang)
                if source[token.start.offset as usize..].starts_with(b"!!") =>
            {
                return None;
            }
            (_, T::LeftParenthesis) => depth += 1,
            (_, T::RightParenthesis) => depth -= 1,
            _ => {}
        }
        seen(token);
        if depth == 0 {
            return Some(end_of(&token));
        }
        previous = Some(token);
    }
    None
}

/// `start` の `<?php` か `<?=` の後ろの、`?>` の範囲。閉じていなければ `None`。
pub(crate) fn island_end(source: &[u8], start: usize) -> Option<(usize, usize)> {
    let input = Input::anchored_at(FILE, &source[start..], position(start));
    let mut lexer = Lexer::new(input, LexerSettings::default());
    while let Some(token) = next(&mut lexer) {
        if token.kind == T::CloseTag {
            let at = token.start.offset as usize;
            return Some((at, at + 2));
        }
    }
    None
}

const FILE: FileId = FileId::zero();

fn position(at: usize) -> Position {
    Position::new(u32::try_from(at).unwrap_or(u32::MAX))
}

fn end_of(token: &Token) -> usize {
    token.start.offset as usize + token.value.len()
}

/// `<?xml` などは、PHP の始まりとみなさない。
pub(crate) fn is_php(rest: &[u8]) -> bool {
    let is_open = rest
        .get(..5)
        .is_some_and(|tag| tag.eq_ignore_ascii_case(b"<?php"));
    is_open || rest.starts_with(b"<?=")
}

/// 次の字句。読めないものは飛ばす。
fn next<'a>(lexer: &mut Lexer<'a>) -> Option<Token<'a>> {
    loop {
        let before = lexer.current_position();
        match lexer.advance()? {
            Ok(token) => return Some(token),
            Err(_) if lexer.current_position() == before => return None,
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use mago_allocator::LocalArena;

    use super::*;
    use crate::parse::Syntax;

    /// 字句を、空白で区切って並べたもの。長さ 0 の字句は、種類の記号で書く。
    fn read(source: &str) -> String {
        let written = tokens(source.as_bytes()).into_iter().filter_map(|token| {
            let start = token.start.offset as usize;
            let value = str::from_utf8(token.value).unwrap();
            assert_eq!(&source[start..start + value.len()], value, "{source}");
            let mark = match token.kind {
                T::Whitespace => return None,
                T::If => "if",
                T::ElseIf => "elseif",
                T::Else => "else",
                T::LeftParenthesis => "(",
                T::RightParenthesis => ")",
                T::LeftBrace => "{",
                T::RightBrace => "}",
                T::Semicolon => ";",
                T::Colon => ":",
                T::Bang => "!",
                T::Break => "break",
                T::Comma => ",",
                T::DotDotDot => "...",
                T::LeftBracket => "[",
                T::RightBracket => "]",
                T::StringCast => "(string)",
                T::Dot => ".",
                T::True => "true",
                T::Null => "null",
                _ => value,
            };
            Some(mark.to_owned())
        });
        written.collect::<Vec<_>>().join(" ")
    }

    fn assert_reads(cases: &[(&str, &str)]) {
        for (source, expected) in cases {
            assert_eq!(read(source), *expected, "{source}");
            let arena = LocalArena::new();
            let program = Syntax::Blade(view("a")).parse(&arena, source.as_bytes());
            assert!(program.errors.is_empty(), "{source}: {:?}", program.errors);
        }
    }

    #[test]
    fn echoes_are_statements() {
        assert_reads(&[
            ("<p>{{ $a }}</p>", "{{ $a ;"),
            ("{!! $a !!}{{{ $b }}}", "{!! $a ; {{{ $b ;"),
            ("{{ $a\n  ->b }}", "{{ $a -> b ;"),
            ("a {{ }} b", ""),
            ("{{-- $a --}}{{ $b }}", "{{-- $a --}} {{ $b ;"),
            ("@{{ $a }} @{!! $b !!} {{ $c }}", "{{ $c ;"),
            ("<?php $a = 1 ?>{{ $a }}", "$a = 1 ?> {{ $a ;"),
            ("<?= $a ?>", "<?= $a ?>"),
            ("<?xml version=\"1.0\"?>{{ $a }}", "{{ $a ;"),
            (
                "@verbatim {{ $a }} @if($b) @endverbatim {{ $c }}",
                "{{ $c ;",
            ),
        ]);
    }

    #[test]
    fn directives_become_control_structures() {
        assert_reads(&[
            (
                "@if($a) x @elseif ($b) y @else z @endif",
                "if ( $a ) { } elseif ( $b ) { } else { }",
            ),
            ("@unless($a) @endunless", "if ( ! ( $a ) ) { }"),
            ("@isset($a) @endisset", "if ( @isset ( $a ) ) { }"),
            ("@empty($a) @endempty", "if ( @empty ( $a ) ) { }"),
            (
                "@foreach($a as $k => $b) {{ $b }} @endforeach",
                "@foreach ( $a as $k => $b ) { {{ $b ; }",
            ),
            (
                "@forelse($a as $b) x @empty y @endforelse",
                "@forelse ( $a as $b ) { } if ( @empty ) { }",
            ),
            (
                "@for($i = 0; $i < 3; $i++) @break($i > 1) @break @endfor",
                "@for ( $i = 0 ; $i < 3 ; $i ++ ) { if ( $i > 1 ) break ; break ; }",
            ),
            (
                "@switch($a) @case(1) x @break @default y @endswitch",
                "@switch ( $a ) { @case ( 1 ) : break ; @default : }",
            ),
            (
                "@while(true) @continue(1) @endwhile",
                "@while ( true ) { @continue ( 1 ) ; }",
            ),
        ]);
    }

    #[test]
    fn other_directives_are_calls() {
        assert_reads(&[
            (
                "@can('a', $b) x @elsecan('c') @endcan",
                "if ( @can ( 'a' , $b ) ) { } elseif ( @elsecan ( 'c' ) ) { }",
            ),
            ("@auth x @else y @endauth", "if ( @auth ) { } else { }"),
            (
                "@hasSection('a') x @endif",
                "if ( @hasSection ( 'a' ) ) { }",
            ),
            ("@admin x @endadmin", "if ( @admin ) { }"),
            (
                "@section('a') {{ $b }} @endsection",
                "@section ( 'a' ) ; {{ $b ;",
            ),
            (
                "@include('a', ['b' => $c])",
                "@include ( 'a' , [ 'b' => $c ] ) ;",
            ),
            ("@money($a) @csrf", "@money ( $a ) ;"),
            ("@media (max-width: 9px) { a { b: c } }", ""),
            ("a@if.com @@if($a) @click=\"b($c)\"", ""),
            (
                "@php $a = 1 @endphp @php($b = 2)",
                "$a = 1 @endphp ( $b = 2 ) ;",
            ),
            (
                "@use('App\\A') @use(\"App\\B\", 'C')",
                "@use App\\A ; @use App\\B , C ;",
            ),
            ("@use('App\\{A, B}')", "@use App \\ { A , B } ;"),
            ("@use('function App\\a')", "@use function App\\a ;"),
        ]);
    }

    #[test]
    fn only_components_have_bound_attributes() {
        assert_reads(&[
            (
                "<x-a :b=\"$c->d()\" :$e ::f=\"g\" h=\"i > {{ $j }}\" :k='$l' /> :m=\"$n\"",
                "x-a ( b : $c -> d ( ) , $e , ::f : \"g\" , h : (string) ( ( $j ) ) , \
                 k : $l , ) ; / ( ) ;",
            ),
            (
                "<x-a.b c d=e f='' {{ $attributes->g() }} @class(['h' => $i]) @click=\"j\">",
                "x-a.b ( c : true , d : (string) ( null ) , f : '' , \
                 ... $attributes -> g ( ) , @class ( [ 'h' => $i ] ) , \
                 @click : \"j\" , ) ;",
            ),
            (
                "<x-a b=\"{{ $c }} {!! $d !!}\"><x-slot:e></x-slot></x-a>",
                "x-a ( b : (string) ( ( $c ) . ( $d ) ) , ) ; x-slot:e ( ) ; /x-a ( ) ;",
            ),
            (
                "<x-a :b=\"$c\" @if($d) :e=\"$f\" @endif />",
                "x-a ( b : $c , ... [ ] ) ; if ( $d ) { $f ; } / ( ) ;",
            ),
            ("<div :a=\"b\"><livewire:c :d=\"$e\">", "$e ;"),
        ]);
    }

    #[test]
    fn unfinished_parts_end_with_the_line() {
        for (source, expected) in [
            ("{{ $a->\n<p>{{ $b }}", "{{ $a -> ; {{ $b ;"),
            ("@if($a->\n</p>{{ $b }} @endif", "if ( $a -> ) { {{ $b ; }"),
            (
                "@if($a) @foreach($b as $c) @endif",
                "if ( $a ) { @foreach ( $b as $c ) { } }",
            ),
            ("@if($a)", "if ( $a ) { }"),
            ("@endif @else @endforeach @case(1) @", ""),
            ("<x-a :b=\"$c->\n", "x-a ( b : $c -> , ) ;"),
        ] {
            assert_eq!(read(source), expected, "{source}");
        }
    }

    #[test]
    fn known_directives_are_offered() {
        let offered: Vec<_> = DIRECTIVES.map(str::to_ascii_lowercase).into();
        for known in BRANCHES.iter().chain(&SECTIONS).chain(&CALLS) {
            let known = str::from_utf8(known).unwrap();
            assert!(offered.iter().any(|name| name == known), "{known}");
        }
    }

    #[test]
    fn every_prefix_can_be_read() {
        let source = "<x-a :b=\"$c\" @class(['d' => $e])>{{-- f --}}@{{ g }}{!! $h !!}@{!! i !!}\
            @use('A\\B', 'C')@php /** @var D $e */ @endphp<?php f(\"$g {$h[1]}\") ?>@@if(@if($i['j'])\
            @forelse($k as $l)@break(2)@empty @endforelse@endif@money($m)@switch($n)@case('あ')@endswitch";
        for (end, _) in source.char_indices() {
            read(&source[..end]);
            read(&source[end..]);
        }
    }
}
