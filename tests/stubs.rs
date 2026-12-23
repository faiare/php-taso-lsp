//! 埋め込んだ PHP の標準の宣言（`src/stubs`）のテスト。

use std::path::Path;
use std::{env, fs};

use mago_allocator::LocalArena;
use php_taso_lsp::index::{Index, Parameter, summarize};
use php_taso_lsp::infer::{Observer, analyze};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::stubs;
use php_taso_lsp::types::Type;

#[path = "../tools/stubs/convert.rs"]
mod convert;

/// 元のデータの docblock には、古い型の残るものがある。型宣言より悪い答えにしない。
#[test]
fn docblocks_only_refine_the_declared_types() {
    let index = php();
    for (name, expected) in [
        // docblock は `resource` を含む。
        ("curl_init", "CurlHandle|false"),
        // docblock は `false` と、ほかの要素を書き落としている。
        ("intlcal_field_difference", "int|false"),
        ("imageloadfont", "GdFont|false"),
        ("dom_import_simplexml", "DOMAttr|DOMElement"),
        ("get_included_files", "string[]"),
        // 型引数は、使う場所で決まるまで残す。
        ("array_find", "?TValue"),
    ] {
        assert_eq!(returned(&index, name).as_deref(), Some(expected), "{name}");
    }
    let method = |class, name| index.method(class, name).unwrap().r#type.to_string();
    assert_eq!(method("DateTime", "modify"), "static");
    // docblock は、宣言したクラスの親を書いている。
    assert_eq!(
        method("IntlCalendar", "getKeywordValuesForLocale"),
        "IntlIterator|false"
    );
    assert_eq!(
        method("ReflectionParameter", "getType"),
        "ReflectionNamedType|ReflectionUnionType|ReflectionIntersectionType|null"
    );
    let owner = index.property("DOMDocument", "ownerDocument").unwrap();
    assert_eq!(owner.r#type.to_string(), "?DOMDocument");
}

/// 元のデータから作り直して、埋め込んだものと同じになること。
///
/// `UPDATE_STUBS=1` で書き直す（`tools/stubs/update.sh` が使う）。
#[test]
fn embedded_data_matches_its_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = root.join("tools/stubs/target/phpstorm-stubs");
    assert!(source.exists(), "先に tools/stubs/fetch.sh を実行する");
    let converted = convert::convert(&source);
    for (name, converted) in [
        ("php.postcard", converted.summary),
        ("sources.postcard", converted.sources),
        ("elsewhere.hashes", converted.elsewhere),
    ] {
        let data = root.join("src/stubs").join(name);
        if env::var_os("UPDATE_STUBS").is_some() {
            fs::write(&data, &converted).unwrap();
        }
        assert!(
            fs::read(&data).unwrap() == converted,
            "埋め込んだ {name} が古い。tools/stubs/update.sh で作り直す"
        );
    }
}

/// 入れていない拡張と、消えた宣言の名前だけは分かる。
#[test]
fn names_outside_the_data_are_known() {
    for name in [
        "Redis",
        "imagick",
        "Swoole\\Coroutine",
        // 元のデータより新しい版で増えたもの。
        "Swoole\\Newer\\Thing",
        "apcu_fetch",
        "AMQP_DURABLE",
        "each",
    ] {
        assert!(stubs::is_known_elsewhere(name), "{name}");
    }
    for name in ["strlen", "Redos", "App\\Models\\Redis", "DateTime"] {
        assert!(!stubs::is_known_elsewhere(name), "{name}");
    }
}

fn php() -> Index {
    Index::with_php(stubs::summary())
}

fn returned(index: &Index, function: &str) -> Option<String> {
    Some(index.function(function)?.returned.to_string())
}

#[test]
fn functions_and_classes_of_php_are_known() {
    let index = php();
    for (name, expected) in [
        ("strlen", "int"),
        ("STR_CONTAINS", "bool"),
        ("json_encode", "string|false"),
        ("preg_match", "int|false"),
        ("curl_init", "CurlHandle|false"),
        ("mb_strlen", "int"),
    ] {
        assert_eq!(returned(&index, name).as_deref(), Some(expected), "{name}");
    }
    for name in ["ArrayAccess", "Closure", "DateTimeImmutable", "PDO"] {
        assert!(index.class(name).is_some(), "{name}");
    }
    let method = |class: &str, name: &str| {
        let found = index.method(class, name)?;
        let owner = found.owner.name.to_string();
        Some((owner, found.r#type.to_string()))
    };
    let of = |owner: &str, returned: &str| Some((owner.to_owned(), returned.to_owned()));
    assert_eq!(
        method("InvalidArgumentException", "getMessage"),
        of("Exception", "string")
    );
    assert_eq!(
        method("ArrayObject", "offsetExists"),
        of("ArrayObject", "bool")
    );
    assert_eq!(method("BackedEnum", "from"), of("BackedEnum", "static"));
    assert_eq!(method("BackedEnum", "cases"), of("UnitEnum", "static[]"));
    // 元のデータでは、予約語を避けた別の名前になっている。戻り値の型は型引数。
    assert_eq!(method("Generator", "throw"), of("Generator", "TYield"));
}

#[test]
fn declarations_are_those_of_the_latest_php() {
    let index = php();
    // なくなった関数（docblock の `@removed`）。
    assert!(index.function("each").is_none());
    // 版ごとに 2 つある宣言は、今のものだけ。
    let exception = index.class("Exception").unwrap();
    let clones = exception.methods.iter().filter(|m| &*m.name == "__clone");
    assert_eq!(clones.count(), 1);
    // 版で変わる戻り値とプロパティの型。
    assert_eq!(
        returned(&index, "ftp_connect").as_deref(),
        Some("FTP\\Connection|false")
    );
    assert_eq!(index.constants("MCRYPT_ENCRYPT").count(), 0);
    let line = index.property("Exception", "line").unwrap();
    assert_eq!(line.member.r#type, Type::Int);
}

/// 引数を、今の版のものだけにする。すべての関数は、`tools/stubs/check.sh` で PHP と照合する。
#[test]
fn parameters_are_those_of_the_latest_php() {
    let index = php();
    let written = |parameters: &[Parameter]| {
        let parameters = parameters.iter().map(|parameter| {
            let dots = if parameter.variadic { "..." } else { "" };
            let default = parameter.default.as_ref().map_or("", |_| " =");
            format!("{} {dots}{}{default}", parameter.r#type, parameter.name)
        });
        parameters.collect::<Vec<_>>()
    };
    for (name, expected) in [
        // 途中の引数がなくなった。
        (
            "array_map",
            &["?callable callback", "array array", "array ...arrays"][..],
        ),
        // 先頭から続けてなくなった。
        ("array_merge", &["array ...arrays"]),
        // 途中の続きがなくなり、最後のものが増えた。
        ("array_diff_ukey", &["array array", "array ...rest"]),
        // 型は、版ごとの属性にしか書かれていない。
        (
            "pg_query",
            &["PgSql\\Connection connection", "string query ="],
        ),
    ] {
        let found = written(&index.function(name).unwrap().parameters);
        assert_eq!(found, expected, "{name}");
    }
}

struct Shown(Vec<String>);

impl Observer for Shown {
    fn call(&mut self, _: TextRange, name: &str, arguments: &[Type]) {
        if name == "show" {
            self.0.extend(arguments.iter().map(ToString::to_string));
        }
    }
}

#[test]
fn code_that_uses_php_is_inferred() {
    let source = "<?php namespace App;
        enum Suit: string { case Hearts = 'h'; }
        class Failed extends \\RuntimeException {}
        show(strlen('a'), (new Failed)->getMessage(), (new Failed)->getPrevious(),
            Suit::from('h'), Suit::tryFrom('x'));
        preg_match('/a/', 'a', $matches);
        show(PHP_VERSION, PHP_INT_MAX, \\M_PI, strlen(...), 'a' |> trim(...), $matches);";
    let arena = LocalArena::new();
    let program = parse(&arena, source.as_bytes());
    let mut index = php();
    index.set("a.php".into(), summarize(program));
    let mut shown = Shown(Vec::new());
    analyze(program, &index, &mut shown);
    assert_eq!(
        shown.0,
        [
            "int",
            "string",
            "?Throwable",
            "App\\Suit",
            "?App\\Suit",
            "string",
            "int",
            "float",
            "Closure(string): int",
            "string",
            // 宣言は `?string[]`。`PREG_UNMATCHED_AS_NULL` を渡さなければ、null は入らない。
            "string[]",
        ]
    );
}

#[test]
fn declarations_of_the_project_come_first() {
    let mut index = php();
    let source = "<?php
        if (! function_exists('str_contains')) { function str_contains($a, $b): int {} }
        interface Stringable { function own(): int; }";
    let path = Path::new("polyfill.php");
    let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
    index.set(path.into(), summary);

    assert_eq!(returned(&index, "str_contains").as_deref(), Some("int"));
    assert!(index.method("Stringable", "own").is_some());
    // PHP の標準の宣言にはファイルがない。
    let files = |name| {
        index
            .classes(name)
            .map(|(file, _)| file)
            .collect::<Vec<_>>()
    };
    assert_eq!(files("stringable"), [Some(path), None]);
    assert_eq!(files("Exception"), [None]);
    let functions = index.functions("str_contains").map(|(file, _)| file);
    assert_eq!(functions.collect::<Vec<_>>(), [Some(path), None]);

    index.remove(path);
    assert_eq!(returned(&index, "str_contains").as_deref(), Some("bool"));
}
