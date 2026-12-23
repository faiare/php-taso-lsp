use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_syntax::cst::{ClassLikeMember, Statement};
use mago_syntax::parser::parse_file_content_with_settings;
use mago_syntax::settings::ParserSettings;

fn methods(source: &str, recover_incomplete: bool) -> (Vec<String>, usize) {
    let arena = LocalArena::new();
    let settings = ParserSettings { recover_incomplete, ..ParserSettings::default() };
    let program = parse_file_content_with_settings(&arena, FileId::new(b"a.php"), source.as_bytes(), settings);
    let methods = program
        .statements
        .iter()
        .filter_map(|statement| match statement {
            Statement::Class(class) => Some(class.members.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|member| match member {
            ClassLikeMember::Method(method) => Some(String::from_utf8_lossy(method.name.value).into_owned()),
            _ => None,
        })
        .collect();
    (methods, program.errors.len())
}

#[test]
fn methods_after_an_unclosed_block_stay_methods() {
    for unfinished in ["if ($a) {", "foreach ($a as $b) {", "$f = function () {", "if ($a) { if ($b) {"] {
        for visibility in ["public", "protected static", "private"] {
            let source =
                format!("<?php class C {{ public function a() {{ {unfinished} }} {visibility} function b() {{}} function c() {{}} }}");
            let (names, errors) = methods(&source, true);
            assert_eq!(names, ["a", "b", "c"], "{source}");
            assert!(errors > 0, "{source}");
        }
    }
}

#[test]
fn closed_blocks_are_unchanged() {
    let source = "<?php class C { public function a() { if ($a) {} } private function b() {} }";
    assert_eq!(methods(source, true), methods(source, false));
    assert_eq!(methods(source, true).1, 0);
}
