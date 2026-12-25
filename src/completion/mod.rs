//! 書きかけの位置の候補と、引数の案内。
//!
//! 何を書けるかは、位置より前の字句だけから決める（[`place`]）。型と変数は、位置に印を差し込んだ
//! ソースを推論して得る（[`view`]）。

mod docblock;
mod frame;
mod keywords;
mod members;
mod names;
mod place;
mod signature;
mod view;

use std::sync::Arc;

use crate::blade::DIRECTIVES;
use crate::framework::Framework;
pub use crate::header::Edit;
use crate::header::Header;
use crate::index::Index;
use crate::infer::{KeyKind, SUPERGLOBALS, Symbol};
use crate::parse::{Syntax, TextRange};
use crate::types::Type;
use docblock::DocPlace;
use frame::Frames;
use members::{Access, members, named};
use names::{Names, Wanted, children, names};
pub(crate) use names::{importable, refer};
use place::{ClassUse, Left, What};
pub use signature::{Signature, signature};
use view::{Marked, Text};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Keyword,
    Variable,
    /// 引数の名前。
    Argument,
    Method,
    Property,
    Constant,
    EnumCase,
    Function,
    Class,
    Interface,
    Trait,
    Enum,
    Namespace,
    /// docblock のタグ。
    Tag,
    /// 設定やビューの名前。
    Key,
}

/// 候補 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub kind: ItemKind,
    /// 横に添える、完全な名前か型。
    pub detail: Option<String>,
    /// [`Completion::range`] に入れるもの。
    pub text: String,
    /// 足す `use` 文。
    pub import: Option<Edit>,
    /// 指すもの。
    pub symbol: Option<Symbol>,
    /// [`Signature::supplied`] と同じ。
    pub supplied: usize,
}

impl Item {
    pub(crate) fn new(label: &str, kind: ItemKind) -> Self {
        Self {
            label: label.to_owned(),
            kind,
            detail: None,
            text: label.to_owned(),
            import: None,
            symbol: None,
            supplied: 0,
        }
    }
}

/// 候補の一覧。出す順に並べてある。
#[derive(Debug, Default)]
pub struct Completion {
    /// 置き換える、打ちかけの語。
    pub range: TextRange,
    pub items: Vec<Item>,
    /// 多すぎて切った。続きを打てば、ほかの候補が出る。
    pub is_incomplete: bool,
    /// 文字列の中に書く。
    pub is_text: bool,
    /// `range` に、この種類の名前を書く。候補は、ファイルを読める [`crate::keys`] で作る。
    pub key: Option<KeyKind>,
    /// `range` に、テンプレートのこのコンポーネント（`<x-…>`）の属性の名前を書く。候補は [`crate::keys`] で作る。
    pub attribute_of: Option<String>,
}

/// 大文字と小文字を区別せずに、`prefix` で始まるか。
pub(crate) fn starts_with(name: &str, prefix: &str) -> bool {
    let start = name.as_bytes().get(..prefix.len());
    start.is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// `prefix` で始まる `name` の、並べる順。打った文字と同じもの、大文字と小文字も合うもの、合わないものの順。
pub(crate) fn closeness(name: &str, prefix: &str) -> impl Ord + Copy + use<> {
    (!name.starts_with(prefix), name.len() != prefix.len())
}

/// 型の書き方。分からなければ `None`。
fn written(r#type: &Type) -> Option<String> {
    r#type.is_defined().then(|| r#type.to_string())
}

fn keyword_items(keywords: &[&str], prefix: &str) -> Vec<Item> {
    let keywords = keywords.iter().filter(|name| starts_with(name, prefix));
    keywords
        .map(|name| Item::new(name, ItemKind::Keyword))
        .collect()
}

/// `source` の `offset` の候補。`index` には、`source` の宣言も入れておく。
#[must_use]
pub fn complete(index: &Index, syntax: Syntax, source: &str, offset: usize) -> Completion {
    let Some(marked) = Marked::new(syntax, source, offset) else {
        return Completion::default();
    };
    let place = marked.place();
    let request = Request {
        index,
        source,
        offset,
        marked: &marked,
        frames: &place.frames,
    };
    let written = &source[place.start..offset];
    let whole = |items| (written, items, false);
    let (word, items, is_incomplete) = match place.what {
        What::Nothing if let Some(written) = directive(syntax, &source[..offset]) => {
            let names = DIRECTIVES.iter().filter(|name| starts_with(name, written));
            let items = names.map(|name| Item::new(name, ItemKind::Keyword));
            (written, items.collect(), false)
        }
        What::Nothing => whole(Vec::new()),
        What::Attribute(component) => {
            return Completion {
                range: TextRange::at(place.start, written.len()),
                attribute_of: Some(component),
                ..Completion::default()
            };
        }
        What::Member => whole(request.members(Access::Object, written)),
        What::StaticMember(left) => whole(request.static_members(&left, written)),
        What::TraitMethod(name) => {
            let owner = request.named(&name);
            whole(members(index, &owner, Access::Trait, None, written))
        }
        What::StaticProperty => whole(request.members(Access::StaticProperty, written)),
        What::Variable => whole(request.variables(written)),
        What::Keywords(keywords) => whole(keyword_items(&keywords, written)),
        What::MagicMethod => whole(
            keywords::MAGIC_METHODS
                .iter()
                .filter(|name| starts_with(name, written))
                .map(|name| Item::new(name, ItemKind::Method))
                .collect(),
        ),
        What::Value {
            arguments,
            keywords,
        } => {
            let mut found = if arguments {
                request.named_arguments(written)
            } else {
                Vec::new()
            };
            let (word, (names, is_incomplete)) = request.names(Wanted::Value, written, &keywords);
            found.extend(names);
            (word, found, is_incomplete)
        }
        What::Class(r#use, keywords) => {
            let wanted = Wanted::Class(r#use);
            let (word, (names, is_incomplete)) = request.names(wanted, written, &keywords);
            (word, names, is_incomplete)
        }
        What::Import {
            kind,
            group,
            keywords,
        } => {
            let wanted = Wanted::import(kind);
            let (namespace, word) = split(written.trim_start_matches('\\'));
            let within: Vec<&str> = group.as_deref().into_iter().chain(namespace).collect();
            let (names, is_incomplete) = if within.is_empty() {
                let header = Header::default();
                let (mut names, is_incomplete) =
                    names(index, source, &header, wanted, word, &keywords, true);
                let (roots, _) = children(index, wanted, "", word);
                names.extend(roots.into_iter().filter(|r| r.kind == ItemKind::Namespace));
                (names, is_incomplete)
            } else {
                children(index, wanted, &within.join("\\"), word)
            };
            (word, names, is_incomplete)
        }
        What::Text => {
            let (range, key, member) = match marked.text(index, &place.frames) {
                Some(Text::Key(range, kind)) => (range, Some(kind), None),
                Some(Text::Member(range, role, class)) => (range, None, Some((role, class))),
                None => return Completion::default(),
            };
            let start = range.start as usize;
            let named =
                |(role, class): (_, Arc<str>)| named(index, role, &class, &source[start..offset]);
            return Completion {
                range: TextRange::at(start, offset - start),
                key,
                items: member.map_or_else(Vec::new, named),
                is_text: true,
                ..Completion::default()
            };
        }
        What::Docblock(written) => {
            let (word, items, is_incomplete) = request.documented(&written);
            let start = offset - word;
            (&source[start..offset], items, is_incomplete)
        }
    };
    Completion {
        range: TextRange::at(offset - word.len(), word.len()),
        items,
        is_incomplete,
        ..Completion::default()
    }
}

/// テンプレートの地の文で打ちかけの、`@` の後ろ。
fn directive(syntax: Syntax, before: &str) -> Option<&str> {
    let (outside, written) = before.rsplit_once('@').filter(|_| syntax.is_blade())?;
    let is_word = |letter: char| letter.is_alphanumeric() || letter == '_';
    // `a@b.com` と、文字どおりの `@@if`。
    let is_directive = !outside.ends_with(|letter| is_word(letter) || letter == '@');
    (is_directive && written.chars().all(is_word)).then_some(written)
}

/// 名前空間（なければ `None`）と、最後の名前。
fn split(written: &str) -> (Option<&str>, &str) {
    match written.rsplit_once('\\') {
        Some((namespace, last)) => (Some(namespace), last),
        None => (None, written),
    }
}

struct Request<'a> {
    index: &'a Index,
    source: &'a str,
    offset: usize,
    marked: &'a Marked,
    frames: &'a Frames<'a>,
}

impl Request<'_> {
    fn members(&self, access: Access, prefix: &str) -> Vec<Item> {
        let owner = self.marked.owner(self.index, self.frames);
        let from = self.frames.class();
        members(self.index, &owner, access, from.as_deref(), prefix)
    }

    fn static_members(&self, left: &Left, prefix: &str) -> Vec<Item> {
        let from = self.frames.class();
        // 名前だけで決まるものは、評価しない。
        let owner = match (left, &from) {
            (Left::Named(name), _) => self.named(name),
            (Left::Own, Some(class)) => Type::class(class),
            _ => self.marked.owner(self.index, self.frames),
        };
        let access = if *left == Left::Parent {
            Access::Parent
        } else {
            Access::Class
        };
        // クラスに付けた属性の中は、クラスの本体の外だが、`self` の非公開のメンバーも使える。
        let from = match left {
            Left::Own => owner.class_name().map(|class| class.to_string()),
            _ => from,
        };
        members(self.index, &owner, access, from.as_deref(), prefix)
    }

    /// 書かれた名前の指すクラス。
    fn named(&self, written: &str) -> Type {
        let name = self.marked.header().names.documented_class(written);
        let framework = Framework::of(self.index);
        let class = framework.class(&name);
        Type::class(class.map_or(&*name, |class| &*class.name))
    }

    fn variables(&self, prefix: &str) -> Vec<Item> {
        let visible = self.marked.variables(self.index, self.frames);
        let visible = visible.into_iter().map(|(name, r#type)| Item {
            detail: written(&r#type.generalize()),
            ..Item::new(&format!("${name}"), ItemKind::Variable)
        });
        let globals = SUPERGLOBALS.iter();
        let globals = globals.map(|name| Item::new(&format!("${name}"), ItemKind::Variable));
        let mut found: Vec<Item> = visible
            .chain(globals)
            .filter(|item| starts_with(&item.label, prefix))
            .collect();
        found.sort_by_key(|item| closeness(&item.label, prefix));
        found
    }

    fn named_arguments(&self, prefix: &str) -> Vec<Item> {
        let Some((arguments, _)) = self.frames.call() else {
            return Vec::new();
        };
        let callee = self.marked.callee(self.index, self.frames, arguments.start);
        callee.map_or_else(Vec::new, |callee| {
            signature::named_arguments(self.index, &callee, prefix)
        })
    }

    /// `written` の最後の名前と、その候補。
    fn names<'w>(
        &self,
        wanted: Wanted,
        written: &'w str,
        keywords: &[&'static str],
    ) -> (&'w str, Names) {
        let header = self.marked.header();
        let (namespace, word) = split(written);
        let found = match namespace {
            None => names(
                self.index,
                self.source,
                &header,
                wanted,
                word,
                keywords,
                false,
            ),
            Some("") => children(self.index, wanted, "", word),
            Some(namespace) => {
                let namespace = header.names.documented_class(namespace);
                children(self.index, wanted, &namespace, word)
            }
        };
        (word, found)
    }

    /// 打ちかけの語の長さと、その候補。
    fn documented(&self, written: &str) -> (usize, Vec<Item>, bool) {
        let (place, word) = docblock::place(written);
        match place {
            DocPlace::Nothing => (0, Vec::new(), false),
            DocPlace::Tag => {
                let tags = docblock::tags().filter(|tag| starts_with(tag, word));
                let tags = tags.map(|tag| Item::new(tag, ItemKind::Tag)).collect();
                (word.len(), tags, false)
            }
            DocPlace::Parameter => {
                let names = docblock::parameters(self.source, self.offset);
                let names = names.iter().filter(|name| starts_with(name, word));
                let items = names.map(|name| Item::new(name, ItemKind::Variable));
                (word.len(), items.collect(), false)
            }
            DocPlace::Type => {
                let mut types = keywords::types(self.frames, true);
                types.extend(["class-string", "list", "non-empty-string"]);
                let wanted = Wanted::Class(ClassUse::Any);
                let (word, (names, is_incomplete)) = self.names(wanted, word, &types);
                (word.len(), names, is_incomplete)
            }
        }
    }
}
