//! プロジェクト全体の宣言の索引。
//!
//! 構文木は持たず、ファイルごとの要約（[`FileSummary`]）だけを残す。

mod compact;
mod declare;
mod hierarchy;
mod listing;
mod members;
mod narrow;
mod passed;
mod schema;
mod templates;
mod users;
mod views;
mod words;

use foldhash::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::docblock::AssertWhen;
use crate::documented::LocalNames;
use crate::framework::facts::{ClassFacts, FileFacts};
use crate::framework::snapshot::Snapshot;
use crate::names::NameScope;
use crate::parse::TextRange;
use crate::types::Type;

pub use declare::summarize;
pub(crate) use declare::{anonymous_class, defined, summarize_with};
pub use hierarchy::Ancestors;
pub use listing::{Listed, MemberKind};
pub use members::{Accepted, Found};
pub use templates::{Arguments, is_traversable};
pub use words::{Words, is_word_byte};

/// 1 つのファイルの宣言。
///
/// 保存できる（[`crate::stubs`]）。名前の範囲と単語は、ソースと離れると意味がないので保存しない。
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FileSummary {
    pub classes: Vec<Class>,
    pub functions: Vec<Function>,
    #[serde(skip)]
    pub words: Words,
    /// `const` と `define` の定数。
    pub constants: Vec<Constant>,
    /// フレームワークの設定のファイルに書かれたこと。
    #[serde(skip)]
    pub(crate) framework: Option<Box<FileFacts>>,
}

impl FileSummary {
    /// PHP でない、データベースの構造だけのもの。
    pub(crate) fn of_snapshot(snapshot: Snapshot) -> Self {
        let facts = FileFacts {
            snapshot: Some(snapshot),
            ..FileFacts::default()
        };
        Self {
            framework: Some(Box::new(facts)),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassKind {
    Class,
    Interface,
    Trait,
    Enum,
}

/// クラス・インターフェース・トレイト・列挙型。
#[derive(Debug, PartialEq, Serialize, Deserialize)]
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
    /// `insteadof` で使わないとした、トレイトとメソッドの名前。
    pub excluded: Vec<(Arc<str>, Arc<str>)>,
    pub aliases: Vec<TraitAlias>,
    /// 列挙型の値の型。
    pub backing: Option<Type>,
    pub methods: Vec<Function>,
    pub properties: Vec<Property>,
    pub constants: Vec<Constant>,
    /// ないことが多いので、別に置く。
    pub documented: Option<Box<ClassDocs>>,
    pub r#abstract: bool,
    pub r#final: bool,
    /// `@deprecated` か `#[Deprecated]` が付いている。以下の宣言も同じ。
    pub deprecated: bool,
    /// `#[Attribute]` の付いたクラスの、付けられる相手（[`attribute_target`] の和）。
    pub attribute: Option<u8>,
    /// フレームワークの規則が使うこと。
    #[serde(skip)]
    pub(crate) framework: Option<Box<ClassFacts>>,
}

/// 属性を付けられる相手。値は PHP の `Attribute::TARGET_*` と同じ。
pub mod attribute_target {
    pub const CLASS: u8 = 1;
    pub const FUNCTION: u8 = 2;
    pub const METHOD: u8 = 4;
    pub const PROPERTY: u8 = 8;
    pub const CLASS_CONSTANT: u8 = 16;
    pub const PARAMETER: u8 = 32;
    pub const CONSTANT: u8 = 64;
    pub const ALL: u8 = 127;
}

/// メンバーの見える範囲。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Visibility {
    Public,
    Protected,
    Private,
}

/// クラスの docblock だけに書かれたこと。型は、型引数を残した書かれたとおりのもの。
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClassDocs {
    pub templates: Vec<Template>,
    /// `@phpstan-type` の別名。`@phpstan-import-type` で取り込んだものは [`Type::Alias`]。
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
    /// [`Function::returned`] が `@return` の型か。
    pub returns: bool,
    /// 型宣言の戻り値の型。`@return` と違う名前のクラスがあるときと、`@return` が使う場所で決まる
    /// （[`Type::is_open`]）ときだけ持ち、どちらが詳しいかを後で決める。
    pub declared: Option<Type>,
    pub asserts: Vec<Assert>,
}

/// `@phpstan-assert` など、呼び出しで確かめたことになるもの。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Assert {
    /// 引数の名前・`this`・`this->プロパティ`。
    pub target: Arc<str>,
    pub when: AssertWhen,
    pub r#type: Type,
    /// [`Self::type`] が、書かれた型と同じ範囲の値を表すか。`non-empty-string` などは、広い型になる。
    pub exact: bool,
    /// その型ではない（`!`）。
    pub negated: bool,
    /// 成り立たないときのことは、何も言わない（`=`）。
    pub equality: bool,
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

/// トレイトのメソッドに付けた別の名前（`as`）。
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct TraitAlias {
    /// 書かれていなければ、使うトレイトのどれか。
    pub r#trait: Option<Arc<str>>,
    pub method: Arc<str>,
    pub alias: Arc<str>,
    /// 書かれていれば、もとのメソッドの代わりに使う見える範囲。
    pub visibility: Option<Visibility>,
}

/// 関数かメソッド。
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Function {
    /// 関数は完全な名前、メソッドは書かれたとおりの名前。
    pub name: Arc<str>,
    #[serde(skip)]
    pub range: TextRange,
    pub parameters: Vec<Parameter>,
    pub returned: Type,
    /// 戻り値の型宣言が、[`Self::checked`] で分かるか。
    pub enforced: bool,
    /// ないことが多いので、別に置く。
    pub documented: Option<Box<FunctionDocs>>,
    /// `private` のメソッドか。
    pub private: bool,
    pub protected: bool,
    /// `@method` では、`static` と書いてあるか。
    pub r#static: bool,
    /// 中身のないメソッドか。インターフェースのものも含む。
    pub r#abstract: bool,
    pub deprecated: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Parameter {
    /// `$` は付けない。
    pub name: Arc<str>,
    /// 可変長の引数では、1 つずつの型。`@param` があれば、それで詳しくしたもの。
    pub r#type: Type,
    /// [`Self::type`] が `@param` の型か。
    pub documented: bool,
    /// 型宣言の型。[`Self::type`] が使う場所で決まる（[`Type::is_open`]）か、型宣言と名前の違うクラスで、
    /// 索引を見て選び直すときだけ持つ。
    pub declared: Option<Box<Type>>,
    /// 既定値の型。リテラルでなければ [`Type::Missing`]。
    pub default: Option<Box<Type>>,
    /// 型宣言が、[`Self::checked`] で分かるか。
    pub enforced: bool,
    pub by_reference: bool,
    pub variadic: bool,
}

impl Function {
    /// PHP が守らせる戻り値の型。docblock だけに書かれたものは含まない。
    #[must_use]
    pub fn checked(&self) -> Option<Type> {
        let docs = self.documented.as_ref();
        let declared = docs.and_then(|docs| docs.declared.as_ref());
        self.enforced
            .then(|| declared.unwrap_or(&self.returned).checked())?
    }
}

impl Parameter {
    /// PHP が確かめる型。docblock だけに書かれたものは含まない。
    #[must_use]
    pub fn checked(&self) -> Option<Type> {
        let declared = self.declared.as_deref().unwrap_or(&self.r#type);
        self.enforced.then(|| declared.checked())?
    }
}

impl Property {
    /// [`Parameter::checked`] と同じ。
    #[must_use]
    pub fn checked(&self) -> Option<Type> {
        let declared = self.declared.as_deref().unwrap_or(&self.r#type);
        self.enforced.then(|| declared.checked())?
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Property {
    /// `$` は付けない。
    pub name: Arc<str>,
    #[serde(skip)]
    pub range: TextRange,
    pub r#type: Type,
    /// [`Parameter::declared`] と同じ。
    pub declared: Option<Box<Type>>,
    /// 型宣言が、[`Self::checked`] で分かるか。
    pub enforced: bool,
    pub private: bool,
    pub protected: bool,
    pub r#static: bool,
    /// クラスに付けた `readonly` も含む。
    pub readonly: bool,
    pub deprecated: bool,
    /// 読み書きのときに動く処理（フック）がある。
    pub hooked: bool,
}

/// 定数か、列挙型の `case`。
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Constant {
    /// クラスの外の定数は完全な名前。
    pub name: Arc<str>,
    #[serde(skip)]
    pub range: TextRange,
    /// 書かれた型か、`case` の型。
    pub r#type: Type,
    pub private: bool,
    pub protected: bool,
    pub deprecated: bool,
    /// `case` にはない。
    pub value: Option<ConstantValue>,
    /// `if` の中の宣言。別の値で宣言されていることがある。
    pub conditional: bool,
}

/// 定数の値の式。ほかの定数を使うことがあるので、書かれたまま残し、使うときに評価する。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConstantValue {
    pub source: Arc<[u8]>,
    pub names: Arc<NameScope>,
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
    children: hierarchy::Children,
    makers: passed::Makers,
    views: views::Views,
    users: users::Users,
    schemas: schema::Schemas,
    constants: HashMap<Box<str>, Vec<Location>>,
    php: Arc<Php>,
}

/// PHP の標準の宣言と、小文字にした完全な名前からの位置。変わらないので、索引の写しで共有する。
#[derive(Debug, Default)]
struct Php {
    summary: FileSummary,
    classes: HashMap<Box<str>, usize>,
    functions: HashMap<Box<str>, usize>,
    constants: HashMap<Box<str>, usize>,
}

impl Index {
    /// PHP の標準の宣言（`php`）だけを知る索引。
    #[must_use]
    pub fn with_php(php: FileSummary) -> Self {
        let classes = php.classes.iter().map(|class| &class.name);
        let functions = php.functions.iter().map(|function| &function.name);
        let constants = php.constants.iter().map(|constant| &constant.name);
        let php = Php {
            classes: positions(classes, str::to_ascii_lowercase),
            functions: positions(functions, str::to_ascii_lowercase),
            constants: positions(constants, constant_key),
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
            let name = class.name.to_ascii_lowercase();
            add(&mut self.classes, name, Location { file, position });
        }
        for (position, function) in summary.functions.iter().enumerate() {
            let name = function.name.to_ascii_lowercase();
            add(&mut self.functions, name, Location { file, position });
        }
        for (position, constant) in summary.constants.iter().enumerate() {
            let name = constant_key(&constant.name);
            add(&mut self.constants, name, Location { file, position });
        }
        self.children.add(file, &summary);
        self.makers.add(file, &summary);
        self.views.add(file, &summary);
        self.users.add(file, &summary);
        self.schemas.add(file, &path, &summary);
        self.files[file] = Some((path, Arc::new(summary)));
    }

    pub fn remove(&mut self, path: &Path) {
        if let Some(file) = self.paths.get(path) {
            self.forget(*file);
        }
    }

    /// 番号は、同じファイルが戻ったときのために残す。
    fn forget(&mut self, file: usize) {
        let Some((path, summary)) = self.files[file].take() else {
            return;
        };
        for class in &summary.classes {
            drop_file(&mut self.classes, &class.name.to_ascii_lowercase(), file);
        }
        for function in &summary.functions {
            drop_file(
                &mut self.functions,
                &function.name.to_ascii_lowercase(),
                file,
            );
        }
        for constant in &summary.constants {
            drop_file(&mut self.constants, &constant_key(&constant.name), file);
        }
        self.children.forget(file, &summary);
        self.makers.forget(file, &summary);
        self.views.forget(file, &summary);
        self.users.forget(file, &summary);
        self.schemas.forget(file, &path, &summary);
    }

    #[must_use]
    pub fn file(&self, path: &Path) -> Option<&FileSummary> {
        let (_, summary) = self.files[*self.paths.get(path)?].as_ref()?;
        Some(summary)
    }

    /// 索引にあるファイル。
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().flatten().map(|(path, _)| &**path)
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
        let (php, found) = with_lowercase(name, |key| {
            (self.php.classes.get(key), self.locate(&self.classes, key))
        });
        found
            .map(|(path, summary, at)| (Some(path), &summary.classes[at]))
            .chain(php.map(|at| (None, &self.php.summary.classes[*at])))
    }

    /// 同じ名前の関数の宣言すべてと、そのファイル。標準の関数は [`Self::classes`] と同じ。
    pub fn functions(&self, name: &str) -> impl Iterator<Item = (Option<&Path>, &Function)> {
        let key = name.to_ascii_lowercase();
        let php = self.php.functions.get(key.as_str());
        self.locate(&self.functions, &key)
            .map(|(path, summary, at)| (Some(path), &summary.functions[at]))
            .chain(php.map(|at| (None, &self.php.summary.functions[*at])))
    }

    /// 同じ名前の、クラスの外の定数の宣言すべてと、そのファイル。
    /// 標準の定数は [`Self::classes`] と同じ。
    pub fn constants(&self, name: &str) -> impl Iterator<Item = (Option<&Path>, &Constant)> {
        let key = constant_key(name);
        let php = self.php.constants.get(key.as_str());
        self.locate(&self.constants, &key)
            .map(|(path, summary, at)| (Some(path), &summary.constants[at]))
            .chain(php.map(|at| (None, &self.php.summary.constants[*at])))
    }

    fn locate<'a>(
        &'a self,
        table: &'a HashMap<Box<str>, Vec<Location>>,
        key: &str,
    ) -> impl Iterator<Item = (&'a Path, &'a FileSummary, usize)> + use<'a> {
        let locations = table.get(key);
        locations.into_iter().flatten().filter_map(|location| {
            let (path, summary) = self.files[location.file].as_ref()?;
            Some((&**path, &**summary, location.position))
        })
    }
}

/// 小文字にした `name` を渡す。検索のたびに呼ぶので、長くなければメモリを確保しない。
fn with_lowercase<T>(name: &str, search: impl FnOnce(&str) -> T) -> T {
    let mut buffer = [0; 128];
    if let Some(key) = buffer.get_mut(..name.len()) {
        key.copy_from_slice(name.as_bytes());
        key.make_ascii_lowercase();
        if let Ok(key) = str::from_utf8(key) {
            return search(key);
        }
    }
    search(&name.to_ascii_lowercase())
}

/// 名前空間だけ、大文字と小文字を区別しない。
pub(crate) fn constant_key(name: &str) -> String {
    match name.rsplit_once('\\') {
        Some((namespace, name)) => format!("{}\\{name}", namespace.to_ascii_lowercase()),
        None => name.to_owned(),
    }
}

/// `key` は、名前から表の見出しを作る。
fn positions<'a>(
    names: impl Iterator<Item = &'a Arc<str>>,
    key: impl Fn(&str) -> String,
) -> HashMap<Box<str>, usize> {
    names
        .enumerate()
        .map(|(at, name)| (key(name).into(), at))
        .collect()
}

/// ファイルを置き換えても選ばれる宣言が変わらないように、ファイルの番号の順に並べる。
fn add(table: &mut HashMap<Box<str>, Vec<Location>>, key: String, location: Location) {
    let locations = table.entry(key.into()).or_default();
    let at = locations.partition_point(|other| other.file <= location.file);
    locations.insert(at, location);
}

fn drop_file(table: &mut HashMap<Box<str>, Vec<Location>>, key: &str, file: usize) {
    if let Some(locations) = table.get_mut(key) {
        locations.retain(|location| location.file != file);
        if locations.is_empty() {
            table.remove(key);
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
        assert_eq!(index.paths().collect::<Vec<_>>(), [Path::new("a.php")]);

        index.set("b.php".into(), summary("<?php class B {}"));
        assert_eq!(index.classes("B").count(), 1);
    }

    #[test]
    fn replacing_a_file_keeps_the_order_of_declarations() {
        let mut index = Index::default();
        let source = "<?php class A {} class A {} function f() {} const C = 1;";
        for path in ["a.php", "b.php", "c.php"] {
            index.set(path.into(), summary(source));
        }
        let order = |index: &Index| {
            let classes = index.classes("A").map(|(path, class)| (path, class.range));
            let functions = index.functions("f").map(|(path, f)| (path, f.range));
            let constants = index.constants("C").map(|(path, c)| (path, c.range));
            let all = classes.chain(functions).chain(constants);
            all.map(|(path, range)| (path.unwrap().to_owned(), range))
                .collect::<Vec<_>>()
        };
        let before = order(&index);
        assert_eq!(before.len(), 12);

        index.set("a.php".into(), summary(source));
        assert_eq!(order(&index), before);
        index.remove(Path::new("b.php"));
        index.set("b.php".into(), summary(source));
        assert_eq!(order(&index), before);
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

    #[test]
    fn relatives_follow_changes_of_files() {
        let mut index = Index::default();
        index.set(
            "a.php".into(),
            summary("<?php interface I {} trait T {} class P implements I {} class Loop extends Loop {}"),
        );
        index.set(
            "b.php".into(),
            summary("<?php class C extends p { use T; } class D extends C implements Gone {}"),
        );
        let descendants = |index: &Index, name: &str| {
            let found = index.descendants(name);
            let mut names: Vec<String> = found.iter().map(|(_, c)| c.name.to_string()).collect();
            names.sort();
            names.join(" ")
        };
        assert_eq!(descendants(&index, "i"), "C D P");
        assert_eq!(descendants(&index, "T"), "C D");
        assert_eq!(descendants(&index, "Loop"), "");

        let ancestors = index.ancestors(index.class("D").unwrap());
        let mut names: Vec<&str> = ancestors.classes.iter().map(|(_, c)| &*c.name).collect();
        names.sort_unstable();
        assert_eq!(names, ["C", "I", "P", "T"]);
        assert_eq!(ancestors.unknown, ["Gone"]);

        index.set("b.php".into(), summary("<?php class D implements I {}"));
        assert_eq!(descendants(&index, "I"), "D P");
        index.remove(Path::new("a.php"));
        assert_eq!(descendants(&index, "I"), "D");
    }

    #[test]
    fn files_are_found_by_the_words_in_them() {
        let mut index = Index::default();
        index.set(
            "a.php".into(),
            summary("<?php /** @see Foo */ $a->makeSlug('x\\Bar', \"{$b->baz}\");"),
        );
        index.set("b.php".into(), summary("<?php makeSlugs();"));
        let files = |word: &str| index.files_with(word).count();
        for word in ["MAKESLUG", "foo", "bar", "baz", "a"] {
            assert_eq!(files(word), 1, "{word}");
        }
        assert_eq!(files("slug"), 0);
    }

    #[test]
    fn trait_methods_follow_insteadof_and_as() {
        let mut index = Index::default();
        index.set(
            "a.php".into(),
            summary(
                "<?php
                trait A { function hi() {} function own() {} }
                trait B { function hi() {} function own() {} public $second; }
                class C {
                    use A, B { B::hi insteadof A; A::hi as protected first; own as second; hi as private; }
                    function own() {}
                }
                class D extends C {}
                trait Loop { use Loop { a as b; b as a; } }",
            ),
        );
        let method = |class: &str, name: &str| {
            let found = index.method(class, name)?;
            Some(format!("{}::{}", found.owner.name, found.member.name))
        };
        assert_eq!(method("C", "hi").as_deref(), Some("B::hi"));
        assert_eq!(method("C", "First").as_deref(), Some("A::hi"));
        assert_eq!(method("D", "first").as_deref(), Some("A::hi"));
        assert_eq!(method("C", "second").as_deref(), Some("A::own"));
        assert_eq!(method("C", "own").as_deref(), Some("C::own"));
        assert_eq!(&*index.property("C", "second").unwrap().owner.name, "B");
        assert!(index.property("C", "first").is_none());
        assert!(index.method("Loop", "a").is_none());
    }

    #[test]
    fn constants_are_found_by_their_exact_name() {
        let mut index = Index::default();
        let source = "<?php
            namespace App { const A = 1; if (!defined('App\\\\B')) { define('\\App\\B', 2); } }
            namespace { if (X): define('C', 3); else: define('C', 4); endif; define($name, 5); }";
        index.set("a.php".into(), summary(source));
        let conditional = |name: &str| {
            let found = index.constants(name);
            found.map(|(_, c)| c.conditional).collect::<Vec<_>>()
        };
        assert_eq!(conditional("app\\A"), [false]);
        assert_eq!(conditional("App\\B"), [true]);
        assert!(conditional("App\\b").is_empty());
        assert_eq!(conditional("C"), [true, true]);

        index.set("a.php".into(), summary("<?php const C = 1;"));
        assert_eq!(index.constants("App\\A").count(), 0);
        assert_eq!(index.constants("C").count(), 1);
    }
}
