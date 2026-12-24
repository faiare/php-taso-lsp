//! テンプレートの木。どの文字列も、元のソースの一部を指す。

use super::cover::Cover;

/// 節の前にある空白。後のものほど広い。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Gap {
    None,
    /// `?>` のすぐ後の改行。PHP が取り除くので、出力には空白がない。空白を足せる所では [`Self::Line`] とみなす。
    Eaten,
    Space,
    Line,
    /// 空行。
    Blank,
}

#[derive(Debug)]
pub struct Child<'a> {
    pub gap: Gap,
    pub node: Node<'a>,
    /// 前の空白が、後ろの側と前の側のものとまとまるか。
    pub covers: [Cover; 2],
}

#[derive(Debug)]
pub struct Children<'a> {
    pub nodes: Vec<Child<'a>>,
    /// 最後の節の後ろ。空なら、中のすべて。
    pub end: Gap,
    /// 最後の節の後ろの空白が、後ろの側と前の側のものとまとまるか。
    pub end_covers: [Cover; 2],
}

#[derive(Debug)]
pub enum Node<'a> {
    /// 空白を含まない地の文。
    Word(&'a str),
    /// `{{ … }}`・`{!! … !!}`・`<?= … ?>`。
    Echo(Echo<'a>),
    /// `{{-- … --}}`。
    BladeComment(Comment<'a>),
    /// `<!-- … -->`。
    HtmlComment(Comment<'a>),
    /// `<!DOCTYPE html>` など。
    Declaration(&'a str),
    /// 流れを変えない `<?php … ?>`。
    Php(Island<'a>),
    /// `@php … @endphp` の中。
    PhpBlock(&'a str),
    /// `@verbatim … @endverbatim` の全体。
    Verbatim(&'a str),
    /// 中身を持たないディレクティブ。
    Directive(Directive<'a>),
    Block(Block<'a>),
    Element(Element<'a>),
    /// 対になる閉じタグが、同じブロックの中にないタグ。
    Opening(Tag<'a>),
    /// 対になるタグが、同じブロックの中にない閉じタグの名前。
    Closing(&'a str),
}

#[derive(Clone, Copy, Debug)]
pub struct Comment<'a> {
    pub text: &'a str,
    /// 複数行のものの、始まる行の字下げ。
    pub indent: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct Echo<'a> {
    pub open: &'a str,
    pub body: &'a str,
    pub close: &'a str,
}

/// `<?php … ?>`。
#[derive(Clone, Copy, Debug)]
pub struct Island<'a> {
    /// `<?php` と `?>` の間。
    pub body: &'a str,
    /// ファイルの終わりまで続くものは、`?>` がない。
    pub is_closed: bool,
    /// 何も出力しないと言える。
    pub is_silent: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Directive<'a> {
    /// `@` を含まない名前。
    pub name: &'a str,
    /// 外側の括弧を除いた引数。
    pub arguments: Option<&'a str>,
}

/// ブロックを始めるか、分けるか、終えるもの。
#[derive(Clone, Copy, Debug)]
pub enum Head<'a> {
    Blade(Directive<'a>),
    Php(Island<'a>),
}

/// `@if … @else … @endif` か、`<?php if (…): ?> … <?php endif; ?>`。
#[derive(Debug)]
pub struct Block<'a> {
    pub branches: Vec<Branch<'a>>,
    pub end: Head<'a>,
    /// 分ける所を 1 段深く並べる（`@switch` の `@case`）。
    pub is_switch: bool,
    /// 前と後ろの端に、隣の空白が表示に影響するものがあるか。
    pub touches: [bool; 2],
}

#[derive(Debug)]
pub struct Branch<'a> {
    pub head: Head<'a>,
    pub children: Children<'a>,
}

#[derive(Debug)]
pub struct Tag<'a> {
    /// 書かれたとおりの名前。`h{{ $level }}` や `style<?= $nonce ?>` のように、続けて書いた式も含む。
    pub name: &'a str,
    pub attributes: Vec<Attribute<'a>>,
    /// `/>` で終わる。
    pub is_closed: bool,
}

#[derive(Debug)]
pub enum Attribute<'a> {
    Plain {
        name: &'a str,
        value: Option<Value<'a>>,
    },
    Echo(Echo<'a>),
    Comment(&'a str),
    Directive(Directive<'a>),
    Php(Island<'a>),
}

#[derive(Debug)]
pub struct Value<'a> {
    /// 囲む引用符。
    pub quote: Option<char>,
    /// 書かれた順の中身。空の値では空。
    pub parts: Vec<Part<'a>>,
}

#[derive(Clone, Copy, Debug)]
pub enum Part<'a> {
    /// そのまま出力される文字。引数のないディレクティブ（`@endif` など）も含む。
    Text(&'a str),
    Echo(Echo<'a>),
    /// 引数のあるディレクティブ。
    Directive(Directive<'a>),
    /// `{{-- … --}}`・`@{{ … }}`・`<?php … ?>`。
    Other(&'a str),
}

#[derive(Debug)]
pub struct Element<'a> {
    pub tag: Tag<'a>,
    pub content: Content<'a>,
}

/// HTML として読まない中身。
#[derive(Clone, Copy, Debug)]
pub struct Raw<'a> {
    pub text: &'a str,
    /// 中の `{{ … }}` やディレクティブが、Blade のものか。
    pub is_blade: bool,
}

#[derive(Debug)]
pub enum Content<'a> {
    /// 閉じタグがない（`<br>`・`<x-icon />`）。
    Void,
    /// 空白を変えてはならないか、HTML でないもの（`<pre>`・`<script>`）。
    Raw(Raw<'a>),
    Children {
        children: Children<'a>,
        /// 閉じタグの名前。`<x-slot:title>` は、`</x-slot>` でも閉じられる。`<li>` などで省いてあれば空。
        close: &'a str,
    },
}
