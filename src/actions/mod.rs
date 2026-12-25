//! 書いたコードの直し方の提案。
//!
//! 提案は、尋ねられた範囲に要るものだけを作る。テンプレートには出さない（`use` 文を足せない）。

mod imports;
mod methods;
mod signature;

use std::path::Path;

use mago_allocator::LocalArena;

pub use crate::header::Edit;
use crate::index::Index;
use crate::locale::{Locale, localized};
use crate::parse::{Syntax, TextRange, parse};

/// ファイルの内容。読めなければ `None`。
pub type Read<'a> = dyn Fn(&Path) -> Option<Vec<u8>> + 'a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 見つからない名前の `use` を足す。
    Import,
    /// 使っていない `use` を 1 つ除く。
    RemoveImport,
    /// 使っていない `use` をすべて除く。並べ替えはしない。
    OrganizeImports,
    /// 未実装のメソッドを足す。
    Implement,
}

/// 何をする提案か。`use` 文は、`;` を除いたもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Title {
    Import(String),
    RemoveImport(String),
    RemoveUnusedImports,
    ImplementMethod(String),
    /// 足すメソッドの数。
    ImplementMethods(usize),
}

impl Title {
    /// 利用者に見せる文。
    #[must_use]
    pub fn text(&self, locale: Locale) -> String {
        match self {
            Self::Import(statement) => {
                localized!(locale, "Add `{statement}`", "`{statement}` を追加")
            }
            Self::RemoveImport(statement) => localized!(
                locale,
                "Remove unused `{statement}`",
                "使っていない `{statement}` を削除"
            ),
            Self::RemoveUnusedImports => localized!(
                locale,
                "Remove all unused `use` statements",
                "使っていない `use` をすべて削除"
            ),
            Self::ImplementMethod(name) => localized!(
                locale,
                "Implement method `{name}`",
                "未実装のメソッド `{name}` を追加"
            ),
            Self::ImplementMethods(count) => localized!(
                locale,
                "Implement {count} missing methods",
                "未実装のメソッドを追加（{count} 個）"
            ),
        }
    }
}

/// 提案 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub kind: Kind,
    pub title: Title,
    /// 位置の順。同じ位置のものは、書く順。範囲は重ならない。
    pub edits: Vec<Edit>,
    /// これで直る誤りの範囲。診断の範囲と同じ。
    pub fixes: Vec<TextRange>,
    /// ほかの直し方がない。
    pub is_only: bool,
}

/// `source` の `range` への提案。`index` には、`source` の宣言も入れておく。
///
/// `wants` は、その種類の提案が要るか。`everywhere` なら、ファイル全体への提案を `range` によらず出す。
#[must_use]
pub fn find(
    index: &Index,
    path: &Path,
    source: &str,
    range: TextRange,
    read: &Read,
    wants: &dyn Fn(Kind) -> bool,
    everywhere: bool,
) -> Vec<Action> {
    if Syntax::of(path).is_blade() {
        return Vec::new();
    }
    let arena = LocalArena::new();
    let program = parse(&arena, source.as_bytes());
    let mut found = Vec::new();
    if wants(Kind::Import) {
        found.extend(imports::missing(program, index, source, range));
    }
    if wants(Kind::Implement) {
        found.extend(methods::implement(
            program, index, path, source, range, read,
        ));
    }
    if wants(Kind::RemoveImport) || wants(Kind::OrganizeImports) {
        let unused = imports::unused(program, source, range, everywhere);
        found.extend(unused.into_iter().filter(|action| wants(action.kind)));
    }
    found
}

/// 端で接するものも含めて、重なるか。
fn touches(a: TextRange, b: TextRange) -> bool {
    a.start <= b.end && b.start <= a.end
}
