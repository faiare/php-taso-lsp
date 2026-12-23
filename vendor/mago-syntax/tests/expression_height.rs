use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_syntax::cst::{Node, Program, Statement};
use mago_syntax::error::ParseError;
use mago_syntax::parser::parse_file_content_with_settings;
use mago_syntax::settings::ParserSettings;

fn height(node: Node) -> usize {
    let mut highest = 0;
    node.visit_children(|child| highest = highest.max(height(child)));
    highest + 1
}

fn check(source: &str, test: impl Fn(&Program) + Send + Sync) {
    std::thread::scope(|scope| {
        let run = || {
            let arena = LocalArena::new();
            let settings = ParserSettings { recover_incomplete: true, ..ParserSettings::default() };
            test(parse_file_content_with_settings(&arena, FileId::new(b"a.php"), source.as_bytes(), settings));
        };
        std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, run).unwrap();
    });
}

fn is_limited(program: &Program) -> bool {
    program.errors.iter().any(|error| matches!(error, ParseError::RecursionLimitExceeded(_)))
}

#[test]
fn long_chains_are_cut_and_the_rest_is_kept() {
    for link in [" . $a", "->b", "[1]", "->b($c)", " ? 1 : 2"] {
        check(&format!("<?php $a{}; class A {{}}", link.repeat(20_000)), |program| {
            assert!(height(Node::Program(program)) < 10_000, "{link}");
            assert!(is_limited(program), "{link}");
            assert!(matches!(program.statements.last(), Some(Statement::Class(_))), "{link}");
        });
    }
}

#[test]
fn chains_below_the_limit_are_untouched() {
    check(&format!("<?php $a{};", " . $a".repeat(900)), |program| {
        assert!(program.errors.is_empty());
        assert!(height(Node::Program(program)) > 900);
    });
}

#[test]
fn nested_variables_and_types_are_limited() {
    for source in
        [format!("<?php {}a;", "$".repeat(20_000)), format!("<?php function f({}A $a) {{}}", "A|".repeat(20_000))]
    {
        check(&source, |program| assert!(is_limited(program)));
    }
}

#[test]
fn a_brace_offset_is_still_read() {
    check("<?php $a{0}; $a{$b[1] . 'c'};", |program| assert!(program.errors.is_empty()));
}
