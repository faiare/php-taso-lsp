//! 未実装のメソッドを足す提案。

use std::path::Path;

use mago_allocator::LocalArena;
use mago_syntax::cst::{ClassLikeMember, MethodBody, Node, Program};

use super::signature::{Declared, Signature, Writer};
use super::{Action, Kind, Read, Title, touches};
use crate::header::{Edit, Header, indent, newline};
use crate::index::{Class, ClassKind, Function, Index, anonymous_class};
use crate::parse::{Syntax, TextRange};
use crate::references::short;
use crate::stubs;

/// 列挙型には PHP が実装を加え、クラスには実装できないインターフェース。
const OF_ENUMS: [&str; 2] = ["UnitEnum", "BackedEnum"];
/// 決まったクラスを継承しないと、実装できないインターフェース。
const OF_BUILTINS: [&str; 2] = ["Throwable", "DateTimeInterface"];

/// クラスの構文のうち、書き足すのに要るもの。
struct Syntactic<'a> {
    node: Node<'a, 'a>,
    /// 名前。無名クラスでは `None`。
    name: Option<TextRange>,
    /// 修飾子から `{` まで。
    head: TextRange,
    /// `{` から `}` まで。
    body: TextRange,
    members: &'a [ClassLikeMember<'a>],
}

/// `range` が宣言の始まりから `{` までに触れるクラスに、足りないメソッドを足す。
///
/// 足りないものがすべて分かり、すべて書けるときだけ答える。
pub(super) fn implement(
    program: &Program,
    index: &Index,
    path: &Path,
    source: &str,
    range: TextRange,
    read: &Read,
) -> Option<Action> {
    let mut found = None;
    innermost(Node::Program(program), range, &mut found);
    let syntax = found.filter(|_| !program.has_errors())?;
    let header = Header::at(program, syntax.head.start as usize);
    let anonymous;
    let class = if let Node::AnonymousClass(class) = syntax.node {
        anonymous = anonymous_class(program, class, &header.names);
        &anonymous
    } else {
        let mut classes = index.file(path)?.classes.iter();
        classes.find(|class| Some(class.range) == syntax.name)?
    };
    let groups = missing(index, class)?;
    if groups.is_empty() {
        return None;
    }
    let signatures = signatures(index, &groups, read)?;
    let mut writer = Writer::new(index, source, header);
    let written = signatures
        .iter()
        .map(|signature| signature.write(&mut writer));
    let written: Vec<String> = written.collect();
    let title = match &signatures[..] {
        [only] => Title::ImplementMethod(only.name.to_string()),
        all => Title::ImplementMethods(all.len()),
    };
    let mut edits = writer.imports();
    edits.push(body(source, &syntax, &written));
    Some(Action {
        kind: Kind::Implement,
        title,
        edits,
        fixes: Vec::new(),
        is_only: true,
    })
}

fn innermost<'a>(node: Node<'a, 'a>, range: TextRange, found: &mut Option<Syntactic<'a>>) {
    let around = TextRange::of(&node);
    if !matches!(node, Node::Program(_)) && !touches(around, range) {
        return;
    }
    let parts = match node {
        Node::Class(class) => {
            let modifier = class.modifiers.first().map(TextRange::of);
            let start = modifier.unwrap_or(TextRange::of(&class.class)).start;
            let name = Some(TextRange::of(&class.name));
            Some((
                name,
                start,
                class.left_brace,
                class.right_brace,
                &class.members,
            ))
        }
        Node::Enum(class) => {
            let start = TextRange::of(&class.r#enum).start;
            let name = Some(TextRange::of(&class.name));
            Some((
                name,
                start,
                class.left_brace,
                class.right_brace,
                &class.members,
            ))
        }
        Node::AnonymousClass(class) => {
            let start = TextRange::of(&class.new).start;
            Some((
                None,
                start,
                class.left_brace,
                class.right_brace,
                &class.members,
            ))
        }
        _ => None,
    };
    if let Some((name, start, left, right, members)) = parts {
        let (left, right) = (TextRange::of(&left), TextRange::of(&right));
        let head = TextRange {
            start,
            end: left.end,
        };
        if touches(head, range) {
            *found = Some(Syntactic {
                node,
                name,
                head,
                body: TextRange {
                    start: left.start,
                    end: right.end,
                },
                members: members.as_slice(),
            });
        }
    }
    node.visit_children(|child| innermost(child, range, found));
}

/// 同じ名前の抽象メソッドの宣言すべて。近いものから並べる。
type Group<'a> = Vec<(&'a Class, &'a Function)>;

/// `class` に中身のないメソッド。足りないと言い切れないものがあれば `None`。
fn missing<'a>(index: &'a Index, class: &'a Class) -> Option<Vec<Group<'a>>> {
    let is_enum = class.kind == ClassKind::Enum;
    if class.r#abstract || !(is_enum || class.kind == ClassKind::Class) {
        return None;
    }
    // 自分の中の抽象メソッドは、足しても直らない。
    let has_own = class.methods.iter().any(|method| method.r#abstract);
    if has_own || !index.ancestors(class).unknown.is_empty() {
        return None;
    }
    // `Traversable` は、`Iterator` か `IteratorAggregate` を選んで実装しないといけない。
    let is_below = |name| {
        index
            .lineage(class)
            .any(|(c, _)| c.name.eq_ignore_ascii_case(name))
    };
    if is_below("Traversable") && !is_below("Iterator") && !is_below("IteratorAggregate") {
        return None;
    }
    let is_implemented = |name: &str| {
        let found = index.implementation(class, name);
        found.is_some_and(|(owner, method)| {
            // 親の `private` のメソッドは、インターフェースを満たさない。
            !method.private || owner.kind == ClassKind::Trait || std::ptr::eq(owner, class)
        })
    };
    let is_any = |owner: &Class, names: &[&str]| {
        let mut names = names.iter();
        names.any(|name| owner.name.eq_ignore_ascii_case(name))
    };
    let mut groups: Vec<Group> = Vec::new();
    for (owner, _) in index.lineage(class) {
        let aliased = owner.aliases.iter().any(|alias| {
            let method = index.method(&owner.name, &alias.alias);
            method.is_some_and(|method| method.member.r#abstract) && !is_implemented(&alias.alias)
        });
        if aliased {
            return None;
        }
        let is_of_enums = is_any(owner, &OF_ENUMS);
        if is_enum && is_of_enums {
            continue;
        }
        for method in owner.methods.iter().filter(|method| method.r#abstract) {
            let same = |group: &&mut Group| group[0].1.name.eq_ignore_ascii_case(&method.name);
            if let Some(group) = groups.iter_mut().find(same) {
                group.push((owner, method));
            } else if !is_implemented(&method.name) {
                if is_of_enums || is_any(owner, &OF_BUILTINS) {
                    return None;
                }
                groups.push(vec![(owner, method)]);
            }
        }
    }
    Some(groups)
}

/// `groups` それぞれの、すべての宣言を満たす宣言。
fn signatures(index: &Index, groups: &[Group], read: &Read) -> Option<Vec<Signature>> {
    let mut owners: Vec<&Class> = Vec::new();
    for (owner, _) in groups.iter().flatten() {
        if !owners.iter().any(|known| std::ptr::eq(*known, *owner)) {
            owners.push(owner);
        }
    }
    // 1 つのクラスのファイルは、1 度だけ読む。
    let mut declared: Vec<Vec<Option<Signature>>> = groups
        .iter()
        .map(|group| group.iter().map(|_| None).collect())
        .collect();
    for owner in owners {
        let mut places = Vec::new();
        for (number, group) in groups.iter().enumerate() {
            let mut group = group.iter();
            let at = group.position(|(other, _)| std::ptr::eq(*other, owner));
            places.extend(at.map(|at| (number, at)));
        }
        let names = places
            .iter()
            .map(|(number, at)| &*groups[*number][*at].1.name);
        let names: Vec<&str> = names.collect();
        let found = declarations(index, owner, &names, read)?;
        for ((number, at), signature) in places.into_iter().zip(found) {
            declared[number][at] = Some(signature);
        }
    }
    let chosen = groups.iter().zip(declared).map(|(group, declared)| {
        let mut declared = declared.into_iter().collect::<Option<Vec<Signature>>>()?;
        let at = (0..declared.len()).find(|at| {
            let (owner, _) = group[*at];
            let mut others = group.iter().zip(&declared);
            others.all(|((other, _), signature)| {
                // 継承した宣言を書き直したものは、もとの宣言も満たす。
                index.is_subclass(&owner.name, &other.name) || declared[*at].satisfies(signature)
            })
        })?;
        Some(declared.swap_remove(at))
    });
    chosen.collect()
}

/// `owner` の抽象メソッド `names` の宣言を、宣言したファイルから読む。
fn declarations(
    index: &Index,
    owner: &Class,
    names: &[&str],
    read: &Read,
) -> Option<Vec<Signature>> {
    let arena = LocalArena::new();
    let signatures = |syntax: Syntax, source: &[u8]| {
        let program = syntax.parse(&arena, source);
        let declared = Declared {
            program,
            index,
            owner,
        };
        declared.signatures(names)
    };
    let mut places = index.classes(&owner.name);
    let (path, _) = places.find(|(_, class)| std::ptr::eq(*class, owner))?;
    if let Some(path) = path {
        return signatures(Syntax::of(path), &read(path)?);
    }
    let name = short(&owner.name).as_bytes();
    let has_name = |source: &[u8]| source.windows(name.len()).any(|written| written == name);
    stubs::sources()
        .filter(|(_, source)| has_name(source))
        .find_map(|(_, source)| signatures(Syntax::Php, &source))
}

/// クラスの終わりに `methods` を書く編集。字下げと `{` の位置は、クラスの中のものに合わせる。
fn body(source: &str, class: &Syntactic, methods: &[String]) -> Edit {
    let newline = newline(source);
    let line = |at: u32| {
        source[..at as usize]
            .rfind('\n')
            .map_or(0, |newline| newline + 1)
    };
    let begins_line = |at: u32| source[line(at)..at as usize].trim().is_empty();
    let close = class.body.end - 1;
    let outer = if begins_line(close) {
        indent_at(source, close)
    } else {
        indent_at(source, class.head.start)
    };
    let mut starts = class
        .members
        .iter()
        .map(|member| TextRange::of(member).start);
    let inner = match starts.find(|start| begins_line(*start)) {
        Some(start) => indent_at(source, start).to_owned(),
        None => format!("{outer}{}", unit(source)),
    };
    let opens_line = class.members.iter().find_map(|member| {
        let ClassLikeMember::Method(method) = member else {
            return None;
        };
        let MethodBody::Concrete(body) = &method.body else {
            return None;
        };
        Some(begins_line(TextRange::of(body).start))
    });
    let open = if opens_line.unwrap_or(true) {
        format!("{newline}{inner}{{")
    } else {
        " {".to_owned()
    };
    let methods = methods.iter();
    let methods = methods.map(|method| format!("{inner}{method}{open}{newline}{inner}}}{newline}"));
    let methods = methods.collect::<Vec<_>>().join(newline);
    let before = source[..close as usize].trim_end();
    // 前のメンバーとの間に、空行を 1 つ置く。
    let is_empty = before.len() == class.body.start as usize + 1;
    let gap = newline.repeat(if is_empty { 1 } else { 2 });
    Edit {
        range: TextRange::at(before.len(), close as usize - before.len()),
        text: format!("{gap}{methods}{outer}"),
    }
}

fn indent_at(source: &str, at: u32) -> &str {
    let at = at as usize;
    let line = source[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let text = &source[line..];
    let start = line + text.len() - text.trim_start_matches([' ', '\t']).len();
    indent(source, start.min(at))
}

/// ファイルの字下げ 1 段。字下げした行がなければ、空白 4 つ。
fn unit(source: &str) -> String {
    let lines = source.lines().filter_map(|line| {
        let text = line.trim_start_matches([' ', '\t']);
        // docblock の 2 行目からは、`*` をそろえるために 1 つ多い。
        let is_code = !text.trim().is_empty() && !text.starts_with('*');
        is_code.then(|| &line[..line.len() - text.len()])
    });
    let (tabs, spaces): (Vec<&str>, Vec<&str>) = lines
        .filter(|indent| !indent.is_empty())
        .partition(|indent| indent.starts_with('\t'));
    if tabs.len() > spaces.len() {
        return "\t".into();
    }
    let narrowest = spaces
        .iter()
        .map(|indent| indent.len())
        .filter(|n| *n > 1)
        .min();
    " ".repeat(narrowest.unwrap_or(4))
}
