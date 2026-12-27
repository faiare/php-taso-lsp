//! 実装を尋ねる要求（`textDocument/implementation`）への答え。
//!
//! 下に実装のない具体的なクラスとメソッドには、そのもの自身を答える。仕様は「記号の実装の場所」とだけ
//! 言い、中身のある宣言は自分の実装でもある。主なエディタも、答えがいまの場所になることを見込んでいる
//! （VS Code の `editor.gotoLocation.alternativeImplementationCommand`）。中身がなければ何も答えない。

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use lsp_types::Location;
use mago_allocator::LocalArena;
use mago_syntax::cst::{ClassLikeMemberSelector, Expression, Node, Program};
use serde_json::Value;

use super::php_files;
use super::pointed::declarations;
use super::query::{declaring_files, linked, same};
use super::search::Search;
use crate::index::{Class, ClassKind, Index, summarize};
use crate::infer::{Observer, Symbol, analyze};
use crate::parse::{Syntax, TextRange};
use crate::references::receivers;
use crate::types::Type;

impl Search<'_> {
    /// 途中でやめたら `None`。
    pub fn implementations(&self) -> Option<Value> {
        let Some(pointed) = &self.pointed else {
            return Some(Value::Array(Vec::new()));
        };
        let index = &self.snapshot.index;
        let written = &self.text[pointed.name.start as usize..pointed.name.end as usize];
        let symbol = if written == "$this" {
            pointed.r#type.class_name().cloned().map(Symbol::Class)
        } else {
            pointed.symbol.clone()
        };
        let found = match symbol {
            Some(Symbol::Class(name)) => classes(index, &name),
            Some(Symbol::Method { class, name }) => {
                self.methods(pointed.name, written, &class, &name)?
            }
            _ => Vec::new(),
        };
        let found = self.locations(&found)?;
        let links = self.client.implementation_links;
        Some(linked(self.client, links, self.text, pointed.name, found))
    }

    fn proceed(&self) -> Option<()> {
        (!self.cancelled.load(Ordering::Relaxed)).then_some(())
    }

    /// `class` の宣言するメソッド `name` の実装。`at` は尋ねられた名前で、`written` と書いてある。
    fn methods(
        &self,
        at: TextRange,
        written: &str,
        class: &Arc<str>,
        name: &str,
    ) -> Option<Vec<Symbol>> {
        let index = &self.snapshot.index;
        let declared = index.classes(class).find_map(|(_, class)| {
            let mut methods = class.methods.iter();
            let method = methods.find(|m| m.name.eq_ignore_ascii_case(name))?;
            Some((class, method))
        });
        let Some((owner, method)) = declared else {
            return Some(Vec::new());
        };
        let itself = Symbol::Method {
            class: owner.name.clone(),
            name: method.name.clone(),
        };
        let called = Called::at(self.program, index, at);
        // 呼び出しでは、値のクラスより下だけを見る。`as` の別名は、値のクラスでだけ通じる。フレームワークの
        // 規則で別のクラスに渡るもの（`Post::where()`）は、値のクラスのメソッドではない。
        let receivers = called.receivers.iter().filter(|receiver| {
            let found = index.method(receiver, written);
            found.is_some_and(|m| m.is_declared && std::ptr::eq(m.member, method))
        });
        let mut roots: Vec<(&str, &str)> = receivers.map(|r| (&**r, written)).collect();
        let is_hidden = method.private && owner.kind != ClassKind::Trait;
        let is_exact = called.is_exact && !roots.is_empty();
        if !method.r#abstract && (is_hidden || is_exact) {
            return Some(vec![itself]);
        }
        if roots.is_empty() {
            roots.push((class, name));
        }
        let mut found = Vec::new();
        let mut seen: HashSet<*const _> = HashSet::from([&raw const *method]);
        for (root, name) in roots {
            let own = index.class(root).into_iter();
            let below = index.all_descendants(root).into_iter().map(|(_, c)| c);
            for class in own.chain(below) {
                self.proceed()?;
                if let Some((owner, method)) = index.implementation(class, name)
                    && seen.insert(&raw const *method)
                {
                    found.push(Symbol::Method {
                        class: owner.name.clone(),
                        name: method.name.clone(),
                    });
                }
            }
        }
        if found.is_empty() && !method.r#abstract {
            found.push(itself);
        }
        Some(found)
    }

    /// `symbols` の宣言の場所。プロジェクトのもの、PHP の標準のものの順で、それぞれパスの順。
    fn locations(&self, symbols: &[Symbol]) -> Option<Vec<Location>> {
        let mut files: BTreeMap<&Path, Vec<&Symbol>> = BTreeMap::new();
        let mut builtin = Vec::new();
        for symbol in symbols {
            // プロジェクトにも宣言（polyfill など）があれば、そちらだけを答える。
            let declaring = declaring_files(&self.snapshot.index, symbol);
            if declaring.is_empty() {
                builtin.push(symbol);
            }
            for path in declaring {
                files.entry(path).or_default().push(symbol);
            }
        }
        let mut found = Vec::new();
        for (path, symbols) in files {
            self.proceed()?;
            found.extend(self.declared_in(path, &symbols));
        }
        if !builtin.is_empty() {
            let mut paths: Vec<PathBuf> = php_files::declaring_any(&builtin);
            paths.sort_unstable();
            for path in paths {
                self.proceed()?;
                found.extend(self.declared_in(&path, &builtin));
            }
        }
        Some(found)
    }

    /// いまの `path` の内容にある、`symbols` の宣言。読むのも解析するのも 1 回だけ。
    fn declared_in(&self, path: &Path, symbols: &[&Symbol]) -> Vec<Location> {
        let snapshot = self.snapshot;
        let (Some(source), Some(uri)) = (snapshot.source(path), snapshot.uri(path)) else {
            return Vec::new();
        };
        let arena = LocalArena::new();
        let summary = summarize(Syntax::of(path).parse(&arena, &source));
        let mut ranges: Vec<TextRange> = declarations(&summary)
            .into_iter()
            .filter(|(_, declared)| symbols.iter().any(|symbol| same(declared, symbol)))
            .map(|(range, _)| range)
            .collect();
        ranges.sort_unstable_by_key(|range| range.start);
        let locations = ranges.into_iter().map(|range| Location {
            uri: uri.clone(),
            range: self.client.encoding.range(&source, range.bytes()),
        });
        locations.collect()
    }
}

/// クラス `name` を継承・実装・使用するクラス。間にあるインターフェースとトレイトは、実装ではない。
fn classes(index: &Index, name: &str) -> Vec<Symbol> {
    let is_class = |class: &&Class| matches!(class.kind, ClassKind::Class | ClassKind::Enum);
    let below = index.all_descendants(name).into_iter().map(|(_, c)| c);
    let mut found: Vec<&Class> = below.filter(is_class).collect();
    if found.is_empty() {
        let own = index.class(name).filter(is_class);
        found.extend(own.filter(|class| !class.r#abstract));
    }
    // 同じ名前の宣言が複数あっても、場所は名前から 1 度に探す。
    let mut seen = HashSet::new();
    let names = found.into_iter().map(|class| &class.name);
    let names = names.filter(|name| seen.insert(name.to_ascii_lowercase()));
    names.map(|name| Symbol::Class(name.clone())).collect()
}

/// メソッドの呼び出しの、名前の左にあるもの。
#[derive(Default)]
struct Called {
    /// 値のクラス。呼び出しでないか、型が分からなければ空。
    receivers: Vec<Arc<str>>,
    /// クラスを名前で書いていて、子クラスのものが代わりに呼ばれることはない。
    is_exact: bool,
}

impl Called {
    fn at(program: &Program, index: &Index, name: TextRange) -> Self {
        let Some(object) = object_of(Node::Program(program), name) else {
            return Self::default();
        };
        let mut value = Receiver {
            range: TextRange::of(object),
            r#type: Type::Missing,
        };
        analyze(program, index, &mut value);
        let classes = receivers(&value.r#type).unwrap_or_default();
        Self {
            receivers: classes.into_iter().map(Arc::from).collect(),
            is_exact: matches!(
                object,
                Expression::Identifier(_) | Expression::Self_(_) | Expression::Parent(_)
            ),
        }
    }
}

/// `range` の式の型。
struct Receiver {
    range: TextRange,
    r#type: Type,
}

impl Observer for Receiver {
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        if range == self.range {
            self.r#type = r#type.clone();
        }
    }
}

/// メソッドの名前 `name` の、`->` か `::` の左の式。
fn object_of<'a>(node: Node<'a, 'a>, name: TextRange) -> Option<&'a Expression<'a>> {
    let called: Option<(&Expression, &ClassLikeMemberSelector)> = match node {
        Node::MethodCall(call) => Some((call.object, &call.method)),
        Node::NullSafeMethodCall(call) => Some((call.object, &call.method)),
        Node::StaticMethodCall(call) => Some((call.class, &call.method)),
        Node::MethodPartialApplication(call) => Some((call.object, &call.method)),
        Node::StaticMethodPartialApplication(call) => Some((call.class, &call.method)),
        _ => None,
    };
    if let Some((object, method)) = called
        && TextRange::of(method) == name
    {
        return Some(object);
    }
    let mut found = None;
    node.visit_children(|child| {
        let range = TextRange::of(&child);
        if found.is_none() && range.start <= name.start && name.end <= range.end {
            found = object_of(child, name);
        }
    });
    found
}
