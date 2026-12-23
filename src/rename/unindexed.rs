//! 索引に入らないファイル（`bin/console`・YAML・Blade など）に書かれた、変える前の完全な名前。
//!
//! 書き方はファイルの種類ごとに違うので、編集はしない。種類を見分けず、`\` でつながった名前を文字として
//! 切り出し、名前の全体で比べる。

use std::collections::HashSet;
use std::fs::{self, DirEntry};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use rayon::prelude::*;

use super::located;
use crate::index::is_word_byte;
use crate::parse::TextRange;
use crate::references::{Location, Project, Stopped};

/// これより大きなファイルは調べない。人が書いた設定より、作られたデータのことが多い。
const MAX_SIZE: u64 = 1024 * 1024;
/// 先頭のこの長さに NUL があれば、バイナリとみなす。
const PROBED: usize = 8 * 1024;
/// どこにあっても調べないディレクトリ。
const SKIPPED: [&str; 4] = ["vendor", "node_modules", ".git", ".idea"];
/// プロジェクトの直下にあるときだけ調べないもの。`resources/views/storage` などは調べる。
const SKIPPED_AT_ROOT: [&str; 2] = ["var", "storage"];
/// 名前が残っても動きの変わらない、文書と記録。
const SKIPPED_EXTENSIONS: [&str; 5] = ["md", "rst", "txt", "log", "cache"];

/// 探す名前。大文字と小文字は区別しない。
#[derive(Default)]
pub(super) struct Names {
    /// クラス・関数・定数。
    symbols: HashSet<String>,
    /// 1 つもクラスが残らなくなる名前空間。
    namespaces: HashSet<String>,
}

impl Names {
    /// 名前空間のない `symbols` は、ただの単語と見分けられないので探さない。`namespaces` は小文字。
    pub fn new<'n>(
        symbols: impl IntoIterator<Item = &'n str>,
        namespaces: HashSet<String>,
    ) -> Self {
        let symbols = symbols.into_iter().filter(|name| name.contains('\\'));
        Self {
            symbols: symbols.map(str::to_ascii_lowercase).collect(),
            namespaces,
        }
    }

    /// `source` の中の、探す名前の範囲。
    fn find(&self, source: &[u8]) -> Vec<TextRange> {
        let mut found = Vec::new();
        let mut from = 0;
        while let Some(at) = source[from..].iter().position(|byte| *byte == b'\\') {
            let written = Written::at(source, from, from + at);
            let name = written.name.to_ascii_lowercase();
            let is_found = self.namespaces.contains(&name)
                || !written.is_prefix && self.symbols.contains(&name);
            if is_found {
                let length = written.end - written.start;
                found.push(TextRange::at(written.start, length));
            }
            from = written.next;
        }
        found
    }
}

/// `\` でつないで書かれた名前。
struct Written {
    start: usize,
    end: usize,
    /// 区切りを `\` 1 つに揃え、先頭の `\` を除いたもの。
    name: String,
    /// `App\Service\` のように、区切りで終わるか。
    is_prefix: bool,
    /// 続きを調べる位置。
    next: usize,
}

impl Written {
    /// `source[separator]` の `\` を含む名前。`from` より前は、もう調べた。
    fn at(source: &[u8], from: usize, separator: usize) -> Self {
        let count = |at: usize, is_part: fn(u8) -> bool| {
            let rest = source[at..].iter();
            rest.take_while(|byte| is_part(**byte)).count()
        };
        let backslashes = |at| count(at, |byte| byte == b'\\');
        let word = |at| count(at, is_word_byte);

        let before = source[from..separator].iter().rev();
        let mut start = separator - before.take_while(|byte| is_word_byte(**byte)).count();
        if start == separator {
            start += backslashes(separator);
        }
        let mut end = start + word(start);
        let mut name = String::from_utf8_lossy(&source[start..end]).into_owned();
        // JSON などでは `\\` で区切る。区切りと長さの違う `\` は、`\n` や正規表現の `\:` の始まり。
        let width = backslashes(end);
        let mut is_prefix = false;
        while !name.is_empty() && width > 0 && backslashes(end) == width {
            let length = word(end + width);
            is_prefix = length == 0;
            if is_prefix {
                break;
            }
            let part = end + width;
            end = part + length;
            name.push('\\');
            name.push_str(&String::from_utf8_lossy(&source[part..end]));
        }
        let next = if is_prefix { end + width } else { end };
        Self {
            start,
            end,
            name,
            is_prefix,
            next: next.max(separator + 1),
        }
    }
}

/// 索引に入らないファイルの中の `names` の、名前空間を含む範囲。ファイルと位置の順。
///
/// Blade は PHP の部分だけが索引にあるので、そこで見つけたもの（`known`）は除く。
///
/// # Errors
///
/// 取り消したとき。読めないファイルは飛ばす。
pub(super) fn mentions<'k>(
    project: &Project,
    names: &Names,
    known: impl Iterator<Item = &'k Location>,
) -> Result<Vec<Location>, Stopped> {
    // 作業フォルダーがなければ、`root` はディスク全体を指す。
    let is_whole_disk = project.root.parent().is_none();
    if is_whole_disk || names.symbols.is_empty() && names.namespaces.is_empty() {
        return Ok(Vec::new());
    }
    let found: Result<Vec<Vec<Location>>, Stopped> = files(project)?
        .into_par_iter()
        .map(|path| {
            proceed(project)?;
            let source = (project.read)(&path).unwrap_or_default();
            if source[..source.len().min(PROBED)].contains(&0) {
                return Ok(Vec::new());
            }
            let ranges = names.find(&source).into_iter();
            Ok(ranges.map(|range| located(&path, range)).collect())
        })
        .collect();
    let mut found = found?.concat();
    if !found.is_empty() {
        let known: HashSet<(&Path, u32)> =
            known.map(|place| (&*place.path, place.range.end)).collect();
        found.retain(|place| !known.contains(&(&*place.path, place.range.end)));
    }
    Ok(found)
}

fn proceed(project: &Project) -> Result<(), Stopped> {
    if project.cancelled.load(Ordering::Relaxed) {
        return Err(Stopped::Cancelled);
    }
    Ok(())
}

/// 調べるファイル。シンボリックリンクはたどらない。
fn files(project: &Project) -> Result<Vec<PathBuf>, Stopped> {
    let mut files = Vec::new();
    let mut pending = vec![project.root.to_owned()];
    while let Some(directory) = pending.pop() {
        proceed(project)?;
        let is_root = directory == project.root;
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let is_in = |names: &[&str]| names.iter().any(|skipped| name == *skipped);
            if kind.is_dir() {
                if !is_in(&SKIPPED) && !(is_root && is_in(&SKIPPED_AT_ROOT)) {
                    pending.push(entry.path());
                }
            } else if kind.is_file() && is_searched(&entry) {
                files.push(entry.path());
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn is_searched(entry: &DirEntry) -> bool {
    let path = entry.path();
    let extension = path.extension().and_then(|extension| extension.to_str());
    let is_indexed =
        extension == Some("php") && !path.as_os_str().as_encoded_bytes().ends_with(b".blade.php");
    !is_indexed
        && !extension.is_some_and(|extension| SKIPPED_EXTENSIONS.contains(&extension))
        && entry.metadata().is_ok_and(|found| found.len() <= MAX_SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `source` の中の、`App\Kernel` と、空になる名前空間 `App\Service`。
    fn found(source: &str) -> Vec<&str> {
        let names = Names::new(["App\\Kernel", "Kernel"], ["app\\service".into()].into());
        let ranges = names.find(source.as_bytes()).into_iter();
        ranges
            .map(|range| &source[range.start as usize..range.end as usize])
            .collect()
    }

    #[test]
    fn names_are_found_however_they_are_escaped() {
        for source in [
            "use App\\Kernel;",
            "new \\App\\Kernel()",
            "App\\Kernel",
            "    App\\Kernel: ~",
            "factory: ['@App\\Kernel', 'boot']",
            "{{ App\\Kernel::NAME }}",
            "<service id=\"App\\Kernel\"/>",
            "%env(enum:App\\Kernel:MODE)%",
            "app\\kernel",
        ] {
            let expected = if source.contains("app") {
                "app\\kernel"
            } else {
                "App\\Kernel"
            };
            assert_eq!(found(source), [expected], "{source}");
        }
        for source in [
            r#"{"class": "App\\Kernel"}"#,
            r#"{"class": "\\App\\Kernel::boot"}"#,
            r"message: '#^Method App\\Kernel\:\:boot\(\) of \(App\\Kernels\)#'",
            r#""App\\Kernel\n""#,
        ] {
            assert_eq!(found(source), [r"App\\Kernel"], "{source}");
        }
        let twice = "App\\Kernel|App\\Kernel";
        assert_eq!(found(twice).len(), 2);
    }

    #[test]
    fn longer_and_shorter_names_are_different() {
        for source in [
            "App\\KernelTest App\\Kernel\\Test My\\App\\Kernel MyApp\\Kernel App\\Kernel2",
            "\\My\\App\\Kernel App\\Kernel_ App\\Kernelé",
            r"App\\KernelTest App\\Kernel\\Test My\\App\\Kernel",
            // 名前空間としての `App\Kernel` は、クラスと別のもの。
            "App\\Kernel\\:",
            r#"{"App\\Kernel\\": "src/"}"#,
            "use App\\Kernel\\{A, B};",
            "App\\: App Kernel kernel \\Kernel App/Kernel App.Kernel",
            "\\ \\\\ \\\\\\ App\\",
            "",
        ] {
            assert_eq!(found(source), [""; 0], "{source}");
        }
    }

    #[test]
    fn a_namespace_is_found_with_and_without_its_end() {
        assert_eq!(found("App\\Service\\:"), ["App\\Service"]);
        assert_eq!(found("prefix: 'App\\Service'"), ["App\\Service"]);
        assert_eq!(found(r#"{"App\\Service\\": "s"}"#), [r"App\\Service"]);
        assert_eq!(found("App\\Services\\: App\\Service\\Mail: ~"), [""; 0]);
    }
}
