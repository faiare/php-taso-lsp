//! プロジェクト全体の宣言の索引。
//!
//! 構文木は持たず、ファイルごとの要約（[`FileSummary`]）だけを残す。

mod declare;
mod members;
mod narrow;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::documented::LocalNames;
use crate::parse::TextRange;
use crate::types::Type;

pub use declare::summarize;
pub use members::Found;

/// 1 つのファイルの宣言。
///
/// 保存できる（[`crate::stubs`]）。名前の範囲は、ソースと離れると意味がないので保存しない。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct FileSummary {
    pub classes: Vec<Class>,
    pub functions: Vec<Function>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassKind {
    Class,
    Interface,
    Trait,
    Enum,
}

/// クラス・インターフェース・トレイト・列挙型。
#[derive(Debug, Serialize, Deserialize)]
pub struct Class {
    /// 完全な名前（先頭の `\` は付けない）。
    pub name: Arc<str>,
    pub kind: ClassKind,
    /// 名前の範囲。以下の宣言も同じ。
    #[serde(skip)]
    pub range: TextRange,
    /// `extends`。インターフェースでは複数のことがある。
    pub parents: Vec<Arc<str>>,
    pub interfaces: Vec<Arc<str>>,
    pub traits: Vec<Arc<str>>,
    pub methods: Vec<Function>,
    pub properties: Vec<Property>,
    pub constants: Vec<Constant>,
    /// ないことが多いので、別に置く。
    pub documented: Option<Box<ClassDocs>>,
}

/// クラスの docblock だけに書かれたこと。型は、型引数を残した書かれたとおりのもの。
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClassDocs {
    pub templates: Vec<Template>,
    /// `@phpstan-type` の別名。`@phpstan-import-type` で取り込んだものは、型が分からない。
    pub aliases: LocalNames,
    /// `@extends`・`@implements`・`@use` に書かれた、型引数の付いたクラス。
    pub ancestors: Vec<Type>,
    pub mixins: Vec<Type>,
    /// `@method`。このクラスに実際の宣言があるものは含まない。
    pub methods: Vec<Function>,
    /// `@property`。`methods` と同じ。
    pub properties: Vec<Property>,
}

/// `@template`。
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub name: Arc<str>,
    /// `of` の型。なければ [`Type::Missing`]。
    pub bound: Type,
}

/// 関数の docblock だけに書かれたこと。
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FunctionDocs {
    pub templates: Vec<Template>,
    /// `@param` の、変数の名前（`$` は付けない）と型。型引数による型は [`Type::Missing`]。
    pub parameters: Vec<(Arc<str>, Type)>,
    /// [`Function::returned`] が `@return` の型か。
    pub returns: bool,
    /// 型宣言の戻り値の型。`@return` と違う名前のクラスがあるときだけ持ち、どちらが詳しいかを、
    /// 継承を調べて決める。
    pub declared: Option<Type>,
}

impl ClassDocs {
    /// クラスの中の docblock で通じる名前。
    #[must_use]
    pub fn local_names(&self) -> LocalNames {
        let mut names = local_names(&self.templates);
        names.extend(self.aliases.iter().cloned());
        names
    }
}

/// 型引数の名前と、それを指す型。
#[must_use]
pub fn local_names(templates: &[Template]) -> LocalNames {
    let names = templates.iter().map(|template| &template.name);
    names
        .map(|name| (name.clone(), Type::Template(name.clone())))
        .collect()
}

/// 関数かメソッド。
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Function {
    /// 関数は完全な名前、メソッドは書かれたとおりの名前。
    pub name: Arc<str>,
    #[serde(skip)]
    pub range: TextRange,
    pub returned: Type,
    /// ないことが多いので、別に置く。
    pub documented: Option<Box<FunctionDocs>>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Property {
    /// `$` は付けない。
    pub name: Arc<str>,
    #[serde(skip)]
    pub range: TextRange,
    pub r#type: Type,
}

/// クラスの定数か、列挙型の `case`。
#[derive(Debug, Serialize, Deserialize)]
pub struct Constant {
    pub name: Arc<str>,
    #[serde(skip)]
    pub range: TextRange,
    pub r#type: Type,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Location {
    file: usize,
    position: usize,
}

/// 宣言の索引。写しを安く作れるように、要約は共有する。
#[derive(Clone, Debug, Default)]
pub struct Index {
    files: Vec<Option<(Arc<Path>, Arc<FileSummary>)>>,
    paths: HashMap<Arc<Path>, usize>,
    /// 小文字にした完全な名前から、宣言の場所（先に入れたものから）。
    classes: HashMap<Box<str>, Vec<Location>>,
    functions: HashMap<Box<str>, Vec<Location>>,
    php: Arc<Php>,
}

/// PHP の標準の宣言と、小文字にした完全な名前からの位置。変わらないので、索引の写しで共有する。
#[derive(Debug, Default)]
struct Php {
    summary: FileSummary,
    classes: HashMap<Box<str>, usize>,
    functions: HashMap<Box<str>, usize>,
}

impl Index {
    /// PHP の標準の宣言（`php`）だけを知る索引。
    #[must_use]
    pub fn with_php(php: FileSummary) -> Self {
        let classes = php.classes.iter().map(|class| &class.name);
        let functions = php.functions.iter().map(|function| &function.name);
        let php = Php {
            classes: positions(classes),
            functions: positions(functions),
            summary: php,
        };
        Self {
            php: Arc::new(php),
            ..Self::default()
        }
    }

    /// ファイルを加える。すでにあれば置き換える。
    pub fn set(&mut self, path: PathBuf, summary: FileSummary) {
        let path: Arc<Path> = path.into();
        let file = match self.paths.get(&path) {
            Some(file) => {
                let file = *file;
                self.forget(file);
                file
            }
            None => {
                self.files.push(None);
                self.paths.insert(path.clone(), self.files.len() - 1);
                self.files.len() - 1
            }
        };
        for (position, class) in summary.classes.iter().enumerate() {
            add(&mut self.classes, &class.name, Location { file, position });
        }
        for (position, function) in summary.functions.iter().enumerate() {
            add(
                &mut self.functions,
                &function.name,
                Location { file, position },
            );
        }
        self.files[file] = Some((path, Arc::new(summary)));
    }

    pub fn remove(&mut self, path: &Path) {
        if let Some(file) = self.paths.get(path) {
            self.forget(*file);
        }
    }

    /// 番号は、同じファイルが戻ったときのために残す。
    fn forget(&mut self, file: usize) {
        let Some((_, summary)) = self.files[file].take() else {
            return;
        };
        for class in &summary.classes {
            drop_file(&mut self.classes, &class.name, file);
        }
        for function in &summary.functions {
            drop_file(&mut self.functions, &function.name, file);
        }
    }

    #[must_use]
    pub fn file(&self, path: &Path) -> Option<&FileSummary> {
        let (_, summary) = self.files[*self.paths.get(path)?].as_ref()?;
        Some(summary)
    }

    #[must_use]
    pub fn class(&self, name: &str) -> Option<&Class> {
        self.classes(name).next().map(|(_, class)| class)
    }

    #[must_use]
    pub fn function(&self, name: &str) -> Option<&Function> {
        self.functions(name).next().map(|(_, function)| function)
    }

    /// 同じ名前のクラスの宣言すべてと、そのファイル。
    ///
    /// PHP の標準の宣言はソースがないので、ファイルを `None` として最後に返す。
    pub fn classes(&self, name: &str) -> impl Iterator<Item = (Option<&Path>, &Class)> {
        let php = self.php.classes.get(name.to_ascii_lowercase().as_str());
        self.locate(&self.classes, name)
            .map(|(path, summary, at)| (Some(path), &summary.classes[at]))
            .chain(php.map(|at| (None, &self.php.summary.classes[*at])))
    }

    /// 同じ名前の関数の宣言すべてと、そのファイル。標準の関数は [`Self::classes`] と同じ。
    pub fn functions(&self, name: &str) -> impl Iterator<Item = (Option<&Path>, &Function)> {
        let php = self.php.functions.get(name.to_ascii_lowercase().as_str());
        self.locate(&self.functions, name)
            .map(|(path, summary, at)| (Some(path), &summary.functions[at]))
            .chain(php.map(|at| (None, &self.php.summary.functions[*at])))
    }

    fn locate<'a>(
        &'a self,
        table: &'a HashMap<Box<str>, Vec<Location>>,
        name: &str,
    ) -> impl Iterator<Item = (&'a Path, &'a FileSummary, usize)> {
        let locations = table.get(name.to_ascii_lowercase().as_str());
        locations.into_iter().flatten().filter_map(|location| {
            let (path, summary) = self.files[location.file].as_ref()?;
            Some((&**path, &**summary, location.position))
        })
    }
}

fn positions<'a>(names: impl Iterator<Item = &'a Arc<str>>) -> HashMap<Box<str>, usize> {
    names
        .enumerate()
        .map(|(at, name)| (name.to_ascii_lowercase().into(), at))
        .collect()
}

fn add(table: &mut HashMap<Box<str>, Vec<Location>>, name: &str, location: Location) {
    table
        .entry(name.to_ascii_lowercase().into())
        .or_default()
        .push(location);
}

fn drop_file(table: &mut HashMap<Box<str>, Vec<Location>>, name: &str, file: usize) {
    let name = name.to_ascii_lowercase();
    if let Some(locations) = table.get_mut(name.as_str()) {
        locations.retain(|location| location.file != file);
        if locations.is_empty() {
            table.remove(name.as_str());
        }
    }
}

#[cfg(test)]
mod tests {
    use mago_allocator::LocalArena;

    use super::*;
    use crate::parse::parse;

    fn summary(source: &str) -> FileSummary {
        summarize(parse(&LocalArena::new(), source.as_bytes()))
    }

    #[test]
    fn replacing_and_removing_a_file_leaves_no_old_declarations() {
        let mut index = Index::default();
        index.set("a.php".into(), summary("<?php class A {} function f() {}"));
        index.set("b.php".into(), summary("<?php class A {} class B {}"));
        assert_eq!(index.classes("a").count(), 2);

        index.set("a.php".into(), summary("<?php class C {}"));
        assert_eq!(
            index.classes("A").map(|(path, _)| path).collect::<Vec<_>>(),
            [Some(Path::new("b.php"))]
        );
        assert!(index.function("f").is_none());
        assert!(index.class("C").is_some());

        index.remove(Path::new("b.php"));
        assert!(index.class("A").is_none() && index.class("B").is_none());
        assert!(index.file(Path::new("b.php")).is_none());

        index.set("b.php".into(), summary("<?php class B {}"));
        assert_eq!(index.classes("B").count(), 1);
    }

    #[test]
    fn templates_are_kept_as_written() {
        let summary = summary(
            "<?php namespace N; class T {}
            /** @template TKey of int
              * @template T of T
              * @extends Base<TKey, T[]>
              * @implements I<self> */
            class C extends Base implements I {
                /** @use Helper<T> */
                use Helper;
                /** @template U of T */
                function m() {}
            }",
        );
        let class = &summary.classes[1];
        let docs = class.documented.as_ref().unwrap();
        let written = |templates: &[Template]| {
            let templates = templates.iter();
            templates
                .map(|t| format!("{} of {}", t.name, t.bound))
                .collect::<Vec<_>>()
        };
        assert_eq!(written(&docs.templates), ["TKey of int", "T of T"]);
        assert_eq!(docs.templates[1].bound, Type::Template("T".into()));
        let ancestors: Vec<_> = docs.ancestors.iter().map(ToString::to_string).collect();
        assert_eq!(
            ancestors,
            ["N\\Base<TKey,T[]>", "N\\I<self>", "N\\Helper<T>"]
        );
        let method = class.methods[0].documented.as_ref().unwrap();
        assert_eq!(written(&method.templates), ["U of T"]);
    }

    #[test]
    fn members_come_from_the_nearest_declaration() {
        let mut index = Index::default();
        index.set(
            "a.php".into(),
            summary(
                "<?php
                interface I extends J {} interface J { const X = 1; function j(): static; }
                trait T { public $p; function t(): self {} function own() {} }
                abstract class P implements I { function m(): self {} function own() {} }
                class C extends P { use T; function own() {} }
                class Loop extends Loop {}",
            ),
        );
        let method = |class: &str, name: &str| {
            let found = index.method(class, name)?;
            Some((found.owner.name.to_string(), found.r#type.to_string()))
        };
        let pair = |owner: &str, r#type: &str| Some((owner.to_owned(), r#type.to_owned()));
        assert_eq!(method("C", "OWN"), pair("C", "<missing>"));
        assert_eq!(method("C", "t"), pair("T", "C"));
        assert_eq!(method("C", "m"), pair("P", "P"));
        assert_eq!(method("C", "j"), pair("J", "static"));
        assert_eq!(method("C", "none"), None);
        assert_eq!(method("Loop", "none"), None);
        assert_eq!(&*index.property("C", "p").unwrap().owner.name, "T");
        assert_eq!(&*index.constant("C", "X").unwrap().owner.name, "J");
        assert!(index.constant("C", "x").is_none());
    }
}
