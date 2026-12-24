//! `use` を足す提案と、使っていない `use` を除く提案。

use mago_syntax::cst::{Expression, Identifier, Node, Program, Statement, Use, UseItems};

use super::{Action, Kind, touches};
use crate::completion::importable;
use crate::diagnostics::unused_imports;
use crate::framework::Framework;
use crate::header::{Edit, Header, import_statement, whole_lines, without};
use crate::index::Index;
use crate::names::{Import, ImportKind, imports, namespace_body};
use crate::parse::TextRange;
use crate::references::{Named, documented};

/// `range` にある見つからない名前に、同じ名前のものを取り込む提案。
pub(super) fn missing(
    program: &Program,
    index: &Index,
    source: &str,
    range: TextRange,
) -> Vec<Action> {
    let mut names = Vec::new();
    collect(Node::Program(program), range, &mut names);
    let docblocks = documented(program, |docblock| touches(TextRange::of(docblock), range));
    names.extend(docblocks.into_iter().filter_map(|name| {
        let is_class = name.is_certain && matches!(name.named, Named::Class(_));
        // 名前空間を書いた名前では、2 つの範囲が違う。
        let is_whole = name.written == name.range && touches(name.written, range);
        (is_class && is_whole).then_some((ImportKind::Class, name.written))
    }));
    if names.is_empty() {
        return Vec::new();
    }
    let framework = Framework::of(index);
    let mut seen: Vec<(ImportKind, &str)> = Vec::new();
    let mut found = Vec::new();
    for (kind, name) in names {
        let short = &source[name.start as usize..name.end as usize];
        if seen.contains(&(kind, short)) {
            continue;
        }
        seen.push((kind, short));
        let header = Header::at(program, name.start as usize);
        let is_known = match kind {
            ImportKind::Class => {
                let full = header.names.documented_class(short);
                framework.class(&full).is_some()
            }
            ImportKind::Function => {
                let names = header.names.documented_function(short);
                names.iter().any(|name| index.function(name).is_some())
            }
            ImportKind::Constant => {
                let names = [header.names.qualify(short), short.to_owned()];
                let mut names = names.iter();
                header
                    .imports
                    .iter()
                    .any(|i| i.kind == kind && i.alias == short)
                    || names.any(|name| index.constants(name).next().is_some())
            }
        };
        if is_known {
            continue;
        }
        let candidates = importable(index, source, &header, kind, name).into_iter();
        let actions = candidates.filter_map(|full| {
            // 別の名前でしか取り込めなければ、書かれた名前は直らない。
            let (alias, edit) = header.refer(source, kind, full);
            let title = format!("`{}` を追加", statement(kind, full, &alias));
            alias.eq_ignore_ascii_case(short).then_some(Action {
                kind: Kind::Import,
                title,
                edits: vec![edit?],
                fixes: vec![name],
                is_only: false,
            })
        });
        let mut actions: Vec<Action> = actions.collect();
        if let [only] = &mut actions[..] {
            only.is_only = true;
        }
        found.extend(actions);
    }
    found
}

/// `;` を除いた `use` 文。
fn statement(kind: ImportKind, name: &str, alias: &str) -> String {
    let mut statement = import_statement(kind, name, alias);
    statement.pop();
    statement
}

/// `range` に触れる、名前空間を書いていない名前。
fn collect(node: Node, range: TextRange, names: &mut Vec<(ImportKind, TextRange)>) {
    let mut add = |kind, name: &Identifier| {
        let at = TextRange::of(name);
        if matches!(name, Identifier::Local(_)) && touches(at, range) {
            names.push((kind, at));
        }
    };
    match node {
        Node::Use(_) => return,
        Node::Namespace(namespace) => {
            return Node::NamespaceBody(&namespace.body)
                .visit_children(|child| collect(child, range, names));
        }
        Node::Identifier(name) => return add(ImportKind::Class, name),
        Node::ConstantAccess(constant) => return add(ImportKind::Constant, &constant.name),
        Node::FunctionCall(call) => {
            if let Expression::Identifier(name) = call.function {
                add(ImportKind::Function, name);
                return collect(Node::ArgumentList(&call.argument_list), range, names);
            }
        }
        Node::FunctionPartialApplication(call) => {
            if let Expression::Identifier(name) = call.function {
                add(ImportKind::Function, name);
                return collect(Node::PartialArgumentList(&call.argument_list), range, names);
            }
        }
        _ => {}
    }
    node.visit_children(|child| collect(child, range, names));
}

/// `use` 文 1 つと、取り込む名前それぞれの範囲。
struct Written {
    range: TextRange,
    items: Vec<(TextRange, Import)>,
}

impl Written {
    fn of(r#use: &Use) -> Self {
        let items: Vec<TextRange> = match &r#use.items {
            UseItems::Sequence(list) => list.items.iter().map(TextRange::of).collect(),
            UseItems::TypedSequence(list) => list.items.iter().map(TextRange::of).collect(),
            UseItems::TypedList(list) => list.items.iter().map(TextRange::of).collect(),
            UseItems::MixedList(list) => list.items.iter().map(TextRange::of).collect(),
        };
        Self {
            range: TextRange::of(r#use),
            items: items.into_iter().zip(imports(r#use)).collect(),
        }
    }

    /// 診断と同じ範囲。
    fn reported(&self, item: TextRange) -> TextRange {
        if self.items.len() == 1 {
            self.range
        } else {
            item
        }
    }
}

/// 使っていない `use` を除く提案。1 つずつのものは、`range` に触れるものだけ。すべてを除くものは、
/// `everywhere` か、`range` に触れるもののほかにもあるとき。
pub(super) fn unused(
    program: &Program,
    source: &str,
    range: TextRange,
    everywhere: bool,
) -> Vec<Action> {
    let mut uses = Vec::new();
    statements(program.statements.as_slice(), &mut uses);
    // すべてを調べるのは、`use` 文の上か、全体への提案を求められたときだけ。
    if !everywhere && !uses.iter().any(|r#use| touches(r#use.range, range)) {
        return Vec::new();
    }
    let gone = unused_imports(program);
    let mut found = Vec::new();
    for r#use in &uses {
        for (item, import) in &r#use.items {
            let reported = r#use.reported(*item);
            if touches(reported, range) && gone.contains(&reported) {
                let written = statement(import.kind, &import.name, &import.alias);
                found.push(Action {
                    kind: Kind::RemoveImport,
                    title: format!("使っていない `{written}` を削除"),
                    edits: removed(source, &uses, &[reported]),
                    fixes: vec![reported],
                    is_only: true,
                });
            }
        }
    }
    let has_others = !found.is_empty() && gone.len() > 1;
    if !gone.is_empty() && (everywhere || has_others) {
        found.push(Action {
            kind: Kind::OrganizeImports,
            title: "使っていない `use` をすべて削除".into(),
            edits: removed(source, &uses, &gone),
            fixes: gone,
            is_only: false,
        });
    }
    found
}

fn statements(statements: &[Statement], uses: &mut Vec<Written>) {
    for statement in statements {
        match statement {
            Statement::Use(r#use) => uses.push(Written::of(r#use)),
            Statement::Namespace(namespace) => {
                self::statements(namespace_body(namespace), uses);
            }
            _ => {}
        }
    }
}

/// 範囲が `gone` にあるものを除く編集。
fn removed(source: &str, uses: &[Written], gone: &[TextRange]) -> Vec<Edit> {
    let mut ranges = Vec::new();
    let mut whole = Vec::new();
    for r#use in uses {
        let items = r#use.items.iter();
        let stays = items.map(|(item, _)| !gone.contains(&r#use.reported(*item)));
        let stays: Vec<bool> = stays.collect();
        let items: Vec<TextRange> = r#use.items.iter().map(|(item, _)| *item).collect();
        match without(&items, &stays) {
            Some(parts) => ranges.extend(parts),
            None => whole.push(r#use.range),
        }
    }
    ranges.extend(whole_lines(source, &whole));
    ranges.sort_unstable();
    let ranges = ranges.into_iter();
    ranges
        .map(|range| Edit {
            range,
            text: String::new(),
        })
        .collect()
}
