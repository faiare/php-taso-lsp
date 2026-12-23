// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/WorseReflection/Bridge/TolerantParser/Diagnostics/UnusedImportProvider.php @ 8244fb37

//! 使っていない `use`。

use foldhash::HashSet;
use mago_syntax::cst::{Expression, Identifier, Node, Program, Statement, Trivia, TriviaKind, Use};

use super::{Diagnostic, Kind};
use crate::index::is_word_byte;
use crate::names::{Import, ImportKind, imports, written};
use crate::parse::TextRange;

/// 使っていない `use` すべて。
pub(super) fn unused(program: &Program) -> Vec<Diagnostic> {
    let mut finder = Finder {
        trivia: program.trivia.as_slice(),
        blocks: vec![Block::default()],
        unused: Vec::new(),
    };
    Node::Program(program).visit_children(|child| {
        if let Node::Namespace(_) | Node::Statement(Statement::Namespace(_)) = child {
            // 名前空間の外の `use` は、名前空間の中では通じない。
            finder.close();
            finder.blocks.push(Block::default());
            finder.visit(child);
            finder.close();
            finder.blocks.push(Block::default());
        } else {
            finder.visit(child);
        }
    });
    finder.close();
    finder.unused
}

/// `use` の通じる範囲。
#[derive(Default)]
struct Block {
    imports: Vec<(TextRange, Import)>,
    /// 書かれた名前の最初の部分。クラスと関数は小文字にする。
    used: HashSet<(ImportKind, String)>,
}

struct Finder<'a> {
    trivia: &'a [Trivia<'a>],
    /// 閉じるまでの範囲。いつも 1 つ以下。
    blocks: Vec<Block>,
    unused: Vec<Diagnostic>,
}

impl Finder<'_> {
    fn visit(&mut self, node: Node) {
        match node {
            Node::Use(r#use) => return self.import(r#use),
            Node::Namespace(namespace) => {
                return Node::NamespaceBody(&namespace.body)
                    .visit_children(|child| self.visit(child));
            }
            Node::ConstantAccess(constant) => {
                return self.name(&constant.name, ImportKind::Constant);
            }
            Node::FunctionCall(call) => {
                if let Expression::Identifier(name) = call.function {
                    self.name(name, ImportKind::Function);
                    return self.visit(Node::ArgumentList(&call.argument_list));
                }
            }
            Node::FunctionPartialApplication(call) => {
                if let Expression::Identifier(name) = call.function {
                    self.name(name, ImportKind::Function);
                    return self.visit(Node::PartialArgumentList(&call.argument_list));
                }
            }
            Node::Identifier(name) => return self.name(name, ImportKind::Class),
            _ => {}
        }
        node.visit_children(|child| self.visit(child));
    }

    fn import(&mut self, r#use: &Use) {
        let mut items = Vec::new();
        let node = Node::Use(r#use);
        node.visit_children(|child| collect_items(child, &mut items));
        // 1 つだけなら、文の全体が要らない。
        if let [only] = &mut items[..] {
            *only = TextRange::of(r#use);
        }
        if let Some(block) = self.blocks.last_mut() {
            block.imports.extend(items.into_iter().zip(imports(r#use)));
        }
    }

    fn name(&mut self, name: &Identifier, kind: ImportKind) {
        if matches!(name, Identifier::FullyQualified(_)) {
            return;
        }
        let written = written(name);
        let used = match written.split_once('\\') {
            // `Foo\bar()` の `Foo` は、名前空間かクラスの `use`。
            Some((first, _)) => (ImportKind::Class, first.to_lowercase()),
            None if kind == ImportKind::Constant => (kind, written),
            None => (kind, written.to_lowercase()),
        };
        if let Some(block) = self.blocks.last_mut() {
            // `Foo instanceof Bar` の左辺のように、定数の形で書いたクラスの名前もある。
            if used.0 == ImportKind::Constant {
                block
                    .used
                    .insert((ImportKind::Class, used.1.to_lowercase()));
            }
            block.used.insert(used);
        }
    }

    /// 名前空間が終わったので、その `use` を調べる。
    fn close(&mut self) {
        let Some(block) = self.blocks.pop() else {
            return;
        };
        let mut documented = None;
        for (range, Import { kind, alias, .. }) in block.imports {
            let key = match kind {
                ImportKind::Constant => alias.clone(),
                ImportKind::Class | ImportKind::Function => alias.to_lowercase(),
            };
            if block.used.contains(&(kind, key)) {
                continue;
            }
            let documented = documented.get_or_insert_with(|| words(self.trivia));
            if documented.contains(alias.to_lowercase().as_bytes()) {
                continue;
            }
            self.unused.push(Diagnostic {
                range,
                kind: Kind::UnusedImport,
                message: format!("`{alias}` は使われていません"),
            });
        }
    }
}

/// `use` に並べた名前それぞれの範囲。
fn collect_items(node: Node, items: &mut Vec<TextRange>) {
    if let Node::UseItem(item) = node {
        items.push(TextRange::of(item));
    } else {
        node.visit_children(|child| collect_items(child, items));
    }
}

/// ファイルの docblock とタグのあるコメントの中の単語。小文字にする。
///
/// 何を指すかは読まず、同じ綴りがあれば使っているとみなす。
fn words(trivia: &[Trivia]) -> HashSet<Vec<u8>> {
    let comments = trivia.iter().filter(|trivia| {
        trivia.kind == TriviaKind::DocBlockComment
            || trivia.kind.is_comment() && trivia.value.contains(&b'@')
    });
    let words = comments.flat_map(|comment| comment.value.split(|byte| !is_word_byte(*byte)));
    // `name` と同じく、Unicode の小文字にする。
    words
        .map(|word| String::from_utf8_lossy(word).to_lowercase().into_bytes())
        .collect()
}
