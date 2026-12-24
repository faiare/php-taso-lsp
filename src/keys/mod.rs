//! Laravel のアプリにある、ビュー・設定・ルート・翻訳・環境変数・コンポーネントの名前。
//!
//! 尋ねられたときに、決まった場所のファイルだけを読む。索引には持たない。どの文字列が名前かは、推論が
//! [`Observer::key`] で知らせる。`.env` の値は秘密のことがあるので、名前だけを扱う。

mod entries;
mod routes;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use mago_allocator::LocalArena;
use mago_syntax::cst::Program;

use crate::framework::{COMPONENTS, component_class};
use crate::index::{Class, Index};
use crate::infer::{KeyKind, Observer, analyze};
use crate::parse::{Syntax, TextRange, parse};
use routes::Routes;

const FRAMEWORK: &str = "vendor/laravel/framework";
/// ルートのファイルが、ほかのファイルを読む深さ。
const MAX_LOADS: usize = 4;

/// ファイルの内容。読めなければ `None`。
pub type Read<'a> = dyn Fn(&Path) -> Option<Vec<u8>> + 'a;

/// 名前と、それを書いた場所。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub name: String,
    pub path: PathBuf,
    /// ファイルの全体なら、先頭の長さ 0。
    pub range: TextRange,
}

/// 文字列に書かれた名前。
#[derive(Clone, Debug)]
pub struct Written {
    pub kind: KeyKind,
    pub name: String,
    pub range: TextRange,
}

/// `offset` にある名前。
#[must_use]
pub fn at(program: &Program, index: &Index, offset: u32) -> Option<Written> {
    struct Here {
        offset: u32,
        found: Option<Written>,
    }
    impl Observer for Here {
        fn key(&mut self, range: TextRange, kind: KeyKind, name: &str, _: bool) {
            if range.start <= self.offset && self.offset <= range.end {
                self.found = Some(Written {
                    kind,
                    name: name.to_owned(),
                    range,
                });
            }
        }
    }
    let mut here = Here {
        offset,
        found: None,
    };
    analyze(program, index, &mut here);
    here.found
}

/// Laravel のアプリ。
pub struct App<'a> {
    index: &'a Index,
    read: &'a Read<'a>,
    root: &'a Path,
}

impl<'a> App<'a> {
    /// ファイル `path` のあるアプリ。Laravel のアプリの中でなければ `None`。
    #[must_use]
    pub fn of(path: &'a Path, index: &'a Index, read: &'a Read<'a>) -> Option<Self> {
        let root = root_of(path, index)?;
        Some(Self { index, read, root })
    }

    /// `path` が、別のアプリの中にあるか。作業フォルダーが複数あると、索引にはほかのアプリもある。
    fn is_elsewhere(&self, path: &Path) -> bool {
        root_of(path, self.index).is_some_and(|root| root != self.root)
    }

    /// `written` の指す場所。翻訳では、言語ごとにある。
    #[must_use]
    pub fn find(&self, kind: KeyKind, written: &str) -> Vec<Key> {
        let written = match kind {
            KeyKind::View => written.replace('/', "."),
            _ => written.to_owned(),
        };
        let mut found = self.starting_with(kind, &written);
        found.retain(|key| key.name == written);
        match kind {
            KeyKind::View | KeyKind::Component | KeyKind::Env => found.truncate(1),
            // アプリで書いたものがあれば、フレームワークの既定のものは使わない。
            KeyKind::Config | KeyKind::Translation => {
                let vendor = self.root.join(FRAMEWORK);
                if found.iter().any(|key| !key.path.starts_with(&vendor)) {
                    found.retain(|key| !key.path.starts_with(&vendor));
                }
            }
            KeyKind::Route => {}
        }
        found
    }

    /// `prefix` で始まる名前。大文字と小文字は区別しない。同じ名前は、使われる方を先にする。
    #[must_use]
    pub fn starting_with(&self, kind: KeyKind, prefix: &str) -> Vec<Key> {
        let mut found = match kind {
            KeyKind::View => self.views(),
            KeyKind::Component => self.components(),
            KeyKind::Config => self.config(prefix),
            KeyKind::Translation => self.translations(prefix),
            KeyKind::Route => self.routes(),
            KeyKind::Env => self.environment(),
        };
        found.retain(|key| starts_with(&key.name, prefix));
        found
    }

    /// ビュー `name` がないと言い切れるか。
    #[must_use]
    pub fn lacks_view(&self, name: &str) -> bool {
        // 名前空間の付いたものは、パッケージが場所を決める。
        !name.is_empty()
            && !name.contains("::")
            && self.find(KeyKind::View, name).is_empty()
            && !self.has_other_view_paths()
            && {
                let file = name.replace('.', "/");
                let file = self.root.join("resources/views").join(file);
                // 索引に入らないもの（大きいもの、リンクの先）。
                let mut kinds = [".blade.php", ".php", ".css", ".html"].iter();
                !kinds.any(|kind| {
                    let mut path = file.clone().into_os_string();
                    path.push(kind);
                    Path::new(&path).exists()
                })
            }
    }

    /// ビューを `resources/views` のほかや、ほかの拡張子でも探すことがあるか。
    fn has_other_view_paths(&self) -> bool {
        let framework = self.root.join(FRAMEWORK);
        let vendor = self.root.join("vendor");
        let laravel: HashSet<&Path> = self.index.files_with("Illuminate").collect();
        let adds = |word| {
            let mut files = self.index.files_with(word);
            files.any(|path| {
                // Laravel を使わないパッケージの、同じ名前のメソッドは関係ない。
                !path.starts_with(&framework)
                    && (!path.starts_with(&vendor) || laravel.contains(path))
                    && !self.is_elsewhere(path)
            })
        };
        if ["addExtension", "addLocation", "prependLocation", "setPaths"]
            .into_iter()
            .any(adds)
        {
            return true;
        }
        let settings = self.root.join("config/view.php");
        let config = self
            .index
            .file(&settings)
            .and_then(|_| (self.read)(&settings));
        let is_changed = config.is_some_and(|source| {
            let arena = LocalArena::new();
            !entries::is_only_default_views(parse(&arena, &source))
        });
        is_changed || {
            let mut files = self.index.files_with("paths");
            files.any(|path| {
                !path.starts_with(&framework)
                    && !self.is_elsewhere(path)
                    && (self.read)(path).is_some_and(|source| changes_view_paths(&source))
            })
        }
    }

    /// `directory` の下の、索引にあるファイル。相対のパスと並べる。
    fn files(&self, directory: &str) -> Vec<(String, PathBuf)> {
        let directory = self.root.join(directory);
        let files = self.index.paths().filter_map(|path| {
            let inner = path.strip_prefix(&directory).ok()?;
            Some((inner.to_str()?.replace('\\', "/"), path.to_owned()))
        });
        let mut files: Vec<_> = files.collect();
        files.sort();
        files
    }

    fn views(&self) -> Vec<Key> {
        let files = self.files("resources/views").into_iter();
        let views = files.filter_map(|(file, path)| {
            let is_blade = Syntax::of(&path).is_blade();
            let name = file.strip_suffix(if is_blade { ".blade.php" } else { ".php" })?;
            // `vendor/mail/html/button` は、パッケージの `mail::html.button` の代わり。
            let package = name
                .strip_prefix("vendor/")
                .and_then(|name| name.split_once('/'));
            let package = package.map(|(package, name)| {
                let name = format!("{package}::{}", name.replace('/', "."));
                whole(name, path.clone())
            });
            let view = whole(name.replace('/', "."), path.clone());
            Some([Some(view), package].into_iter().flatten())
        });
        views.flatten().collect()
    }

    /// `<x-…>` の `…`。
    fn components(&self) -> Vec<Key> {
        let is_inside = |(path, _): &(&Path, &Class)| path.starts_with(self.root);
        let classes = self.index.all_classes().filter_map(|class| {
            let name = class.name.strip_prefix(COMPONENTS)?;
            let mut declared = self.index.classes(&class.name);
            let (path, class) =
                declared.find_map(|(path, class)| Some((path?, class)).filter(is_inside))?;
            Some(Key {
                name: kebab(name),
                path: path.to_owned(),
                range: class.range,
            })
        });
        let mut found: Vec<Key> = classes.collect();
        found.extend(self.views().into_iter().filter_map(|view| {
            let name = view.name.strip_prefix("components.")?;
            Some(Key {
                name: name.to_owned(),
                ..view
            })
        }));
        // `card/index` と `card/card` は、`card` とも書ける。
        let short = found.iter().filter_map(|key| {
            let (outer, last) = key.name.rsplit_once('.')?;
            let is_main = last == "index" || outer.rsplit('.').next() == Some(last);
            is_main.then(|| Key {
                name: outer.to_owned(),
                ..key.clone()
            })
        });
        let short: Vec<Key> = short.collect();
        found.extend(short);
        found
    }

    /// `<x-component>` が受け取る属性。コンストラクターの引数か、テンプレートの `@props` に書いたもの。
    #[must_use]
    pub fn attributes(&self, component: &str) -> Vec<String> {
        let class = component_class(self.index, component).and_then(|class| {
            let mut declared = self.index.classes(&class.name);
            declared.find(|(path, _)| path.is_none_or(|path| !self.is_elsewhere(path)))
        });
        if let Some((_, class)) = class {
            // 名前で引くと、別のアプリの同じ名前のクラスのものになることがある。
            let mut own = class.methods.iter();
            let own = own.find(|method| method.name.eq_ignore_ascii_case("__construct"));
            let constructor = own.or_else(|| {
                let mut ancestors = class.direct_ancestors();
                let found = ancestors.find_map(|name| self.index.method(name, "__construct"));
                Some(found?.member)
            });
            let parameters = constructor
                .into_iter()
                .flat_map(|constructor| &constructor.parameters);
            return parameters.map(|parameter| kebab(&parameter.name)).collect();
        }
        let mut found = Vec::new();
        for key in self.find(KeyKind::Component, component) {
            let Some(source) = (self.read)(&key.path) else {
                continue;
            };
            let arena = LocalArena::new();
            let program = Syntax::of(&key.path).parse(&arena, &source);
            let names = entries::props(program).into_iter();
            found.extend(names.map(|name| kebab(&name)));
        }
        found
    }

    fn config(&self, prefix: &str) -> Vec<Key> {
        let mut found = Vec::new();
        for directory in ["config".to_owned(), format!("{FRAMEWORK}/config")] {
            for (file, path) in self.files(&directory) {
                let Some(name) = file.strip_suffix(".php") else {
                    continue;
                };
                self.entries(&name.replace('/', "."), path, prefix, &mut found);
            }
        }
        found
    }

    fn translations(&self, prefix: &str) -> Vec<Key> {
        let mut found = Vec::new();
        for directory in [
            "lang".to_owned(),
            "resources/lang".to_owned(),
            format!("{FRAMEWORK}/src/Illuminate/Translation/lang"),
        ] {
            for (file, path) in self.files(&directory) {
                let Some(name) = file.strip_suffix(".php") else {
                    continue;
                };
                // `ja/auth` か `vendor/package/ja/auth`。
                let name = match name.strip_prefix("vendor/") {
                    Some(name) => {
                        let mut parts = name.splitn(3, '/');
                        let package = parts.next();
                        package
                            .zip(parts.nth(1))
                            .map(|(p, group)| format!("{p}::{group}"))
                    }
                    None => name.split_once('/').map(|(_, group)| group.to_owned()),
                };
                if let Some(name) = name {
                    self.entries(&name, path, prefix, &mut found);
                }
            }
            let files = fs::read_dir(self.root.join(directory))
                .into_iter()
                .flatten();
            let mut files: Vec<_> = files.flatten().map(|file| file.path()).collect();
            files.retain(|path| path.extension().is_some_and(|kind| kind == "json"));
            files.sort();
            for path in files {
                let source = (self.read)(&path).unwrap_or_default();
                let keys = entries::of_json(&source).into_iter();
                found.extend(keys.map(|(name, range)| Key {
                    name,
                    path: path.clone(),
                    range,
                }));
            }
        }
        found
    }

    /// 配列を返すファイル `path` の、キーの名前。`file` は、そのファイルの名前。
    fn entries(&self, file: &str, path: PathBuf, prefix: &str, found: &mut Vec<Key>) {
        if !starts_with(file, prefix) && !starts_with(prefix, &format!("{file}.")) {
            return;
        }
        found.push(whole(file.to_owned(), path.clone()));
        let Some(source) = (self.read)(&path) else {
            return;
        };
        let arena = LocalArena::new();
        let keys = entries::of_program(parse(&arena, &source)).into_iter();
        found.extend(keys.map(|(name, range)| Key {
            name: format!("{file}.{name}"),
            path: path.clone(),
            range,
        }));
    }

    fn routes(&self) -> Vec<Key> {
        let vendor = self.root.join("vendor");
        let files: HashSet<&Path> = self.index.files_with("Route").collect();
        let files = files
            .into_iter()
            .filter(|path| path.starts_with(self.root) && !path.starts_with(&vendor));
        let mut routes = HashMap::new();
        for path in files {
            let Some(source) = (self.read)(path) else {
                continue;
            };
            let arena = LocalArena::new();
            let program = Syntax::of(path).parse(&arena, &source);
            routes.insert(path, routes::of_program(program, path, self.root));
        }
        let mut found = Vec::new();
        for (path, file) in &routes {
            for prefix in prefixes(path, &routes, 0) {
                found.extend(file.names.iter().map(|(name, range)| Key {
                    name: format!("{prefix}{name}"),
                    path: path.to_path_buf(),
                    range: *range,
                }));
            }
        }
        found.sort_by(|a, b| (&a.path, a.range).cmp(&(&b.path, b.range)));
        found
    }

    fn environment(&self) -> Vec<Key> {
        let mut found: Vec<Key> = Vec::new();
        for file in [".env", ".env.example"] {
            let path = self.root.join(file);
            let source = (self.read)(&path).unwrap_or_default();
            let names = entries::of_environment(&source).into_iter();
            found.extend(names.map(|(name, range)| Key {
                name,
                path: path.clone(),
                range,
            }));
        }
        found
    }
}

/// ファイル `path` のあるアプリの場所。
fn root_of<'p>(path: &'p Path, index: &Index) -> Option<&'p Path> {
    let mut directories = path.ancestors().skip(1);
    directories.find(|directory| index.file(&directory.join("bootstrap/app.php")).is_some())
}

/// 設定の `view.paths` を書き換えているか。読むだけのものは除く。
fn changes_view_paths(source: &[u8]) -> bool {
    let name = b"view.paths";
    memchr::memmem::find_iter(source, name).any(|at| {
        let before = source[..at.saturating_sub(1)].trim_ascii_end();
        let after = source.get(at + name.len() + 1..).unwrap_or_default();
        after.trim_ascii_start().starts_with(b"=>")
            || [&b"set("[..], b"push(", b"prepend("]
                .iter()
                .any(|call| before.ends_with(call))
    })
}

/// ルートのファイル `path` を読む所で、名前の前に付くもの。別の前置きで何度も読むことがある。
fn prefixes(path: &Path, routes: &HashMap<&Path, Routes>, depth: usize) -> Vec<String> {
    if depth > MAX_LOADS {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut is_loaded = false;
    for (loader, file) in routes {
        for load in file.loads.iter().filter(|load| load.path == path) {
            is_loaded = true;
            if let Some(prefix) = &load.prefix {
                let outer = prefixes(loader, routes, depth + 1).into_iter();
                found.extend(outer.map(|outer| format!("{outer}{prefix}")));
            }
        }
    }
    // どこかで、どれかのファイルに前置きを付けている。
    let may_be_prefixed = routes.values().any(|file| file.loads_unknown);
    if !is_loaded && (!may_be_prefixed || routes[path].loads_unknown) {
        found.push(String::new());
    }
    found.sort();
    found.dedup();
    found
}

fn whole(name: String, path: PathBuf) -> Key {
    Key {
        name,
        path,
        range: TextRange::at(0, 0),
    }
}

fn starts_with(name: &str, prefix: &str) -> bool {
    let start = name.as_bytes().get(..prefix.len());
    start.is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// `Forms\TextInput` を `forms.text-input` にする。
fn kebab(class: &str) -> String {
    let mut name = String::new();
    for letter in class.chars() {
        if letter == '\\' {
            name.push('.');
            continue;
        }
        if letter.is_ascii_uppercase() && !name.is_empty() && !name.ends_with('.') {
            name.push('-');
        }
        name.push(letter.to_ascii_lowercase());
    }
    name
}
