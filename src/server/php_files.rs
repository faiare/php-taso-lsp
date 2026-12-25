//! PHP の標準の宣言を、エディタで開けるファイルにする。
//!
//! 尋ねられたものだけを、利用者の一時ディレクトリに書く。古いものは OS が片付ける。

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, process};

use mago_allocator::LocalArena;

use super::pointed::declarations;
use super::query::same;
use crate::index::summarize;
use crate::infer::Symbol;
use crate::parse::parse;
use crate::references::short;
use crate::stubs;

/// ファイルを置くディレクトリ。エディタが正規化したパスを返してきても同じになるように、先に正規化する。
static DIRECTORY: LazyLock<PathBuf> = LazyLock::new(|| {
    let temporary = env::temp_dir();
    let temporary = temporary.canonicalize().unwrap_or(temporary);
    temporary.join(env!("CARGO_PKG_NAME"))
});

/// `path` が、ここで書いたファイルか。
pub fn contains(path: &Path) -> bool {
    path.starts_with(&*DIRECTORY)
}

/// 標準の宣言 `symbol` のあるファイル。なければ書く。
pub fn declaring(symbol: &Symbol) -> Option<PathBuf> {
    let (name, source) = stubs::sources().find(|(_, source)| declares(source, symbol))?;
    written(name, &source)
}

/// 標準の宣言のファイル `name` のパス。なければ書く。
fn written(name: &str, source: &[u8]) -> Option<PathBuf> {
    match write(&DIRECTORY, name, source) {
        Ok(path) => Some(path),
        Err(error) => {
            eprintln!("cannot write {name} to {}: {error}", DIRECTORY.display());
            None
        }
    }
}

/// 標準の宣言 `symbols` のどれかがあるファイル。なければ書く。
///
/// 1 つずつ [`declaring`] で探すと、何度も解析することになる。
pub fn declaring_any(symbols: &[&Symbol]) -> Vec<PathBuf> {
    let files = stubs::sources().filter(|(_, source)| {
        let arena = LocalArena::new();
        let declared = declarations(&summarize(parse(&arena, source)));
        let mut declared = declared.iter();
        declared.any(|(_, declared)| symbols.iter().any(|symbol| same(declared, symbol)))
    });
    files
        .filter_map(|(name, source)| written(name, &source))
        .collect()
}

fn declares(source: &[u8], symbol: &Symbol) -> bool {
    let name = match symbol {
        Symbol::Class(name) | Symbol::Function(name) | Symbol::GlobalConstant(name) => short(name),
        Symbol::Method { class, .. }
        | Symbol::Property { class, .. }
        | Symbol::Constant { class, .. } => short(class),
        Symbol::Variable(_) => return false,
    };
    // 名前のないファイルは、解析しない。
    let name = name.as_bytes();
    source.windows(name.len()).any(|written| written == name) && {
        let arena = LocalArena::new();
        let declared = declarations(&summarize(parse(&arena, source)));
        declared.iter().any(|(_, declared)| same(declared, symbol))
    }
}

/// `directory` の `name` を、内容が `source` の読み取り専用のファイルにする。
///
/// ほかのサーバーが同時に書いても、途中の内容は見えない。
fn write(directory: &Path, name: &str, source: &[u8]) -> io::Result<PathBuf> {
    static WRITTEN: AtomicUsize = AtomicUsize::new(0);

    match DirBuilder::new().mode(0o700).create(directory) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let number = WRITTEN.fetch_add(1, Ordering::Relaxed);
    let temporary = directory.join(format!(".{}-{number}", process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let path = directory.join(name);
    let written = ensure_private(directory, &file).and_then(|()| {
        if fs::read(&path).is_ok_and(|before| before == source) {
            return fs::remove_file(&temporary);
        }
        file.write_all(source)?;
        file.set_permissions(Permissions::from_mode(0o400))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&temporary, &path)
    });
    if written.is_err() {
        fs::remove_file(&temporary).ok();
    }
    written.map(|()| path)
}

/// `directory` が、`own`（自分の作ったファイル）と同じ利用者だけが書けるディレクトリであること。
///
/// 一時ディレクトリを利用者どうしで共有する環境では、ほかの人が先に作っていることがある。
fn ensure_private(directory: &Path, own: &File) -> io::Result<()> {
    let found = fs::symlink_metadata(directory)?;
    if found.is_dir() && found.uid() == own.metadata()?.uid() && found.mode() & 0o022 == 0 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "other users can write to the directory",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 空のディレクトリの下の、まだないパス。
    fn fresh(name: &str) -> PathBuf {
        let parent = env::temp_dir().join(format!("php-taso-lsp-test-{}-{name}", process::id()));
        fs::remove_dir_all(&parent).ok();
        fs::create_dir_all(&parent).unwrap();
        parent.join("files")
    }

    fn entries(directory: &Path) -> usize {
        fs::read_dir(directory).unwrap().count()
    }

    #[test]
    fn written_files_are_private_and_read_only() {
        let directory = fresh("private");
        let path = write(&directory, "Core/a.php", b"one").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"one");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o400);
        assert_eq!(fs::metadata(&directory).unwrap().mode() & 0o777, 0o700);

        // 同じ内容なら、エディタに読み直させない。
        let before = fs::metadata(&path).unwrap().ino();
        write(&directory, "Core/a.php", b"one").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().ino(), before);
        // 別の版のサーバーが書いたものは、置き換える。
        write(&directory, "Core/a.php", b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(
            (entries(&directory), entries(&directory.join("Core"))),
            (1, 1)
        );
        fs::remove_dir_all(directory.parent().unwrap()).unwrap();
    }

    #[test]
    fn directories_others_can_write_are_not_used() {
        let directory = fresh("shared");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, Permissions::from_mode(0o777)).unwrap();
        assert!(write(&directory, "a.php", b"one").is_err());
        assert_eq!(entries(&directory), 0);

        // シンボリックリンクの先は、確かめた後で変えられることがある。
        let link = directory.with_file_name("link");
        fs::set_permissions(&directory, Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&directory, &link).unwrap();
        assert!(write(&link, "a.php", b"one").is_err());
        assert_eq!(entries(&directory), 0);
        fs::remove_dir_all(directory.parent().unwrap()).unwrap();
    }

    #[test]
    fn simultaneous_writes_leave_one_whole_file() {
        let directory = fresh("simultaneous");
        let source = vec![b'a'; 1 << 20];
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let path = write(&directory, "a.php", &source).unwrap();
                    assert!(fs::read(path).unwrap() == source);
                });
            }
        });
        assert_eq!(entries(&directory), 1);
        fs::remove_dir_all(directory.parent().unwrap()).unwrap();
    }
}
