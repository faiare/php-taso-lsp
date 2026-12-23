//! 参照の印を付けたソース。`«名前»` は宣言、`‹名前›` は確かな参照、`{?名前?}` は分からないもの。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use mago_allocator::LocalArena;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::Symbol;
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::references::{Location, Project, References};
use php_taso_lsp::stubs;

const MARKS: [&str; 6] = ["«", "»", "‹", "›", "{?", "?}"];

/// `/p` に置いた、印を除いたソース。
pub struct Marked {
    pub sources: BTreeMap<PathBuf, String>,
    pub expected: References,
    index: Index,
}

impl Marked {
    pub fn new(files: &[(&str, &str)]) -> Self {
        let mut expected = References::default();
        let mut sources = BTreeMap::new();
        for (name, marked) in files {
            let path = Path::new("/p").join(name);
            let (mut source, mut rest) = (String::new(), *marked);
            let mut start = 0;
            while let Some((at, mark)) = MARKS
                .iter()
                .filter_map(|mark| Some((rest.find(mark)?, *mark)))
                .min()
            {
                source.push_str(&rest[..at]);
                rest = &rest[at + mark.len()..];
                let list = match mark {
                    "»" => &mut expected.declarations,
                    "›" => &mut expected.references,
                    "?}" => &mut expected.maybe,
                    _ => {
                        start = source.len();
                        continue;
                    }
                };
                list.push(Location {
                    path: path.clone(),
                    range: TextRange::at(start, source.len() - start),
                });
            }
            source.push_str(rest);
            sources.insert(path, source);
        }
        for list in [
            &mut expected.declarations,
            &mut expected.references,
            &mut expected.maybe,
        ] {
            list.sort();
        }
        Self {
            index: index(&sources),
            sources,
            expected,
        }
    }

    /// 印のないソース。
    pub fn of(sources: BTreeMap<PathBuf, String>) -> Self {
        Self {
            index: index(&sources),
            sources,
            expected: References::default(),
        }
    }

    pub fn project<T>(&self, run: impl FnOnce(&Project) -> T) -> T {
        run(&Project {
            index: &self.index,
            root: Path::new("/p"),
            read: &|path| Some(self.sources.get(path)?.clone().into_bytes()),
            cancelled: &AtomicBool::new(false),
        })
    }

    /// 印を付けたソース。食い違いが読めるように、比べるときに使う。
    pub fn show(&self, found: &References) -> String {
        let mut marks: Vec<(&Location, &str, &str)> = Vec::new();
        marks.extend(found.declarations.iter().map(|l| (l, "«", "»")));
        marks.extend(found.references.iter().map(|l| (l, "‹", "›")));
        marks.extend(found.maybe.iter().map(|l| (l, "{?", "?}")));
        marks.sort();
        let mut sources = self.sources.clone();
        for (location, open, close) in marks.iter().rev() {
            let source = sources.get_mut(&location.path).unwrap();
            source.insert_str(location.range.end as usize, close);
            source.insert_str(location.range.start as usize, open);
        }
        let shown = sources
            .iter()
            .map(|(path, s)| format!("{}: {s}\n", path.display()));
        shown.collect()
    }
}

fn index(sources: &BTreeMap<PathBuf, String>) -> Index {
    let mut index = Index::with_php(stubs::summary());
    for (path, source) in sources {
        let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
        index.set(path.clone(), summary);
    }
    index
}

/// `«»` を付けた変数。
pub fn variable(marked: &Marked) -> Symbol {
    Symbol::Variable(marked.expected.declarations[0].range)
}

pub fn method(class: &str, name: &str) -> Symbol {
    Symbol::Method {
        class: class.into(),
        name: name.into(),
    }
}

pub fn property(class: &str, name: &str) -> Symbol {
    Symbol::Property {
        class: class.into(),
        name: name.into(),
    }
}

pub fn constant(class: &str, name: &str) -> Symbol {
    Symbol::Constant {
        class: class.into(),
        name: name.into(),
    }
}

/// サンプルの正解に書いた、変数でない記号。
pub fn parse_symbol(index: &Index, text: &str) -> Symbol {
    match text.split_once("::") {
        Some((class, name)) => match name.strip_prefix('$') {
            Some(name) => property(class, name),
            None if index.constant(class, name).is_some() => constant(class, name),
            None => method(class, name),
        },
        None if index.class(text).is_some() => Symbol::Class(text.into()),
        None if index.constants(text).next().is_some() => Symbol::GlobalConstant(text.into()),
        None => Symbol::Function(text.into()),
    }
}
