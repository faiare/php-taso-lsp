//! サンプルのコードに書いてある名前が、候補に入っているか。
//!
//! 名前の前半だけを残し、そこでの候補に、もとの名前があるかを見る。ないものを `unanswered.txt` に並べ、
//! 増えたら失敗する。`UPDATE_UNANSWERED=1 cargo test --test completion samples` で書き直す。
//!
//! 種類ごとの数と、先頭から [`SHOWN`] 番目までに入った割合は、`-- --nocapture` で見る。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::{env, fs};

use mago_allocator::LocalArena;
use mago_syntax::cst::{Access, Call, Expression, Node};
use php_taso_lsp::completion::complete;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{Syntax, TextRange, parse};
use php_taso_lsp::project::{index_directory, php_files};
use rayon::prelude::*;

use super::annotations::SAMPLES;

/// 並び順のよさを測る、一覧の先頭からの数。
const SHOWN: usize = 3;

/// 種類と、名前の場所。
type Written = (&'static str, TextRange);

/// 書いてある名前。新しく宣言する名前は含まない。
fn names(node: Node, found: &mut Vec<Written>) {
    match node {
        Node::Namespace(namespace) => {
            return Node::NamespaceBody(&namespace.body)
                .visit_children(|child| names(child, found));
        }
        Node::FunctionCall(call) => {
            if let Expression::Identifier(name) = call.function {
                found.push(("関数", TextRange::of(name)));
                return names(Node::ArgumentList(&call.argument_list), found);
            }
        }
        Node::ConstantAccess(constant) => {
            return found.push(("定数", TextRange::of(&constant.name)));
        }
        Node::Identifier(name) => found.push(("クラス", TextRange::of(name))),
        Node::NamedArgument(argument) => {
            found.push(("名前付き引数", TextRange::of(&argument.name)))
        }
        Node::Call(Call::Method(call)) => found.push(("メソッド", TextRange::of(&call.method))),
        Node::Call(Call::NullSafeMethod(call)) => {
            found.push(("メソッド", TextRange::of(&call.method)))
        }
        Node::Call(Call::StaticMethod(call)) => {
            found.push(("静的なメソッド", TextRange::of(&call.method)));
        }
        Node::Access(Access::Property(access)) => {
            found.push(("プロパティ", TextRange::of(&access.property)));
        }
        Node::Access(Access::NullSafeProperty(access)) => {
            found.push(("プロパティ", TextRange::of(&access.property)));
        }
        Node::Access(Access::StaticProperty(access)) => {
            found.push(("静的なプロパティ", TextRange::of(&access.property)));
        }
        Node::Access(Access::ClassConstant(access)) => {
            found.push(("クラスの定数", TextRange::of(&access.constant)));
        }
        _ => {}
    }
    node.visit_children(|child| names(child, found));
}

/// 前に値を入れた変数を使っている場所。
#[derive(Default)]
struct Variables(Vec<Written>);

impl Observer for Variables {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        if let Some(Symbol::Variable(declared)) = symbol
            && *declared != range
        {
            self.0.push(("変数", range));
        }
    }
}

/// `name` の前半だけを残したソースでの、もとの名前の候補の順番（0 から）。
fn order(index: &mut Index, path: &Path, source: &str, name: TextRange) -> Option<usize> {
    let (start, end) = (name.start as usize, name.end as usize);
    let written = &source[start..end];
    let last = written.rfind('\\').map_or(0, |separator| separator + 1);
    let sigil = usize::from(written.starts_with('$'));
    let kept = start + last + sigil + (written.len() - last - sigil) / 2;
    let cut = format!("{}{}", &source[..kept], &source[end..]);
    // サーバーと同じように、書きかけの内容を索引に入れる。
    let arena = LocalArena::new();
    index.set(path.into(), summarize(parse(&arena, cut.as_bytes())));
    let found = complete(index, Syntax::Php, &cut, kept);
    let expected = &written[last..];
    let mut labels = found
        .items
        .iter()
        .map(|item| item.label.trim_end_matches(':'));
    labels.position(|label| label == expected)
}

#[test]
fn names_in_the_samples_are_offered() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut unanswered = BTreeSet::new();
    // 先頭に近いもの・候補にあるもの・すべて。
    let mut counts: BTreeMap<(&str, &str), [usize; 3]> = BTreeMap::new();
    for (sample, directories) in SAMPLES {
        let root = tests.join("fixtures").join(sample);
        let index = index_directory(&root).unwrap();
        let files = directories
            .iter()
            .flat_map(|directory| php_files(&root.join(directory)).unwrap());
        let files: Vec<_> = files.collect();
        let results = files.par_iter().flat_map_iter(|path| {
            let source = fs::read_to_string(path).unwrap();
            let arena = LocalArena::new();
            let program = parse(&arena, source.as_bytes());
            let mut written = Vec::new();
            names(Node::Program(program), &mut written);
            let mut variables = Variables::default();
            analyze(program, &index, &mut variables);
            written.extend(variables.0);
            written.sort_by_key(|(_, range)| *range);
            written.dedup();
            let mut index = index.clone();
            let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
            let results = written.into_iter().map(|(kind, range)| {
                let (start, end) = (range.start as usize, range.end as usize);
                let line = source[..start].matches('\n').count() + 1;
                let place = format!("{sample}/{file}:{line} {kind} {}", &source[start..end]);
                (kind, place, order(&mut index, path, &source, range))
            });
            results.collect::<Vec<_>>()
        });
        for (kind, place, order) in results.collect::<Vec<_>>() {
            let [first, offered, all] = counts.entry((sample, kind)).or_default();
            *all += 1;
            *offered += usize::from(order.is_some());
            *first += usize::from(order.is_some_and(|order| order < SHOWN));
            if order.is_none() {
                unanswered.insert(place);
            }
        }
    }
    for ((sample, kind), [first, offered, all]) in &counts {
        println!("{sample} {kind}: 候補にある {offered}/{all}、{SHOWN} 番目まで {first}/{all}");
    }
    let list = tests.join("completion/unanswered.txt");
    if env::var_os("UPDATE_UNANSWERED").is_some() {
        let lines: String = unanswered
            .iter()
            .map(|place| format!("{place}\n"))
            .collect();
        fs::write(&list, lines).unwrap();
        return;
    }
    let known = fs::read_to_string(&list).unwrap();
    let known: BTreeSet<_> = known.lines().map(str::to_owned).collect();
    let new: Vec<_> = unanswered.difference(&known).cloned().collect();
    assert!(
        new.is_empty(),
        "候補に出なくなった名前:\n{}",
        new.join("\n")
    );
}
