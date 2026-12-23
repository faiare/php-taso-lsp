//! 宣言のソースの docblock から、索引に持たないものを読む。

use mago_allocator::LocalArena;
use mago_syntax::comments::docblock::get_docblock_before_position;
use mago_syntax::cst::{Node, Program};

use super::pointed::declarations;
use super::query::{Snapshot, declared_ranges, declaring_files, same};
use crate::index::summarize;
use crate::infer::Symbol;
use crate::parse::{Syntax, TextRange};

/// 宣言の docblock の、最初のタグより前の文章。
pub(super) fn description(snapshot: &Snapshot, symbol: &Symbol) -> Option<String> {
    let mut files = declaring_files(&snapshot.index, symbol).into_iter();
    files.find_map(|path| {
        let source = snapshot.source(path)?;
        let arena = LocalArena::new();
        let program = Syntax::of(path).parse(&arena, &source);
        let declared = declarations(&summarize(program));
        let (name, _) = declared
            .into_iter()
            .find(|(_, other)| same(other, symbol))?;
        let docblock = docblock(program, Node::Program(program), name)?;
        Some(prose(&String::from_utf8_lossy(docblock))).filter(|text| !text.is_empty())
    })
}

/// `name` を宣言する節の、すぐ前の docblock。
fn docblock<'a>(program: &'a Program<'a>, node: Node<'a, 'a>, name: TextRange) -> Option<&'a [u8]> {
    let mut found = None;
    let declares = matches!(
        node,
        Node::Class(_)
            | Node::Interface(_)
            | Node::Trait(_)
            | Node::Enum(_)
            | Node::Function(_)
            | Node::Method(_)
            | Node::Property(_)
            | Node::ClassLikeConstant(_)
            | Node::EnumCase(_)
            | Node::Constant(_)
            | Node::FunctionLikeParameter(_)
    );
    if declares {
        let start = TextRange::of(&node).start;
        let docblock = get_docblock_before_position(program.trivia.as_slice(), start);
        found = docblock.map(|trivia| trivia.value);
    }
    node.visit_children(|child| {
        let range = TextRange::of(&child);
        if range.start <= name.start && name.end <= range.end {
            found = self::docblock(program, child, name).or(found.filter(|_| !is_member(child)));
        }
    });
    found
}

/// 外側の docblock が当てはまらない、別の宣言か。
fn is_member(node: Node) -> bool {
    matches!(
        node,
        Node::ClassLikeMember(_) | Node::FunctionLikeParameterList(_)
    )
}

fn prose(docblock: &str) -> String {
    let inner = docblock.trim_start_matches("/**").trim_end_matches("*/");
    let lines = inner.lines().map(|line| {
        let line = line.trim();
        line.strip_prefix('*').unwrap_or(line).trim()
    });
    let lines = lines.take_while(|line| !line.starts_with('@'));
    lines.collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// `@method`・`@property` の、名前の後に書かれたもの。
pub(super) struct Tag {
    /// `@method` に書かれたままの引数。括弧を含む。
    pub parameters: Option<String>,
    /// 同じ行の残りの文章。
    pub description: Option<String>,
}

pub(super) fn tag(snapshot: &Snapshot, symbol: &Symbol) -> Option<Tag> {
    let files = declaring_files(&snapshot.index, symbol);
    files.into_iter().find_map(|path| {
        let source = snapshot.source(path)?;
        let name = *declared_ranges(&source, Syntax::of(path), symbol).first()?;
        let rest = String::from_utf8_lossy(source.get(name.end as usize..)?);
        // docblock の終わりを越えて読まない。
        let rest = &rest[..rest.find("*/")?];
        let length = parameters(rest).unwrap_or(0);
        let (written, rest) = rest.split_at(length);
        let lines = written
            .split(['\n', '\r'])
            .map(|line| line.trim().trim_start_matches('*').trim_start());
        let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
        let description = rest.split(['\n', '\r']).next().unwrap_or_default().trim();
        Some(Tag {
            parameters: (length > 0).then(|| lines.join(" ")),
            description: Some(description.to_owned()).filter(|text| !text.is_empty()),
        })
    })
}

/// 引数の並びの終わり。括弧で始まり、閉じているときだけ。
fn parameters(rest: &str) -> Option<usize> {
    let start = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    if !rest[start..].starts_with('(') {
        return None;
    }
    let mut depth = 0_usize;
    let end = rest[start..].bytes().position(|byte| {
        match byte {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0
    })?;
    Some(start + end + 1)
}
