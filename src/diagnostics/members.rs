// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Bridge/TolerantParser/Diagnostics/MissingMemberProvider.php @ 8244fb37

//! 見つからないメンバーが、本当にないと言い切れるか。
//!
//! Phpactor は宣言された型だけで決めるが、実際の値は子クラスのことがある。子クラスにもないときだけ、ないとする。

use std::path::Path;

use foldhash::HashSet;
use mago_allocator::LocalArena;

use super::Read;
use super::context::Context;
use crate::index::{Class, ClassKind, Index, MemberKind};
use crate::parse::Syntax;
use crate::stubs;
use crate::types::Type;

/// 宣言しなくても、メンバーを読めるようにするクラス。`__get` のように宣言には書かれていない。
const OPEN: [&str; 12] = [
    "stdClass",
    "SimpleXMLElement",
    "ArrayObject",
    "ArrayIterator",
    "FFI",
    "FFI\\CData",
    "PDORow",
    "COM",
    "DOTNET",
    "variant",
    // 知らないメソッドを、中の反復子に渡す。
    "IteratorIterator",
    "RecursiveIteratorIterator",
];

/// テストで、どのクラスの代わりにもなる値の型。
const DOUBLES: [&str; 5] = [
    "PHPUnit\\Framework\\MockObject\\MockObject",
    "PHPUnit\\Framework\\MockObject\\Stub",
    "Mockery\\MockInterface",
    "Mockery\\LegacyMockInterface",
    "Prophecy\\Prophecy\\ObjectProphecy",
];

/// [`DOUBLES`] が索引にないときに、代わりのもののメソッドとみなす名前。
const UNINDEXED_DOUBLES: [&str; 6] = [
    "expects",
    "method",
    "shouldReceive",
    "shouldHaveReceived",
    "willReturn",
    "reveal",
];

/// [`may_be_created`] で読むファイルの数の上限。超えれば、作るかもしれないとする。
const MAX_FILES: usize = 50;

/// `object` のクラスにも、その子孫にも、メンバー `name` がないと言い切れれば、そのクラス。
///
/// `is_exact` なら、子孫のオブジェクトではない。
pub(super) fn certain_owner<'a>(
    index: &'a Index,
    object: &Type,
    kind: MemberKind,
    name: &str,
    is_exact: bool,
) -> Option<&'a Class> {
    // `__construct` などは、宣言がなくても呼べるものがある。
    if name.starts_with("__") {
        return None;
    }
    let (path, class) = index.classes(class_name(object)?).next()?;
    let is_foreign = path.is_none_or(|path| path.iter().any(|part| part == "vendor"));
    // 値はいつも子クラスのもので、その子クラスが索引にないことがある。トレイトは、使う側のメンバーも使える。
    let is_open = !is_exact
        && match class.kind {
            ClassKind::Trait => true,
            ClassKind::Interface => is_foreign,
            ClassKind::Class | ClassKind::Enum => class.r#abstract,
        };
    let mut files = HashSet::default();
    if is_open && !matches!(kind, MemberKind::Constant | MemberKind::Case)
        || class.kind == ClassKind::Trait
        || !is_closed(index, class, (kind, name), &mut files)
    {
        return None;
    }
    // PECL の `Redis` は索引にないので、別名の `Redis`（ファサード）と取り違えていることがある。
    let last = class.name.rsplit('\\').next().unwrap_or(&class.name);
    if stubs::is_known_elsewhere(last) {
        return None;
    }
    let has_member = |class: &str| match kind {
        MemberKind::Method => index.method(class, name).is_some(),
        MemberKind::Property => index.property(class, name).is_some(),
        MemberKind::Constant | MemberKind::Case => index.constant(class, name).is_some(),
    };
    let has_doubles = DOUBLES.iter().any(|double| index.class(double).is_some());
    if DOUBLES.iter().any(|double| has_member(double))
        // PHPUnit を、別に入れて動かすことがある。
        || !has_doubles && UNINDEXED_DOUBLES.iter().any(|n| n.eq_ignore_ascii_case(name))
    {
        return None;
    }
    let descendants = index.descendants(&class.name);
    let mut descendants: Vec<&Class> = descendants.iter().map(|(_, class)| *class).collect();
    if is_exact {
        descendants.clear();
    } else if path.is_none() {
        // `descendants` は、標準のクラスを含まない。
        let all = index.all_classes();
        descendants.extend(all.filter(|other| index.is_subclass(&other.name, &class.name)));
    }
    let is_absent = descendants.iter().all(|descendant| {
        !has_member(&descendant.name) && is_closed(index, descendant, (kind, name), &mut files)
    });
    // すべてのファイルの単語を引くので、最後に調べる。
    let is_marked = |word: &str| index.files_with(word).any(|path| files.contains(path));
    let is_certain = is_absent
        // `class_alias` と一緒に書いた宣言は、道具に見せるだけのことがある。
        && !is_marked("class_alias")
        && !(kind == MemberKind::Property && is_marked("AllowDynamicProperties"));
    is_certain.then_some(class)
}

/// 合併型では、どのクラスの値かが分からない。
fn class_name(object: &Type) -> Option<&str> {
    let object = match object {
        Type::Nullable(inner) => inner,
        other => other,
    };
    object.class_name().map(|name| &**name)
}

/// 宣言のないプロパティ `name` を、`object` に代入で作るコードがあるかもしれないか。
///
/// 索引は代入を持たないので、ファイルを読んで確かめる。
pub(super) fn may_be_created(index: &Index, read: &Read, object: &Type, name: &str) -> bool {
    let Some(class) = class_name(object).and_then(|name| index.class(name)) else {
        return true;
    };
    let ancestors = index.ancestors(class);
    let own = index.classes(&class.name).chain(ancestors.classes);
    let own = own.filter_map(|(path, _)| path);
    let descendants = index.descendants(&class.name);
    let own: HashSet<&Path> = own
        .chain(descendants.iter().map(|(path, _)| *path))
        .collect();
    let writers: HashSet<&Path> = index.files_with(name).collect();
    if own.len() + writers.len() > MAX_FILES {
        return true;
    }
    own.union(&writers).any(|path| {
        // 消えたファイルは、使われない。
        read(path).is_some_and(|source| {
            let context = Context::of(Syntax::of(path).parse(&LocalArena::new(), &source));
            context.writes(name) || own.contains(path) && context.writes_unknown
        })
    })
}

/// 宣言をすべて知っていて、宣言のないメンバーを受け取らないクラスか。調べた宣言のファイルを `files` に足す。
fn is_closed<'a>(
    index: &'a Index,
    class: &'a Class,
    (kind, name): (MemberKind, &str),
    files: &mut HashSet<&'a Path>,
) -> bool {
    let ancestors = index.ancestors(class);
    if !ancestors.unknown.is_empty() {
        return false;
    }
    let ancestors = ancestors
        .classes
        .iter()
        .map(|(path, class)| (*path, *class));
    let declared = index.classes(&class.name);
    // 同じ名前の宣言が複数あれば、どれが使われるか分からないので、すべてを調べる。
    declared.chain(ancestors).all(|(path, class)| {
        if OPEN
            .iter()
            .any(|open| open.eq_ignore_ascii_case(&class.name))
        {
            return false;
        }
        files.extend(path);
        let documented = class.documented.as_ref();
        if documented.is_some_and(|docs| !docs.mixins.is_empty()) {
            return false;
        }
        let magic: &[&str] = match kind {
            MemberKind::Method => &["__call", "__callStatic"],
            MemberKind::Property => &["__get"],
            MemberKind::Constant | MemberKind::Case => &[],
        };
        let has_magic = class.methods.iter().any(|method| {
            let mut magic = magic.iter();
            magic.any(|magic| magic.eq_ignore_ascii_case(&method.name))
        });
        // 古い版の PHP には、いまはないメンバーがある。
        let is_removed =
            path.is_none() && stubs::is_known_elsewhere(&format!("{}::{name}", class.name));
        !is_removed && !declares(class, kind, name) && !has_magic
    })
}

/// `class` の宣言の中に、メンバー `name` があるか。
fn declares(class: &Class, kind: MemberKind, name: &str) -> bool {
    match kind {
        MemberKind::Method => {
            let mut methods = class.methods.iter();
            methods.any(|method| method.name.eq_ignore_ascii_case(name))
        }
        MemberKind::Property => class.properties.iter().any(|p| *p.name == *name),
        MemberKind::Constant | MemberKind::Case => class.constants.iter().any(|c| *c.name == *name),
    }
}
