//! 自作のアプリ（`fixtures/laravel` と `fixtures/symfony`）に書いた正解と照合する。書き方は `fixtures/README.md`。
//!
//! 誤った答えは 1 件でも失敗とする。分からないと答えたものは誤りとせず、答えられたものを
//! `sample_answered.txt` に並べて、後退を見つける。
//! 一覧は `UPDATE_ANSWERED=1 cargo test --test sample` で書き直す。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::{env, fs};

use mago_allocator::LocalArena;
use php_taso_lsp::index::FileSummary;
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::{index_directory, php_files};
use php_taso_lsp::types::Type;

/// まだ直していない誤りと、その理由。直したら除く。
const KNOWN_WRONG: [(&str, &str); 10] = [
    (
        "app/Services/PostPublisher.php:43 $item type: App\\Models\\Post",
        "instanceof で抜けた後の、型の絞り込みがない",
    ),
    (
        "src/Controller/BookController.php:56 $book type: App\\Entity\\Book",
        "null のときだけ代入した後の、型の絞り込みがない",
    ),
    (
        "src/Entity/Member.php:36 $current type: App\\Entity\\Loan|null",
        "docblock の総称型を読まず、宣言の mixed を答える",
    ),
    (
        "src/Repository/BookRepository.php:36 $genre type: App\\Enum\\Genre",
        "null でないことを確かめた後の、型の絞り込みがない",
    ),
    (
        "src/Repository/BookRepository.php:49 $book type: App\\Entity\\Book|null",
        "docblock の総称型を読まず、宣言の object を答える",
    ),
    (
        "src/Security/BookVoter.php:32 $user type: App\\Entity\\Member",
        "&& の左の instanceof による、型の絞り込みがない",
    ),
    (
        "src/Service/Catalog.php:58 $exporter type: App\\Export\\Exporter",
        "null のときだけ代入した後の、型の絞り込みがない",
    ),
    (
        "src/Service/Catalog.php:121 $item type: App\\Entity\\Loan",
        "match (true) の条件による、型の絞り込みがない",
    ),
    (
        "src/Service/Lending.php:37 $event type: App\\Event\\BookBorrowed",
        "docblock の総称型を読まず、宣言の object を答える",
    ),
    (
        "src/Service/Lending.php:48 $loan type: App\\Entity\\Loan",
        "docblock の総称型を読まず、宣言の object を答える",
    ),
];

/// サンプルの名前と、正解を読むディレクトリ。名前は、フレームワークの知識が要る印にも使う。
const SAMPLES: [(&str, &[&str]); 2] = [
    ("laravel", &["app", "bootstrap", "database", "routes"]),
    ("symfony", &["config", "src"]),
];

struct Annotation<'a> {
    line: usize,
    /// 指している名前の位置。
    start: usize,
    kind: &'a str,
    /// フレームワークの知識が要る。
    framework: bool,
    value: &'a str,
}

fn annotations<'a>(source: &'a str, sample: &str) -> Vec<Annotation<'a>> {
    let mut found = Vec::new();
    let (mut offset, mut code) = (0, 0);
    for (index, line) in source.split('\n').enumerate() {
        let start = offset;
        offset += line.len() + 1;
        let trimmed = line.trim_start();
        let Some(comment) = trimmed.strip_prefix("//") else {
            code = start;
            continue;
        };
        let indent = line.len() - trimmed.len();
        let marked = comment.trim_start();
        let (column, text) = if let Some(text) = marked.strip_prefix("<- ") {
            (indent, text)
        } else if marked.starts_with('^') {
            (
                line.len() - marked.len(),
                marked.trim_start_matches('^').trim_start(),
            )
        } else {
            continue;
        };
        let (kind, value) = text.split_once(": ").unwrap_or((text, ""));
        let (kind, framework) = match kind.split_once('(') {
            Some((kind, tag)) => {
                assert_eq!(tag.strip_suffix(')'), Some(sample), "{line}");
                (kind, true)
            }
            None => (kind, false),
        };
        found.push(Annotation {
            line: index + 1,
            start: code + column,
            kind,
            framework,
            value,
        });
    }
    found
}

/// 名前の位置から、答え。
#[derive(Default)]
struct Answers {
    types: HashMap<usize, Type>,
    symbols: HashMap<usize, Option<Symbol>>,
}

impl Observer for Answers {
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        // 同じ位置から始まる長い式より、変数そのものを先に知らせてくる。
        self.types
            .entry(range.start as usize)
            .or_insert_with(|| r#type.clone());
    }

    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        self.symbols.insert(range.start as usize, symbol.cloned());
    }
}

enum Verdict {
    Right,
    Unanswered,
    Wrong(String),
}

/// 総称型の引数のうち、分からないと答えたもののほかは、すべて合っているか。
fn partly_known(expected: &str, actual: &str) -> bool {
    let split = |text: &str| {
        let (name, arguments) = text.strip_suffix('>')?.split_once('<')?;
        let mut depth = 0;
        let arguments = arguments.split(|c| {
            depth +=
                i32::from(matches!(c, '<' | '{' | '(')) - i32::from(matches!(c, '>' | '}' | ')'));
            depth == 0 && c == ','
        });
        let arguments: Vec<String> = arguments.map(str::to_owned).collect();
        Some((name.to_owned(), arguments))
    };
    let (Some(expected), Some(actual)) = (split(expected), split(actual)) else {
        return false;
    };
    let mut pairs = expected.1.iter().zip(&actual.1);
    expected.0 == actual.0
        && actual.1.len() <= expected.1.len()
        && actual.1.iter().any(|argument| argument == "<missing>")
        && pairs.all(|(expected, actual)| actual == "<missing>" || actual == expected)
}

fn judge(annotation: &Annotation, answers: &Answers, marks: &HashMap<&str, usize>) -> Verdict {
    let wrong = |answer: &dyn ToString| Verdict::Wrong(answer.to_string());
    let symbol = answers.symbols.get(&annotation.start);
    match annotation.kind {
        "type" => {
            let answer = answers.types.get(&annotation.start).map(Type::generalize);
            // 引数と戻り値まで答えたものは、`Closure` とだけ書いた正解より詳しいだけ。
            let answer = match answer {
                Some(Type::Closure { .. }) if annotation.value == "Closure" => {
                    Some(Type::class("Closure"))
                }
                answer => answer,
            };
            match answer {
                None | Some(Type::Missing) => Verdict::Unanswered,
                Some(answer) => {
                    let members = |text: &str| {
                        let text = text.replace(' ', "");
                        let text = text
                            .strip_prefix('?')
                            .map_or(text.clone(), |t| format!("null|{t}"));
                        text.split('|').map(str::to_owned).collect::<BTreeSet<_>>()
                    };
                    let (expected, actual) =
                        (members(annotation.value), members(&answer.to_string()));
                    // 総称型の引数だけが分からないものは、誤りではない。
                    let without_arguments = expected
                        .iter()
                        .map(|t| t.split('<').next().unwrap().to_owned())
                        .collect();
                    if expected == actual {
                        Verdict::Right
                    } else if actual == without_arguments
                        || partly_known(&annotation.value.replace(' ', ""), &answer.to_string())
                    {
                        Verdict::Unanswered
                    } else {
                        wrong(&answer)
                    }
                }
            }
        }
        // どれでもないものを答えないこと。持ち主が分からなければ `None` を知らせる。
        "none" => match symbol {
            Some(Some(symbol)) => wrong(symbol),
            _ => Verdict::Right,
        },
        "maybe" => match symbol {
            Some(Some(symbol)) => wrong(symbol),
            Some(None) => Verdict::Right,
            None => Verdict::Unanswered,
        },
        "def" => match (
            symbol.cloned().flatten(),
            annotation.value.strip_prefix('@'),
        ) {
            (None, _) => Verdict::Unanswered,
            (Some(Symbol::Variable(range)), Some(mark)) if range.start as usize == marks[mark] => {
                Verdict::Right
            }
            (Some(symbol), None) if symbol.to_string() == annotation.value => Verdict::Right,
            (Some(symbol), _) => wrong(&symbol),
        },
        kind => unreachable!("{kind}"),
    }
}

/// ファイルの宣言の、名前の位置と記号。
fn declarations(summary: &FileSummary) -> HashMap<usize, String> {
    let mut found = HashMap::new();
    for class in &summary.classes {
        found.insert(class.range.start as usize, class.name.to_string());
        for method in &class.methods {
            found.insert(
                method.range.start as usize,
                format!("{}::{}", class.name, method.name),
            );
        }
        for property in &class.properties {
            let name = format!("{}::${}", class.name, property.name);
            found.insert(property.range.start as usize, name);
        }
        for constant in &class.constants {
            let name = format!("{}::{}", class.name, constant.name);
            found.insert(constant.range.start as usize, name);
        }
    }
    found
}

#[test]
fn samples() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut answered = BTreeSet::new();
    let mut unanswered = Vec::new();
    let mut wrong = Vec::new();
    let mut known_wrong = HashMap::from(KNOWN_WRONG);
    // サンプル、種類、フレームワークの知識が要るかから、答えられた数と全体の数。
    let mut counts: BTreeMap<(&str, String, bool), (usize, usize)> = BTreeMap::new();
    for (sample, directories) in SAMPLES {
        let root = tests.join("fixtures").join(sample);
        assert!(
            root.join("vendor/autoload.php").exists(),
            "先に composer install --working-dir=tests/fixtures/{sample} を実行する"
        );
        let index = index_directory(&root).unwrap();
        let mut sources = Vec::new();
        for directory in directories {
            for path in php_files(&root.join(directory)).unwrap() {
                let source = fs::read_to_string(&path).unwrap();
                sources.push((path, source));
            }
        }
        for (path, source) in &sources {
            let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
            let arena = LocalArena::new();
            let mut answers = Answers::default();
            analyze(parse(&arena, source.as_bytes()), &index, &mut answers);
            let declared = declarations(index.file(path).unwrap());

            let annotations = annotations(source, sample);
            let marks: HashMap<&str, usize> = annotations
                .iter()
                .filter(|a| a.kind == "mark")
                .map(|a| (a.value, a.start))
                .collect();
            for annotation in &annotations {
                let Annotation {
                    line,
                    start,
                    kind,
                    framework,
                    value,
                } = annotation;
                let verdict = match *kind {
                    "mark" => continue,
                    "decl" => match declared.get(start) {
                        Some(symbol) if symbol == value => Verdict::Right,
                        Some(symbol) => Verdict::Wrong(symbol.clone()),
                        None => Verdict::Unanswered,
                    },
                    _ => judge(annotation, &answers, &marks),
                };
                let count = counts
                    .entry((sample, (*kind).to_owned(), *framework))
                    .or_default();
                count.1 += 1;
                let rest = &source[*start..];
                let length = rest[1..]
                    .find(|c: char| !c.is_alphanumeric() && c != '_')
                    .unwrap()
                    + 1;
                let place = format!("{file}:{line} {} {kind}: {value}", &rest[..length]);
                match verdict {
                    Verdict::Right => {
                        count.0 += 1;
                        answered.insert(place);
                    }
                    Verdict::Unanswered => unanswered.push(place),
                    Verdict::Wrong(answer) => {
                        if known_wrong.remove(place.as_str()).is_none() {
                            wrong.push(format!("{place} / 答え {answer}"));
                        }
                    }
                }
            }
        }
    }

    for ((sample, kind, framework), (right, total)) in &counts {
        let tag = if *framework { "(framework)" } else { "" };
        println!("{sample} {kind}{tag}: {right} / {total}");
    }
    if env::var_os("SHOW_UNANSWERED").is_some() {
        println!("{}", unanswered.join("\n"));
    }
    assert!(wrong.is_empty(), "誤った答え:\n{}", wrong.join("\n"));
    assert!(
        known_wrong.is_empty(),
        "直ったので KNOWN_WRONG から除く: {known_wrong:?}"
    );

    let list = tests.join("sample_answered.txt");
    if env::var_os("UPDATE_ANSWERED").is_some() {
        let text: String = answered.iter().map(|place| format!("{place}\n")).collect();
        fs::write(&list, text).unwrap();
    }
    let listed: BTreeSet<String> = fs::read_to_string(&list)
        .unwrap_or_default()
        .lines()
        .map(Into::into)
        .collect();
    let lost: Vec<_> = listed.difference(&answered).collect();
    assert!(lost.is_empty(), "答えられなくなった: {lost:#?}");
    let unlisted: Vec<_> = answered.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "sample_answered.txt に足りない: {unlisted:#?}"
    );
}
