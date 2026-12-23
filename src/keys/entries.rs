//! 設定・翻訳・環境変数のファイルに書かれた名前と、その場所。

use mago_syntax::cst::{
    Argument, ArrayElement, BinaryOperator, Call, Expression, Literal, Node, Program, Statement,
};

use crate::names::{namespace_body, string_content};
use crate::parse::TextRange;

/// 配列の入れ子の深さ。
const MAX_DEPTH: usize = 16;
/// 配列を合わせる関数。
const MERGES: [&[u8]; 3] = [
    b"array_merge",
    b"array_merge_recursive",
    b"array_replace_recursive",
];

/// 名前と、それを書いた場所。
pub(super) type Named = (String, TextRange);

/// ファイルが返す配列のキー。入れ子は `.` でつなぐ。
pub(super) fn of_program(program: &Program) -> Vec<Named> {
    let mut found = Vec::new();
    if let Some(returned) = returned(program.statements.as_slice()) {
        collect(returned, "", 0, &mut found);
    }
    found
}

/// `config/view.php` の `paths` が、`resource_path('views')` だけか。
pub(super) fn is_only_default_views(program: &Program) -> bool {
    let paths = returned(program.statements.as_slice()).and_then(|returned| {
        let mut entries = entries(returned);
        entries.find_map(|((name, _), value)| (name == "paths").then_some(value))
    });
    let Some(paths) = paths else {
        return false;
    };
    let mut paths = elements(paths);
    let (Some(ArrayElement::Value(path)), None) = (paths.next(), paths.next()) else {
        return false;
    };
    let range = TextRange::of(path.value);
    let written = &program.source_text[range.start as usize..range.end as usize];
    [&b"resource_path('views')"[..], b"resource_path(\"views\")"].contains(&written)
}

fn returned<'a>(statements: &'a [Statement<'a>]) -> Option<&'a Expression<'a>> {
    statements.iter().find_map(|statement| match statement {
        Statement::Return(r#return) => r#return.value,
        Statement::Namespace(namespace) => returned(namespace_body(namespace)),
        _ => None,
    })
}

fn collect(value: &Expression, outer: &str, depth: usize, found: &mut Vec<Named>) {
    if depth > MAX_DEPTH {
        return;
    }
    for part in parts(value) {
        for ((name, range), value) in entries(part) {
            let name = format!("{outer}{name}");
            let inner = format!("{name}.");
            found.push((name, range));
            collect(value, &inner, depth + 1, found);
        }
    }
}

/// `[…] + […]`・`array_merge([…], […])`・`[...[…]]` の、それぞれの配列。
fn parts<'a>(value: &'a Expression<'a>) -> Vec<&'a Expression<'a>> {
    let mut found = Vec::new();
    let mut rest = vec![value];
    while let Some(value) = rest.pop() {
        match value {
            Expression::Parenthesized(inner) => rest.push(inner.expression),
            Expression::Binary(binary)
                if matches!(binary.operator, BinaryOperator::Addition(_)) =>
            {
                rest.extend([binary.rhs, binary.lhs]);
            }
            Expression::Call(Call::Function(call)) => {
                if let Expression::Identifier(name) = call.function
                    && MERGES.contains(&name.last_segment())
                {
                    let arguments = call.argument_list.arguments.iter();
                    rest.extend(arguments.map(Argument::value).rev());
                }
            }
            array => {
                found.push(array);
                rest.extend(elements(array).filter_map(|element| match element {
                    ArrayElement::Variadic(element) => Some(element.value),
                    _ => None,
                }));
            }
        }
    }
    found
}

pub(super) fn elements<'a>(
    value: &'a Expression<'a>,
) -> impl Iterator<Item = &'a ArrayElement<'a>> {
    let elements = match value {
        Expression::Array(array) => Some(&array.elements),
        Expression::LegacyArray(array) => Some(&array.elements),
        _ => None,
    };
    elements.into_iter().flat_map(|elements| elements.iter())
}

/// キーが文字列の要素。
pub(super) fn entries<'a>(
    value: &'a Expression<'a>,
) -> impl Iterator<Item = (Named, &'a Expression<'a>)> {
    elements(value).filter_map(|element| match element {
        ArrayElement::KeyValue(entry) => Some((string(entry.key)?, entry.value)),
        _ => None,
    })
}

/// テンプレートの `@props(['type' => 'info', 'message'])` に書いた名前。
pub(super) fn props(program: &Program) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = vec![Node::Program(program)];
    while let Some(node) = rest.pop() {
        if let Node::FunctionCall(call) = node
            && matches!(call.function, Expression::Identifier(name) if name.value() == b"@props")
        {
            let declared = call.argument_list.arguments.iter().map(Argument::value);
            let names = declared
                .flat_map(elements)
                .filter_map(|element| match element {
                    ArrayElement::KeyValue(entry) => string(entry.key),
                    ArrayElement::Value(entry) => string(entry.value),
                    _ => None,
                });
            found.extend(names.map(|(name, _)| name));
        }
        node.visit_children(|child| rest.push(child));
    }
    found
}

pub(super) fn string(value: &Expression) -> Option<Named> {
    let Expression::Literal(Literal::String(string)) = value else {
        return None;
    };
    let (name, start) = string_content(string)?;
    let range = TextRange::at(start, name.len());
    Some((name, range))
}

/// JSON の、いちばん外側のオブジェクトのキー。
pub(super) fn of_json(source: &[u8]) -> Vec<Named> {
    let mut found = Vec::new();
    let mut depth = 0_usize;
    let mut at = 0;
    while let Some(byte) = source.get(at) {
        match byte {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b'"' => {
                let start = at;
                at += 1;
                while source.get(at).is_some_and(|byte| *byte != b'"') {
                    at += if source[at] == b'\\' { 2 } else { 1 };
                }
                let Some(written) = source.get(start..=at) else {
                    break;
                };
                let rest = source[at + 1..].iter();
                let next = rest.into_iter().find(|byte| !byte.is_ascii_whitespace());
                if depth == 1
                    && next == Some(&b':')
                    && let Ok(name) = serde_json::from_slice(written)
                {
                    found.push((name, TextRange::at(start + 1, at - start - 1)));
                }
            }
            _ => {}
        }
        at += 1;
    }
    found
}

/// `.env` の `名前=値` の名前。
pub(super) fn of_environment(source: &[u8]) -> Vec<Named> {
    let mut found = Vec::new();
    let mut at = 0;
    for line in source.split(|byte| *byte == b'\n') {
        let start = at;
        at += line.len() + 1;
        let Some(end) = line.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let written = line[..end].trim_ascii();
        let name = written
            .strip_prefix(b"export ")
            .unwrap_or(written)
            .trim_ascii_start();
        let is_name = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'.';
        if name.is_empty() || !name.iter().all(is_name) {
            continue;
        }
        let before = line[..end].trim_ascii_end().len() - name.len();
        let range = TextRange::at(start + before, name.len());
        found.push((String::from_utf8_lossy(name).into_owned(), range));
    }
    found
}

#[cfg(test)]
mod tests {
    use mago_allocator::LocalArena;

    use super::*;
    use crate::parse::parse;

    /// 名前と、その場所に書かれたもの。
    fn written(source: &str, found: Vec<Named>) -> Vec<(String, String)> {
        let text = |range: TextRange| source[range.start as usize..range.end as usize].to_owned();
        let found = found.into_iter();
        found.map(|(name, range)| (name, text(range))).collect()
    }

    #[track_caller]
    fn check(source: &str, found: Vec<Named>, expected: &[(&str, &str)]) {
        let expected = expected.iter();
        let expected: Vec<_> = expected
            .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
            .collect();
        assert_eq!(written(source, found), expected);
    }

    #[test]
    fn nested_keys_are_joined() {
        let source = "<?php return ['a' => 1, 'b' => ['c' => array('d' => 2), 3], $e => 4];";
        let arena = LocalArena::new();
        let found = of_program(parse(&arena, source.as_bytes()));
        check(
            source,
            found,
            &[("a", "a"), ("b", "b"), ("b.c", "c"), ("b.c.d", "d")],
        );
    }

    #[test]
    fn joined_arrays_are_read_together() {
        let source = "<?php return ['a' => ['b' => 1] + ['c' => 2]] + array_merge(['d' => 1], [...['e' => 1]]);";
        let arena = LocalArena::new();
        let found = of_program(parse(&arena, source.as_bytes()));
        let names = [
            ("a", "a"),
            ("a.b", "b"),
            ("a.c", "c"),
            ("d", "d"),
            ("e", "e"),
        ];
        check(source, found, &names);
    }

    #[test]
    fn json_keys_are_read_without_their_values() {
        let source = r#"{ "a b": "c: \"d\"", "e\"f" : { "g": 1 }, "h": ["i"], "壊" "#;
        let found = of_json(source.as_bytes());
        check(
            source,
            found,
            &[("a b", "a b"), ("e\"f", "e\\\"f"), ("h", "h")],
        );
    }

    #[test]
    fn environment_names_are_read_without_their_values() {
        let source = "# A=1\nB=2\r\n  export C = \"x=y\"\n\nD\nE E=1\nF=";
        let found = of_environment(source.as_bytes());
        check(source, found, &[("B", "B"), ("C", "C"), ("F", "F")]);
    }
}
