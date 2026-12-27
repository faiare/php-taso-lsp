//! 機械が作ったファイルや壊れたファイルの、極端に長い式と深い入れ子で落ちないこと。
//!
//! スタックがあふれるとプロセスごと落ちるので、ここでは最後まで動けばよい。

use std::path::Path;
use std::sync::atomic::AtomicBool;

use mago_allocator::LocalArena;
use php_taso_lsp::actions;
use php_taso_lsp::completion::{complete, signature};
use php_taso_lsp::diagnostics::diagnose;
use php_taso_lsp::folders::Folders;
use php_taso_lsp::formatting::{Options, Style, format};
use php_taso_lsp::hints::hints;
use php_taso_lsp::index::Index;
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::locale::Locale;
use php_taso_lsp::parse::{Syntax, TextRange, parse};
use php_taso_lsp::project::summarize_source;
use php_taso_lsp::references::{Project, find};
use php_taso_lsp::symbols::outline::outline;
use php_taso_lsp::symbols::search::{locate, select};
use php_taso_lsp::tokens::tokens;
use php_taso_lsp::types::Type;
use serde_json::json;
use taso_lsp_testing::client::{at, uri};

use client::{Client, project};

#[allow(dead_code, reason = "一部の項目だけを使う")]
mod client;

/// サーバーと同じ大きさ（`src/server/mod.rs` の `STACK`）。
const STACK: usize = 256 << 20;
const REPEATED: usize = 50_000;
const NESTED: usize = 10_000;

/// サーバーと同じ大きさのスタックで動かす。
fn with_stack(work: impl FnOnce() + Send) {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .stack_size(STACK)
        .build()
        .unwrap();
    pool.install(work);
}

/// 最後に見た `$end` の型。
#[derive(Default)]
struct End(Option<Type>);

impl Observer for End {
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        if range.end - range.start == 4 {
            self.0 = Some(r#type.clone());
        }
    }
}

/// どの入り口でも読めることを確かめ、後ろに書いた `$end` の型を返す。
fn visit(code: &str) -> Option<Type> {
    // docblock の中の名前は、クラスの名前が書かれているファイルだけで探す。
    visit_source(
        "/a.php",
        &format!(
            "<?php class A {{ public $b; }} /** @see A::$b */ function f($a) {{ {code}\n $end = 1; gone(); }}"
        ),
    )
}

fn visit_source(path: &str, source: &str) -> Option<Type> {
    let path = Path::new(path);
    let syntax = Syntax::of(path);
    let mut index = Index::default();
    let summary = summarize_source(&LocalArena::new(), source.as_bytes(), syntax).unwrap();
    index.set(path.into(), summary);

    let arena = LocalArena::new();
    let mut end = End::default();
    let program = syntax.parse(&arena, source.as_bytes());
    analyze(program, &index, &mut end);
    let _ = diagnose(program, Path::new("a.php"), &index, &|_| None, &|| true);
    let _ = tokens(program, &index);
    let _ = hints(program, &index, TextRange::at(0, source.len()));

    // クラス・関数の名前と `$end` の所と、ファイル全体。
    let whole = TextRange::at(0, source.len());
    for range in [whole, TextRange::at(source.len(), 0)] {
        let read = |_: &Path| Some(source.as_bytes().to_vec());
        let _ = actions::find(&index, path, source, range, &read, &|_| true, true);
    }

    let project = Project {
        index: &index,
        folders: &Folders::new(["/"]),
        read: &|_| Some(source.as_bytes().to_vec()),
        cancelled: &AtomicBool::new(false),
    };
    let _ = outline(program);
    for range in [None, Some(TextRange::at(1, source.len() - 1))] {
        let options = Options {
            style: Style::Pint,
            tab_width: 4,
            uses_tabs: false,
        };
        let _ = format(source, range, options);
    }
    let selected = select(&project, "").unwrap();
    let selected: Vec<_> = selected.into_iter().map(|(_, declared)| declared).collect();
    let _ = locate(program, &selected);
    let variable = source.find("$a").unwrap();
    for symbol in [
        Symbol::Class("A".into()),
        Symbol::Property {
            class: "A".into(),
            name: "b".into(),
        },
        Symbol::Variable(TextRange::at(variable, 2)),
    ] {
        find(&project, path, &symbol).unwrap();
    }
    end.0
}

/// `code` の終わりを書いているときの、補完と引数の案内。
fn write(code: &str) {
    let source = format!("<?php class A {{ public $b; }} function f($a) {{ {code}");
    write_source(Syntax::Php, &source);
}

fn write_source(syntax: Syntax, source: &str) {
    let mut index = Index::default();
    let summary = summarize_source(&LocalArena::new(), source.as_bytes(), syntax).unwrap();
    index.set("/a.php".into(), summary);
    let _ = complete(&index, syntax, source, source.len());
    let _ = signature(&index, syntax, source, source.len());
}

#[test]
fn long_chains_do_not_hide_the_code_after_them() {
    with_stack(|| {
        for link in [
            " && $a",
            " || $a",
            " . $a",
            " + 1",
            "->b",
            "?->b",
            "->b($a)",
            "::b()",
            "[1]",
            "[]",
            "()",
            " ? 1 : $a",
            " instanceof A",
        ] {
            let code = format!("$a{};", link.repeat(REPEATED));
            assert_eq!(visit(&code), Some(Type::int(1)), "{link}");
        }
    });
}

#[test]
fn chains_inside_chains_are_limited_together() {
    with_stack(|| {
        let link = "->b".repeat(900);
        let code = (0..100).fold("$a".to_owned(), |inner, _| format!("({inner}{link})"));
        assert_eq!(visit(&format!("{code};")), Some(Type::int(1)));
        let code = (0..100).fold("$a".to_owned(), |inner, _| {
            format!("(function () {{ return {inner}{link}; }})()")
        });
        assert_eq!(visit(&format!("{code};")), Some(Type::int(1)));
    });
}

#[test]
fn constants_that_use_each_other_are_limited() {
    with_stack(|| {
        let long = " ? 1 : 1".repeat(900);
        let constants: String = (0..20)
            .map(|at| format!("const C{at} = C{}{long};", at + 1))
            .collect();
        visit(&format!("}} {constants} function g() {{ C0;"));
    });
}

#[test]
fn deep_nesting_does_not_overflow() {
    with_stack(|| {
        for opening in [
            "!",
            "-",
            "(",
            "[",
            "{",
            "[{(",
            "$",
            "${",
            "#[A(",
            "$a = ",
            "$a ?? ",
            "fn() => ",
            "if ($a) ",
            "if ($a) {} else ",
            "foreach ($a as $b) ",
            "match(1) { 1 => ",
            "function g() { ",
            "new class { function g() { ",
            "\"{$a[",
            "/** @var array<A> */ ",
        ] {
            visit(&opening.repeat(NESTED));
        }
        for hint in ["?", "A|", "A&", "("] {
            visit(&format!("}} function g({}A $a) {{", hint.repeat(NESTED)));
        }
    });
}

#[test]
fn deep_types_in_docblocks_do_not_overflow() {
    with_stack(|| {
        for opening in [
            "array<",
            "?",
            "(",
            "A|",
            "A&",
            "array{a: ",
            "callable(",
            "($a is ",
        ] {
            let nested = opening.repeat(NESTED);
            visit(&format!("/** @var {nested}A $a */ $a;"));
            visit(&format!("}} /** @param {nested}A $a */ function g($a) {{"));
        }
        visit(&format!("/** @var A{} $a */ $a;", "[]".repeat(NESTED)));
    });
}

#[test]
fn long_bindings_in_a_service_provider_do_not_overflow() {
    with_stack(|| {
        for body in [
            format!("$this->app{};", "->bind('a', A::class)".repeat(REPEATED)),
            "$this->app->bind('a', fn () => ".repeat(NESTED),
        ] {
            visit_source(
                "/a.php",
                &format!(
                    "<?php class A extends \\Illuminate\\Support\\ServiceProvider {{
                    public $b;
                    public function register($a) {{ {body}"
                ),
            );
        }
    });
}

#[test]
fn writing_after_extreme_code_does_not_overflow() {
    with_stack(|| {
        for link in [" && $a", " . $a", "->b", "->b($a)", "[1]", " ? 1 : $a"] {
            let chain = link.repeat(NESTED);
            for end in ["->", "::", "->b(", "; $", "; A::b("] {
                write(&format!("$a{chain}{end}"));
            }
        }
        for opening in [
            "(",
            "[",
            "{",
            "[{(",
            "f(",
            "fn() => ",
            "new class { function g() { ",
        ] {
            let nested = opening.repeat(NESTED);
            for end in ["$a->", "$", "f("] {
                write(&format!("{nested}{end}"));
            }
        }
    });
}

#[test]
fn nested_targets_do_not_take_exponential_time() {
    with_stack(|| {
        for (before, after) in [
            ("--", ""),
            ("(", " += 1)"),
            ("$a[", "]++"),
            ("$a[", "][0] = 1"),
            ("preg_match('', '', $a[", "])"),
            ("while ($a = 1) { $a->c; ", "}"),
            ("isset($a[", "])"),
            ("$a->c = [", "]"),
        ] {
            let code = [&before.repeat(100), "$a", &after.repeat(100), ";"].concat();
            visit(&code);
        }
    });
}

#[test]
fn chains_as_long_as_in_real_code_are_kept() {
    with_stack(|| {
        // Laravel と Symfony のファイルでは、最も長いもので 146 段。
        let source = format!("<?php $end = 'a'{};", " . 'a'".repeat(900));
        let arena = LocalArena::new();
        let mut end = End::default();
        analyze(
            parse(&arena, source.as_bytes()),
            &Index::default(),
            &mut end,
        );
        assert_eq!(end.0, Some(Type::string(&"a".repeat(901))));
    });
}

#[test]
fn unfinished_templates_are_read_once() {
    with_stack(|| {
        for part in [
            "@if(",
            "@if($a) ",
            "@foreach($a as $a) ",
            "@forelse($a as $a) @empty ",
            "@a(",
            "@a(@b(1)",
            "@a(1) ",
            "@endif ",
            "@if($a{",
            "@php(",
            "{{ ",
            "{{ $a{ ",
            "{!! {{ ",
            "@{{ ",
            "{{-- ",
            "<x-a :b=\"",
            "<x-a :$a ",
            "<?php ",
        ] {
            for line in ["", "\n"] {
                let source = [part, line].concat().repeat(REPEATED / 2);
                visit_source("/a.blade.php", &format!("{{{{ $a }}}} {source}"));
                write_source(Syntax::of(Path::new("/a.blade.php")), &source);
            }
        }
    });
}

/// 長い継承と、極端に長い既定値と型を持つメソッドを足す。
#[test]
fn extreme_declarations_are_implemented_or_left() {
    with_stack(|| {
        let interfaces: String = (1..1000)
            .map(|n| format!("interface I{n} extends I{} {{ function m{n}(); }} ", n - 1))
            .collect();
        let mut declarations = vec![format!("interface I0 {{}} {interfaces}")];
        for value in [
            format!("1{}", " + 1".repeat(REPEATED)),
            format!("{}1{}", "[".repeat(NESTED), "]".repeat(NESTED)),
        ] {
            declarations.push(format!("interface I999 {{ function m($a = {value}); }}"));
        }
        for hint in ["?", "A|", "("] {
            let hint = hint.repeat(NESTED);
            declarations.push(format!("interface I999 {{ function m({hint}A $a); }}"));
        }
        for (number, declared) in declarations.iter().enumerate() {
            let source = format!("<?php class A implements I999 {{}} {declared}");
            let path = Path::new("/a.php");
            let mut index = Index::default();
            let summary =
                summarize_source(&LocalArena::new(), source.as_bytes(), Syntax::Php).unwrap();
            index.set(path.into(), summary);
            let read = |_: &Path| Some(source.clone().into_bytes());
            let at = TextRange::at(12, 0);
            let found = actions::find(&index, path, &source, at, &read, &|_| true, false);
            if number == 0 {
                let title = found[0].title.text(Locale::default());
                assert!(title.contains("999"), "{title}");
            }
        }
    });
}

/// 構文の誤りがないので、整形まで進む。
#[test]
fn formatting_extreme_but_valid_code_does_not_overflow() {
    with_stack(|| {
        let mut statements = Vec::new();
        for (opening, innermost, closing) in [
            ("(", "1", ")"),
            ("[", "1", "]"),
            ("f(", "1", ")"),
            ("fn() => ", "1", ""),
            ("if ($a) { ", "g();", " }"),
        ] {
            for depth in [50, 100] {
                let (opening, closing) = (opening.repeat(depth), closing.repeat(depth));
                statements.push(format!("{opening}{innermost}{closing}"));
            }
        }
        for link in ["->b($a)", " . $a"] {
            statements.push(format!("$a{}", link.repeat(900)));
        }
        for mut statement in statements {
            if !statement.ends_with('}') {
                statement.push(';');
            }
            let source = format!("<?php\n\n{statement}\n");
            let arena = LocalArena::new();
            let program = parse(&arena, source.as_bytes());
            assert!(!program.has_errors(), "{source:.80}");
            for style in [Style::Per, Style::Pint] {
                let options = Options {
                    style,
                    tab_width: 4,
                    uses_tabs: false,
                };
                for range in [None, Some(TextRange::at(7, source.len() - 7))] {
                    let _ = format(&source, range, options);
                }
            }
        }
    });
}

/// HTML と、その中の PHP の、深い入れ子。
#[test]
fn formatting_extreme_templates_does_not_overflow() {
    let root = project("extreme_templates", &[]);
    let mut client = Client::open(&root, &json!({}));
    for depth in [100, 1_000, 20_000] {
        let nested = |open: &str, close: &str| open.repeat(depth) + &close.repeat(depth);
        let value = nested("[", "]");
        for (name, text) in [
            ("a.blade.php", format!("<p>{{{{ !{value} }}}}</p>\n")),
            ("a.blade.php", format!("@if(!{value}) @endif\n")),
            ("a.blade.php", format!("@php\n$a = {value};\n@endphp\n")),
            ("a.blade.php", format!("<x-a :b=\"{value}\" />\n")),
            ("a.blade.php", nested("<div>", "</div>")),
            ("a.blade.php", nested("@if(1) ", "@endif ")),
            ("b.php", format!("<p><?= {value} ?></p>\n")),
            (
                "b.php",
                nested("<?php if (1): ?>", "<?php endif ?>") + "<p></p>\n",
            ),
        ] {
            let path = root.join(name);
            client.did_open(&path, &text);
            // 答えは問わない。
            client.request(
                "textDocument/formatting",
                &json!({
                    "textDocument": {"uri": uri(&path)},
                    "options": {"tabSize": 4, "insertSpaces": true},
                }),
            );
        }
    }
}

/// 実装を探すときの、呼び出しの左の式と、長い継承。
#[test]
fn implementations_in_extreme_code_are_answered() {
    let call = "$a->m()";
    let mut sources: Vec<String> = ["->b($a)", " . $a", "[1]"]
        .iter()
        .map(|link| format!("$a{}; {call};", link.repeat(REPEATED)))
        .collect();
    for (opening, closing) in [("f(", ")"), ("[", "]"), ("fn() => ", ""), ("{", "}")] {
        let (opening, closing) = (opening.repeat(NESTED), closing.repeat(NESTED));
        sources.push(format!("{opening}{call}{closing};"));
    }
    let chain: String = (1..1000)
        .map(|n| format!("class C{n} extends C{} {{}} ", n - 1))
        .collect();
    let root = project("extreme_implementations", &[]);
    let path = root.join("a.php");
    let mut client = Client::open(&root, &json!({}));
    for source in sources {
        let text = format!(
            "<?php interface I {{ function m(); }} class C0 implements I {{ function m() {{}} }} {chain}\nfunction f(I $a) {{ {source} }}"
        );
        client.did_open(&path, &text);
        let line = text.lines().nth(1).unwrap();
        // 深すぎる所は読まないので、答えの中身は問わない。
        let column = line.rfind("m()").unwrap();
        client.request("textDocument/implementation", &at(&path, 1, column));
        let found = client.request("textDocument/implementation", &at(&path, 0, 29));
        assert_eq!(found.as_array().unwrap().len(), 1);
    }
}
