//! Phpactor の推論のテスト（`fixtures/phpactor/inference`）を動かす。
//!
//! 通るものを `inference_passing.txt` に並べ、後退と、一覧の更新漏れの両方を見つける。
//! 一覧は `UPDATE_PASSING=1 cargo test --test inference` で書き直す。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::{env, fs};

use mago_allocator::LocalArena;
use mago_syntax::cst::{Call, Expression, Node};
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::names::written;
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::php_value::Scalar;
use php_taso_lsp::types::Type;

fn tests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

/// 書かれている検証の数。
fn count_assertions(node: Node) -> usize {
    let own = match node {
        Node::Call(Call::Function(call)) => match call.function {
            Expression::Identifier(name) => usize::from(written(name).starts_with("wr")),
            _ => 0,
        },
        _ => 0,
    };
    let mut total = own;
    node.visit_children(|child| total += count_assertions(child));
    total
}

/// `wrAssert...` の呼び出しを確かめる。
struct Assertions<'a> {
    source: &'a str,
    evaluated: std::slice::Iter<'a, String>,
    ran: usize,
    failures: Vec<String>,
    /// 最後に知らせてきた記号。
    symbol: Option<Symbol>,
    /// 囲む関数の戻り値がまだ分からない `wrReturnType` の、位置と期待する型。
    returns: Vec<(TextRange, String)>,
    /// `wrAssertOffset` の、位置と期待する型と調べる位置。
    offsets: Vec<(TextRange, String, u32)>,
    expressions: Vec<(TextRange, Type)>,
}

impl Assertions<'_> {
    fn check(&mut self, range: TextRange, name: &str, arguments: &[Type]) -> Result<(), String> {
        let string = |r#type: &Type| match r#type.scalar() {
            Some(Scalar::String(value)) => Ok(value),
            _ => Err(format!("期待する値が文字列でない: {type}")),
        };
        let (expected, actual) = match (name, arguments) {
            ("wrReturnType", [expected]) => {
                self.returns.push((range, string(expected)?));
                return Ok(());
            }
            ("wrAssertOffset", [expected, Type::IntLiteral { value, .. }]) => {
                let offset = u32::try_from(*value).unwrap();
                self.offsets.push((range, string(expected)?, offset));
                return Ok(());
            }
            ("wrAssertSymbolName", [expected, _]) => {
                let actual = self.symbol.as_ref().map(ToString::to_string);
                (string(expected)?, actual.unwrap_or_default())
            }
            ("wrAssertType", [expected, actual, ..]) => (string(expected)?, actual.to_string()),
            ("wrAssertEval", [actual, ..]) => match self.evaluated.next() {
                Some(expected) => (expected.clone(), actual.to_string()),
                None => return Err("eval_expected.tsv に期待値がない".into()),
            },
            (name, _) => return Err(format!("{name} には対応していない")),
        };
        compare(&expected, &actual)
    }

    fn record(&mut self, range: TextRange, result: Result<(), String>) {
        if let Err(failure) = result {
            let line = self.source[..range.start as usize].matches('\n').count() + 1;
            self.failures.push(format!("{line}: {failure}"));
        }
    }

    /// 評価し終えてから確かめるもの。
    fn finish(&mut self) {
        for (range, expected, offset) in std::mem::take(&mut self.offsets) {
            let around = self.expressions.iter();
            let innermost = around
                .filter(|(range, _)| range.start <= offset && offset < range.end)
                .min_by_key(|(range, _)| range.end - range.start);
            let actual = innermost.map(|(_, t)| t.to_string()).unwrap_or_default();
            self.record(range, compare(&expected, &actual));
        }
        for (range, _) in std::mem::take(&mut self.returns) {
            self.record(range, Err("囲む関数の戻り値を知らせてこない".into()));
        }
    }
}

fn compare(expected: &str, actual: &str) -> Result<(), String> {
    if expected == actual {
        Ok(())
    } else {
        Err(format!("期待 {expected} / 実際 {actual}"))
    }
}

impl Observer for Assertions<'_> {
    fn call(&mut self, range: TextRange, name: &str, arguments: &[Type]) {
        if !name.starts_with("wr") {
            return;
        }
        self.ran += 1;
        let result = self.check(range, name, arguments);
        self.record(range, result);
    }

    fn expression(&mut self, range: TextRange, r#type: &Type) {
        self.expressions.push((range, r#type.clone()));
    }

    fn reference(&mut self, _: TextRange, symbol: Option<&Symbol>) {
        self.symbol = symbol.cloned();
    }

    fn returned(&mut self, body: TextRange, r#type: &Type) {
        // 内側の関数から順に知らせてくる。
        for (range, expected) in std::mem::take(&mut self.returns) {
            if body.start <= range.start && range.end <= body.end {
                self.record(range, compare(&expected, &r#type.to_string()));
            } else {
                self.returns.push((range, expected));
            }
        }
    }
}

/// 失敗の説明。空なら合格。
fn run(source: &str, evaluated: &[String]) -> Vec<String> {
    let arena = LocalArena::new();
    let program = parse(&arena, source.as_bytes());
    let mut index = Index::default();
    index.set("test.php".into(), summarize(program));
    let mut assertions = Assertions {
        source,
        evaluated: evaluated.iter(),
        ran: 0,
        failures: Vec::new(),
        symbol: None,
        returns: Vec::new(),
        offsets: Vec::new(),
        expressions: Vec::new(),
    };
    analyze(program, &index, &mut assertions);
    assertions.finish();

    // 評価されなかった検証があれば、合格とみなさない。
    let Assertions {
        ran, mut failures, ..
    } = assertions;
    let expected = count_assertions(Node::Program(program));
    if ran != expected || ran == 0 {
        failures.push(format!("検証 {expected} 件のうち {ran} 件だけを評価した"));
    }
    failures
}

#[test]
fn upstream_inference_tests() {
    let root = tests_dir().join("fixtures/phpactor/inference");
    let mut evaluated: HashMap<String, Vec<String>> = HashMap::new();
    let table = fs::read_to_string(tests_dir().join("fixtures/eval_expected.tsv")).unwrap();
    for line in table.lines() {
        let mut columns = line.split('\t');
        let (name, value) = (columns.next().unwrap(), columns.nth(1).unwrap());
        evaluated.entry(name.into()).or_default().push(value.into());
    }

    let mut passing = BTreeSet::new();
    let mut failing = Vec::new();
    for directory in fs::read_dir(&root).unwrap() {
        for file in fs::read_dir(directory.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "test") {
                continue;
            }
            let relative = path.strip_prefix(&root).unwrap().with_extension("");
            let name = relative.to_str().unwrap().to_owned();
            let source = fs::read_to_string(&path).unwrap();
            let failures = run(&source, evaluated.get(&name).map_or(&[], Vec::as_slice));
            if failures.is_empty() {
                passing.insert(name);
            } else {
                failing.push((name, failures));
            }
        }
    }
    failing.sort();
    let total = passing.len() + failing.len();
    assert_eq!(total, 267, "上流のテストが揃っていない");

    let list = tests_dir().join("inference_passing.txt");
    if env::var_os("UPDATE_PASSING").is_some() {
        let text: String = passing.iter().map(|name| format!("{name}\n")).collect();
        fs::write(&list, text).unwrap();
    }
    if let Ok(filter) = env::var("SHOW_FAILURES") {
        for (name, failures) in failing.iter().filter(|(name, _)| name.contains(&filter)) {
            println!("{name}\n  {}", failures.join("\n  "));
        }
    }
    println!("{} / {total} が合格", passing.len());

    let listed: BTreeSet<String> = fs::read_to_string(&list)
        .unwrap_or_default()
        .lines()
        .map(Into::into)
        .collect();
    let regressed: Vec<_> = failing
        .iter()
        .filter(|(name, _)| listed.contains(name))
        .collect();
    assert!(
        regressed.is_empty(),
        "通っていたテストが失敗した: {regressed:#?}"
    );
    let unlisted: Vec<_> = passing.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "inference_passing.txt に足りない: {unlisted:#?}"
    );
    let stale: Vec<_> = listed.difference(&passing).collect();
    assert!(
        stale.is_empty(),
        "inference_passing.txt にあるテストがない: {stale:#?}"
    );
}
