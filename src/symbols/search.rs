//! プロジェクト全体からの、名前による宣言の検索。
//!
//! 索引だけで上限まで選び（[`select`]）、選んだもののファイルだけを読んで場所を決める（[`locate`]）。

use std::path::Path;
use std::sync::atomic::Ordering;

use mago_syntax::cst::Program;

use super::Kind;
use crate::completion::{closeness, starts_with};
use crate::index::{FileSummary, summarize};
use crate::parse::TextRange;
use crate::references::{Project, Stopped, constant_name};

/// 答える数の上限。プロジェクトの中と外（`vendor` など）のそれぞれに使う。合わせて数えると、ありふれた文字を
/// 含む中の名前だけで埋まり、外のクラスは名前を全部打っても出てこない。
const LIMIT: usize = 100;

/// 索引にある宣言。名前と種類が同じなら、同じものとみなす。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Declared<'a> {
    /// 名前空間と `$` を除いた名前。
    pub name: &'a str,
    pub kind: Kind,
    /// メンバーでは、クラスの完全な名前。ほかは名前空間で、なければ空。
    pub container: &'a str,
}

/// `query` の文字が、大文字と小文字を区別せずに順に現れる名前。よく合うものから並べ、プロジェクトの外の
/// ものは後にする。`$` で始まる `query` では、プロパティだけを探す。
///
/// PHP の標準の宣言は、ソースがないので含まない。
///
/// # Errors
///
/// 取り消したとき。
pub fn select<'a>(
    project: &Project<'a>,
    query: &str,
) -> Result<Vec<(&'a Path, Declared<'a>)>, Stopped> {
    let (query, only_properties) = match query.strip_prefix('$') {
        Some(name) => (name, true),
        None => (query, false),
    };
    let mut inside = Best::default();
    let mut outside = Best::default();
    for (path, summary) in project.index.files() {
        if project.cancelled.load(Ordering::Relaxed) {
            return Err(Stopped::Cancelled);
        }
        let found = if project.is_outside(path) {
            &mut outside
        } else {
            &mut inside
        };
        each(summary, &mut |declared, _| {
            let Declared { name, kind, .. } = declared;
            if contains(name, query) && (!only_properties || kind == Kind::Property) {
                // 補完と同じ順。始まりの合わない名前は、補完にはない。
                let closeness = (!starts_with(name, query), closeness(name, query));
                found.push((closeness, name.len(), declared, path));
            }
        });
    }
    let selected = [inside, outside].into_iter().flat_map(Best::sorted);
    Ok(selected
        .map(|(.., declared, path)| (path, declared))
        .collect())
}

/// 小さい方から [`LIMIT`] 個。1 文字の検索では何万もの名前が合うので、全部はためない。
struct Best<T> {
    kept: Vec<T>,
    /// これより小さくないものは、もう選ばれない。
    bound: Option<T>,
}

impl<T> Default for Best<T> {
    fn default() -> Self {
        Self {
            kept: Vec::new(),
            bound: None,
        }
    }
}

impl<T: Ord + Copy> Best<T> {
    fn push(&mut self, item: T) {
        if self.bound.as_ref().is_some_and(|bound| item >= *bound) {
            return;
        }
        self.kept.push(item);
        if self.kept.len() > LIMIT * 8 {
            let (_, bound, _) = self.kept.select_nth_unstable(LIMIT);
            self.bound = Some(*bound);
            self.kept.truncate(LIMIT);
        }
    }

    fn sorted(mut self) -> Vec<T> {
        // 同じ宣言が 2 つあっても、区別はないので順は問わない。
        self.kept.sort_unstable();
        self.kept.truncate(LIMIT);
        self.kept
    }
}

/// `wanted` それぞれの、`program` の中の名前の範囲。もうなければ `None`。
///
/// 同じ名前の宣言が 2 つあり、`wanted` にも 2 つあれば、書かれた順に 1 つずつ答える。
#[must_use]
pub fn locate(program: &Program, wanted: &[Declared]) -> Vec<Option<TextRange>> {
    let summary = summarize(program);
    let mut here = Vec::new();
    each(&summary, &mut |declared, range| {
        here.push(Some((declared, range)))
    });
    let found = wanted.iter().map(|wanted| {
        let mut left = here.iter_mut();
        let found = left.find(|here| here.is_some_and(|(declared, _)| declared == *wanted))?;
        found.take().map(|(_, range)| range)
    });
    found.collect()
}

/// `query` の文字が、順に `name` に現れるか。
fn contains(name: &str, query: &str) -> bool {
    let mut left = name.bytes();
    query
        .bytes()
        .all(|byte| left.any(|other| other.eq_ignore_ascii_case(&byte)))
}

/// `summary` の宣言と、名前の範囲。書きかけで、名前のないものは除く。
fn each<'a>(summary: &'a FileSummary, found: &mut dyn FnMut(Declared<'a>, TextRange)) {
    let mut found = |declared: Declared<'a>, range| {
        if !declared.name.trim().is_empty() {
            found(declared, range);
        }
    };
    let mut outer = |name: &'a str, kind, range| {
        let (container, name) = name.rsplit_once('\\').unwrap_or(("", name));
        let declared = Declared {
            name,
            kind,
            container,
        };
        found(declared, range);
    };
    for class in &summary.classes {
        outer(&class.name, Kind::of_class(class.kind), class.range);
    }
    for function in &summary.functions {
        outer(&function.name, Kind::Function, function.range);
    }
    for constant in &summary.constants {
        outer(&constant.name, Kind::Constant, constant_name(constant));
    }
    for class in &summary.classes {
        let mut member = |name: &'a str, kind, range| {
            let declared = Declared {
                name,
                kind,
                container: &class.name,
            };
            found(declared, range);
        };
        for method in &class.methods {
            member(&method.name, Kind::of_method(&method.name), method.range);
        }
        for property in &class.properties {
            member(&property.name, Kind::Property, property.range);
        }
        for constant in &class.constants {
            let kind = if constant.value.is_none() {
                Kind::Case
            } else {
                Kind::Constant
            };
            member(&constant.name, kind, constant.range);
        }
    }
}
