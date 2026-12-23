use std::{fmt::Write as _, fs, hint::black_box, ops::ControlFlow, time::Instant};

type Facts = String;
fn squeeze(b: &[u8]) -> String { String::from_utf8_lossy(b).split_whitespace().collect() }
fn fact(o: &mut Facts, k: char, at: usize, name: &[u8]) {
    if !name.is_empty() { writeln!(o, "{k} {at} {}", String::from_utf8_lossy(name)).unwrap(); }
}
fn recv(o: &mut Facts, text: &[u8]) {
    let t = squeeze(text);
    if t.contains("zzRecv") || t.contains("ZzRecv") { writeln!(o, "R 0 {t}").unwrap(); }
}

mod mago {
    use super::*;
    use mago_allocator::LocalArena;
    use mago_database::file::FileId;
    use mago_span::HasSpan;
    use mago_syntax::{cst::*, parser::parse_file_content_with_settings, settings::ParserSettings};
    pub fn settings() -> ParserSettings { ParserSettings { recover_incomplete: true, ..Default::default() } }
    pub fn parse<'a>(a: &'a LocalArena, s: &[u8]) -> &'a Program<'a> {
        parse_file_content_with_settings(a, FileId::new(b"a.php"), s, settings())
    }
    fn text<'s>(s: &'s [u8], n: &impl HasSpan) -> &'s [u8] {
        let sp = n.span(); &s[sp.start.offset as usize..sp.end.offset as usize]
    }
    fn sel(o: &mut Facts, k: char, m: &ClassLikeMemberSelector) {
        match m {
            ClassLikeMemberSelector::Identifier(i) => fact(o, k, i.span.start.offset as usize, i.value),
            ClassLikeMemberSelector::Variable(v) => { let _ = v; }
            _ => {}
        }
    }
    pub fn facts(s: &[u8]) -> Facts {
        let a = LocalArena::new();
        let p = parse(&a, s);
        let mut o = Facts::new();
        walk(Node::Program(p), s, &mut o);
        o
    }
    fn walk(n: Node, s: &[u8], o: &mut Facts) {
        let id = |o: &mut Facts, k, i: &LocalIdentifier| fact(o, k, i.span.start.offset as usize, i.value);
        match n {
            Node::Class(c) => id(o, 'C', &c.name),
            Node::Interface(c) => id(o, 'C', &c.name),
            Node::Trait(c) => id(o, 'C', &c.name),
            Node::Enum(c) => id(o, 'C', &c.name),
            Node::Method(m) => id(o, 'M', &m.name),
            Node::Function(f) => id(o, 'F', &f.name),
            Node::PropertyAccess(x) => { sel(o, 'A', &x.property); recv(o, text(s, x.object)) }
            Node::NullSafePropertyAccess(x) => { sel(o, 'A', &x.property); recv(o, text(s, x.object)) }
            Node::MethodCall(x) => { sel(o, 'A', &x.method); recv(o, text(s, x.object)) }
            Node::NullSafeMethodCall(x) => { sel(o, 'A', &x.method); recv(o, text(s, x.object)) }
            Node::MethodPartialApplication(x) => { sel(o, 'A', &x.method); recv(o, text(s, x.object)) }
            Node::StaticMethodCall(x) => { sel(o, 'S', &x.method); recv(o, text(s, x.class)) }
            Node::StaticMethodPartialApplication(x) => sel(o, 'S', &x.method),
            Node::StaticPropertyAccess(x) => recv(o, text(s, x.class)),
            Node::ClassConstantAccess(x) => {
                if let ClassLikeConstantSelector::Identifier(i) = &x.constant { id(o, 'S', i) }
                recv(o, text(s, x.class))
            }
            _ => {}
        }
        n.visit_children(|c| walk(c, s, o));
    }
}

mod phprs {
    use super::*;
    use php_ast::{ast::*, visitor::*};
    struct V<'t> { s: &'t [u8], o: Facts }
    impl V<'_> {
        fn m(&mut self, k: char, e: &Expr) {
            if let ExprKind::Identifier(n) = &e.kind { fact(&mut self.o, k, e.span.start as usize, n.as_str().as_bytes()) }
        }
        fn r(&mut self, e: &Expr) { let t = &self.s[e.span.start as usize..e.span.end as usize]; recv(&mut self.o, t) }
        fn i(&mut self, k: char, i: &Ident) {
            let (a, b) = (i.span.start as usize, i.span.end as usize);
            if i.as_str().is_some() { let t = &self.s[a..b]; fact(&mut self.o, k, a, t) }
        }
    }
    impl<'a, 'src> Visitor<'a, 'src> for V<'_> {
        type Break = ();
        fn visit_stmt(&mut self, x: &Stmt<'a, 'src>) -> ControlFlow<()> {
            match &x.kind {
                StmtKind::Class(c) => if let Some(n) = &c.name { self.i('C', n) },
                StmtKind::Interface(c) => self.i('C', &c.name),
                StmtKind::Trait(c) => self.i('C', &c.name),
                StmtKind::Enum(c) => self.i('C', &c.name),
                StmtKind::Function(c) => self.i('F', &c.name),
                _ => {}
            }
            walk_stmt(self, x)
        }
        fn visit_class_member(&mut self, x: &ClassMember<'a, 'src>) -> ControlFlow<()> {
            if let ClassMemberKind::Method(m) = &x.kind { self.i('M', &m.name) }
            walk_class_member(self, x)
        }
        fn visit_enum_member(&mut self, x: &EnumMember<'a, 'src>) -> ControlFlow<()> {
            if let EnumMemberKind::Method(m) = &x.kind { self.i('M', &m.name) }
            walk_enum_member(self, x)
        }
        fn visit_expr(&mut self, x: &Expr<'a, 'src>) -> ControlFlow<()> {
            match &x.kind {
                ExprKind::PropertyAccess(p) | ExprKind::NullsafePropertyAccess(p) => { self.m('A', p.property); self.r(p.object) }
                ExprKind::MethodCall(p) | ExprKind::NullsafeMethodCall(p) => { self.m('A', p.method); self.r(p.object) }
                ExprKind::StaticMethodCall(p) => { self.m('S', p.method); self.r(p.class) }
                ExprKind::ClassConstAccess(p) => { self.m('S', p.member); self.r(p.class) }
                ExprKind::StaticPropertyAccess(p) => self.r(p.class),
                ExprKind::ClassConstAccessDynamic { class, .. } | ExprKind::StaticPropertyAccessDynamic { class, .. } => self.r(class),
                ExprKind::CallableCreate(c) => match &c.kind {
                    CallableCreateKind::Method { object, method } | CallableCreateKind::NullsafeMethod { object, method } => { self.m('A', method); self.r(object) }
                    CallableCreateKind::StaticMethod { method, .. } => self.m('S', method),
                    _ => {}
                },
                _ => {}
            }
            walk_expr(self, x)
        }
    }
    pub fn facts(s: &str) -> Facts {
        let a = bumpalo::Bump::new();
        let r = php_rs_parser::parse_arena(&a, s);
        let mut v = V { s: s.as_bytes(), o: Facts::new() };
        let _ = v.visit_program(&r.program);
        v.o
    }
}

mod ts {
    use super::*;
    use tree_sitter::{Node, Parser};
    pub fn parser() -> Parser { let mut p = Parser::new(); p.set_language(&tree_sitter_php::LANGUAGE_PHP.into()).unwrap(); p }
    pub fn facts(p: &mut Parser, s: &str) -> Facts {
        let t = p.parse(s, None).unwrap();
        let mut o = Facts::new();
        walk(t.root_node(), s.as_bytes(), &mut o);
        o
    }
    fn walk(n: Node, s: &[u8], o: &mut Facts) {
        let name = |o: &mut Facts, k, x: Option<Node>| if let Some(x) = x { if x.kind() == "name" && !x.is_missing() { fact(o, k, x.start_byte(), &s[x.byte_range()]) } };
        let r = |o: &mut Facts, x: Option<Node>| if let Some(x) = x { recv(o, &s[x.byte_range()]) };
        match n.kind() {
            "class_declaration" | "interface_declaration" | "trait_declaration" | "enum_declaration" => name(o, 'C', n.child_by_field_name("name")),
            "method_declaration" => name(o, 'M', n.child_by_field_name("name")),
            "function_definition" => name(o, 'F', n.child_by_field_name("name")),
            "member_access_expression" | "member_call_expression" | "nullsafe_member_access_expression" | "nullsafe_member_call_expression" => {
                name(o, 'A', n.child_by_field_name("name")); r(o, n.child_by_field_name("object"))
            }
            "scoped_call_expression" => { name(o, 'S', n.child_by_field_name("name")); r(o, n.child_by_field_name("scope")) }
            "scoped_property_access_expression" => r(o, n.child_by_field_name("scope")),
            "class_constant_access_expression" => {
                let c = n.named_child_count();
                if c > 0 { r(o, n.named_child(0)) }
                if c > 1 { name(o, 'S', n.named_child((c - 1) as u32)) }
            }
            _ => {}
        }
        let mut c = n.walk();
        for x in n.children(&mut c) { walk(x, s, o) }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    // 深い再帰に備える
    std::thread::Builder::new().stack_size(512 << 20).spawn(move || run(&a)).unwrap().join().unwrap();
}

fn run(a: &[String]) {
    let (mode, which) = (a[1].as_str(), a[2].as_str());
    if mode == "facts" {
        let mut fs: Vec<_> = fs::read_dir(&a[3]).unwrap().map(|e| e.unwrap().path()).collect();
        fs.sort();
        let mut out = String::new();
        let mut tp = ts::parser();
        for f in fs {
            let s = fs::read_to_string(&f).unwrap();
            writeln!(out, "@{}", f.file_stem().unwrap().to_str().unwrap()).unwrap();
            out += &match which { "mago" => mago::facts(s.as_bytes()), "phprs" => phprs::facts(&s), _ => ts::facts(&mut tp, &s) };
        }
        fs::write(&a[4], out).unwrap();
        return;
    }
    let list = fs::read_to_string(&a[3]).unwrap();
    let srcs: Vec<(String, String)> = list.lines().map(|f| (f.to_owned(), String::from_utf8_lossy(&fs::read(f).unwrap()).into_owned())).collect();
    let mb = srcs.iter().map(|s| s.1.len()).sum::<usize>() as f64 / 1e6;
    if mode == "errors" {
        let mut tp = ts::parser();
        for (f, s) in &srcs {
            let bad = match which {
                "mago" => { let a = mago_allocator::LocalArena::new(); mago::parse(&a, s.as_bytes()).has_errors() }
                "phprs" => { let a = bumpalo::Bump::new(); !php_rs_parser::parse_arena(&a, s).errors.is_empty() }
                _ => tp.parse(s, None).unwrap().root_node().has_error(),
            };
            if bad { println!("{f}") }
        }
        return;
    }
    if mode == "speed" {
        let mut best = f64::MAX;
        for _ in 0..5 {
            let t = Instant::now();
            match which {
                "mago" => { let mut a = mago_allocator::LocalArena::new(); for (_, s) in &srcs { black_box(mago::parse(&a, s.as_bytes()).statements.len()); a.reset(); } }
                "phprs" => { let mut c = php_rs_parser::ParserContext::new(); for (_, s) in &srcs { black_box(c.reparse(s).program.stmts.len()); } }
                _ => { let mut p = ts::parser(); for (_, s) in &srcs { black_box(p.parse(s, None).unwrap().root_node().child_count()); } }
            }
            best = best.min(t.elapsed().as_secs_f64() * 1e3);
        }
        println!("{which} files={} MB={mb:.1} ms={best:.0} MB/s={:.0}", srcs.len(), mb * 1e3 / best);
        return;
    }
    if mode == "incr" { // 大きな 1 ファイルの途中に 1 文字ずつ入力する
        let s = &srcs[0].1;
        let at = s[..s.len() / 2].rfind(";\n").unwrap() + 2;
        let typed = "$this->foo";
        let mut v: Vec<f64> = vec![];
        for _ in 0..50 {
            let mut p = ts::parser();
            let mut old = p.parse(s, None).unwrap();
            for i in 1..=typed.len() {
                let cur = format!("{}{}{}", &s[..at], &typed[..i], &s[at..]);
                let t = Instant::now();
                match which {
                    "mago" => { let a = mago_allocator::LocalArena::new(); black_box(mago::parse(&a, cur.as_bytes()).statements.len()); }
                    "phprs" => { let a = bumpalo::Bump::new(); black_box(php_rs_parser::parse_arena(&a, &cur).program.stmts.len()); }
                    _ => {
                        let pt = |b: usize| { let l = cur[..b].matches('\n').count(); tree_sitter::Point::new(l, b - cur[..b].rfind('\n').map_or(0, |x| x + 1)) };
                        let (x, y) = (at + i - 1, at + i);
                        let e = tree_sitter::InputEdit { start_byte: x, old_end_byte: x, new_end_byte: y, start_position: pt(x), old_end_position: pt(x), new_end_position: pt(y) };
                        let t2 = Instant::now();
                        old.edit(&e); old = p.parse(&cur, Some(&old)).unwrap();
                        v.push(t2.elapsed().as_secs_f64() * 1e6); continue;
                    }
                }
                v.push(t.elapsed().as_secs_f64() * 1e6);
            }
        }
        v.sort_by(f64::total_cmp);
        println!("{which} {} KB median={:.0}us p95={:.0}us", s.len() / 1000, v[v.len() / 2], v[v.len() * 95 / 100]);
        return;
    }
    // hold: 全ファイルの木を保持する。ピークは /usr/bin/time で読む
    let mut keep: Vec<Box<dyn std::any::Any>> = vec![];
    let mut n = 0usize;
    match which {
        "none" => {}
        "mago" => for (_, s) in &srcs { let a = Box::new(mago_allocator::LocalArena::new()); n += mago::parse(&a, s.as_bytes()).statements.len(); keep.push(a) },
        "mago1" => { let a = Box::leak(Box::new(mago_allocator::LocalArena::new())); for (_, s) in &srcs { n += mago::parse(a, s.as_bytes()).statements.len(); } }
        "phprs1" => { let a = Box::leak(Box::new(bumpalo::Bump::new())); for (_, s) in &srcs { let r = php_rs_parser::parse_arena(a, s); n += r.program.stmts.len(); std::mem::forget(r); } }
        "phprs" => for (_, s) in &srcs { let a = Box::new(bumpalo::Bump::new()); let r = php_rs_parser::parse_arena(&a, s); n += r.program.stmts.len(); std::mem::forget(r); keep.push(a) },
        _ => { let mut p = ts::parser(); for (_, s) in &srcs { let t = p.parse(s, None).unwrap(); n += t.root_node().child_count() as usize; keep.push(Box::new(t)) } }
    }
    println!("{which} hold files={} MB={mb:.1} kept={} n={n}", srcs.len(), keep.len());
}
