// Ported from Phpactor (MIT, Copyright (c) 2018 Daniel Leech): lib/DocblockParser/Printer/TestPrinter.php @ 8244fb37

//! docblock の構文解析。Phpactor のテスト（`fixtures/phpactor/docblock`）と、壊れた入力。

use std::fs;
use std::path::Path;

use php_taso_lsp::docblock::{AssertWhen, ShapeItem, Tag, TagKind, TypeSyntax, Typed, tags};

/// 上流の形式で木を書き出す。説明の文は、タグとタグの間のソースから取る。
struct Printer {
    out: String,
    indent: usize,
}

impl Printer {
    /// 節を書く。`body` は中身。
    fn node(&mut self, name: &str, body: impl FnOnce(&mut Self)) {
        self.out += "\n";
        self.out += &" ".repeat(self.indent);
        self.out += name;
        self.out += ": = ";
        self.indent += 1;
        body(self);
        self.indent -= 1;
    }

    fn token(&mut self, name: &str, token: &str) {
        self.node(name, |this| this.out += token);
    }

    fn variable(&mut self, name: Option<&str>) {
        if let Some(name) = name {
            self.token("VariableNode", &format!("${name}"));
        }
    }

    fn optional(&mut self, r#type: Option<&TypeSyntax>) {
        if let Some(r#type) = r#type {
            self.r#type(r#type);
        }
    }

    fn typed(&mut self, typed: &Typed) {
        self.optional(typed.r#type.as_ref());
        self.variable(typed.name);
    }

    fn joined(&mut self, types: &[TypeSyntax], separator: &str) {
        for (index, r#type) in types.iter().enumerate() {
            if index > 0 {
                self.out += separator;
            }
            self.r#type(r#type);
        }
    }

    fn list(&mut self, types: &[TypeSyntax], separator: &str) {
        self.node("TypeList", |this| this.joined(types, separator));
    }

    fn name(&mut self, name: &str) {
        let node = match name {
            "null" => "NullNode",
            "array" => "ArrayNode",
            "list" => "ListNode",
            "int" | "float" | "bool" | "class-string" | "string" | "mixed" | "callable"
            | "false" => "ScalarNode",
            _ => "ClassNode",
        };
        self.token(node, name);
    }

    fn item(&mut self, item: &ShapeItem) {
        self.node("ArrayKeyValueNode", |this| {
            // 上流は、値の `?` を「省略できる」の印と読む。
            let value = match &item.value {
                TypeSyntax::Nullable(inner) => {
                    this.out += "?";
                    inner
                }
                other => other,
            };
            if let Some(key) = item.key {
                this.out += key;
                this.out += ":";
            }
            this.r#type(value);
        });
    }

    fn r#type(&mut self, r#type: &TypeSyntax) {
        match r#type {
            TypeSyntax::Name(name) => self.name(name),
            TypeSyntax::This => self.token("ThisNode", "$this"),
            TypeSyntax::String(value) => self.token("LiteralStringNode", value),
            TypeSyntax::Integer(value) => self.token("LiteralIntegerNode", value),
            TypeSyntax::Float(value) => self.token("LiteralFloatNode", value),
            TypeSyntax::Nullable(inner) => self.node("NullableNode", |this| {
                this.out += "?";
                this.r#type(inner);
            }),
            TypeSyntax::Parenthesized(inner) => self.node("ParenthesizedType", |this| {
                this.out += "(";
                this.r#type(inner);
                this.out += ")";
            }),
            TypeSyntax::List(inner) => self.node("ListBracketsNode", |this| {
                this.r#type(inner);
                this.out += "[]";
            }),
            TypeSyntax::Generic { name, arguments } => self.node("GenericNode", |this| {
                this.name(name);
                this.out += "<";
                this.list(arguments, ",");
                this.out += ">";
            }),
            TypeSyntax::Shape { items, .. } => self.node("ArrayShapeNode", |this| {
                this.out += "{";
                this.node("ArrayKeyValueList", |this| {
                    for (index, item) in items.iter().enumerate() {
                        if index > 0 {
                            this.out += ",";
                        }
                        this.item(item);
                    }
                });
                this.out += "}";
            }),
            TypeSyntax::Callable {
                name,
                parameters,
                returned,
            } => self.node("CallableNode", |this| {
                this.out += name;
                this.out += "(";
                if !parameters.is_empty() {
                    this.list(parameters, ",");
                }
                this.out += ")";
                if let Some(returned) = returned {
                    this.out += ":";
                    this.r#type(returned);
                }
            }),
            TypeSyntax::Constant { class, constant } => self.node("ConstantNode", |this| {
                this.name(class);
                this.out += "::";
                this.out += constant;
            }),
            TypeSyntax::Conditional(conditional) => self.node("ConditionalNode", |this| {
                this.token("VariableNode", conditional.subject);
                if let Some(is) = &conditional.is {
                    this.out += "is";
                    this.r#type(is);
                }
                if let Some((then, otherwise)) = &conditional.branches {
                    this.out += "?";
                    this.r#type(then);
                    this.out += ":";
                    this.r#type(otherwise);
                }
            }),
            TypeSyntax::Union(types) => self.node("UnionNode", |this| this.list(types, "|")),
            TypeSyntax::Intersection(types) => {
                self.node("IntersectionNode", |this| this.list(types, "&"));
            }
            TypeSyntax::Unsupported => self.token("UnsupportedNode", ""),
        }
    }

    /// `text` は、タグの後ろの、次のタグまでの文。`true` を返したら、文はタグの中に書いた。
    fn tag(&mut self, tag: &Tag, source: &str, text: &str) -> bool {
        let written = &source[tag.range.clone()];
        let name = written.split_whitespace().next().unwrap();
        let mut has_text = false;
        let mut write = |node: &str, body: &mut dyn FnMut(&mut Self)| {
            self.node(node, |this| {
                this.out += name;
                body(this);
            });
        };
        match &tag.kind {
            TagKind::Param(typed) => {
                write("ParamTag", &mut |this| this.typed(typed));
                has_text = true;
            }
            TagKind::Var(typed) => write("VarTag", &mut |this| this.typed(typed)),
            TagKind::Return(r#type) => {
                write("ReturnTag", &mut |this| this.optional(r#type.as_ref()));
                has_text = true;
            }
            TagKind::Property { r#type, name } => write("PropertyTag", &mut |this| {
                this.optional(r#type.as_ref());
                this.out += "$";
                this.out += name.unwrap().text;
            }),
            TagKind::Method {
                returned,
                name,
                parameters,
                ..
            } => {
                write("MethodTag", &mut |this| {
                    if written.contains(" static ") {
                        this.out += "static";
                    }
                    this.optional(returned.as_ref());
                    this.out += name.unwrap().text;
                    this.out += "(";
                    if !parameters.is_empty() {
                        this.node("ParameterList", |this| {
                            for (index, parameter) in parameters.iter().enumerate() {
                                if index > 0 {
                                    this.out += ",";
                                }
                                this.node("ParameterTag", |this| this.typed(parameter));
                            }
                        });
                    }
                    this.out += ")";
                });
                has_text = true;
            }
            TagKind::Mixin(r#type) => {
                write("MixinTag", &mut |this| this.optional(r#type.as_ref()));
            }
            TagKind::Template { name, bound } => write("TemplateTag", &mut |this| {
                this.out += name.unwrap();
                if bound.is_some() {
                    this.out += "of";
                }
                this.optional(bound.as_ref());
            }),
            TagKind::Extends(r#type) => {
                write("ExtendsTag", &mut |this| this.optional(r#type.as_ref()));
            }
            TagKind::Implements(types) => {
                write("ImplementsTag", &mut |this| this.joined(types, ","));
            }
            TagKind::Use(r#type) => write("UseTag", &mut |this| this.optional(r#type.as_ref())),
            TagKind::TypeAlias { name, r#type } => write("TypeAliasTag", &mut |this| {
                this.name(name.unwrap());
                if written.contains('=') {
                    this.out += "=";
                }
                this.optional(r#type.as_ref());
            }),
            TagKind::Assert {
                negated,
                equality,
                r#type,
                name,
                ..
            } => write("AssertTag", &mut |this| {
                this.out.extend(negated.then_some('!'));
                this.out.extend(equality.then_some('='));
                this.optional(r#type.as_ref());
                this.variable(*name);
            }),
            TagKind::Throws(r#type) => {
                write("ThrowsTag", &mut |this| this.optional(r#type.as_ref()));
                has_text = !text.trim_matches([' ', '\n', '*']).is_empty();
            }
            TagKind::Deprecated => {
                write("DeprecatedTag", &mut |_| {});
                has_text = true;
            }
            TagKind::ImportType { .. } | TagKind::Global(_) | TagKind::Unknown => {
                write("UnknownTag", &mut |_| {})
            }
        }
        if has_text {
            self.indent += 1;
            self.token("TextNode", text);
            self.indent -= 1;
        }
        has_text
    }
}

fn print(source: &str) -> String {
    let mut printer = Printer {
        out: "Docblock: = ".into(),
        indent: 1,
    };
    let end = source.rfind("*/").unwrap();
    let tags: Vec<_> = tags(&source[..end]).collect();
    printer.node("ElementList", |this| {
        this.out += &source[..tags.first().map_or(end, |tag| tag.range.start)];
        for (index, tag) in tags.iter().enumerate() {
            let next = tags.get(index + 1).map_or(end, |tag| tag.range.start);
            let text = &source[tag.range.end..next];
            if !this.tag(tag, source, text) {
                this.out += text;
            }
        }
        this.out += &source[end..];
    });
    printer.out
}

/// 比べない違いを除く。空白のほか、この構文に残さないもの（末尾の `,`・型引数の変性・
/// `@method` の引数の初期値）。
fn normalize(printed: &str) -> String {
    let mut text: String = printed
        .lines()
        .filter(|line| !line.contains("NullValue: ="))
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ");
    for variance in ["contravariant", "covariant", "invariant", "bivariant"] {
        text = text.replace(&format!("{variance} ClassNode"), "ClassNode");
    }
    text.replace(",}", "}").replace(' ', "")
}

#[test]
fn upstream_examples() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/phpactor/docblock");
    let mut failures = Vec::new();
    let mut total = 0;
    for file in fs::read_dir(directory).unwrap() {
        let path = file.unwrap().path();
        let example = fs::read_to_string(&path).unwrap();
        let (source, expected) = example.split_once("---").unwrap();
        // `NullValue` の行の終わりにある `,` と `)` は、前の行に続ける。
        let expected = expected
            .replace("\n     NullValue: = ,", ",\n")
            .replace("\n     NullValue: = )", ")\n");
        let (expected, actual) = (normalize(&expected), normalize(&print(source)));
        total += 1;
        if expected != actual {
            failures.push(format!("{}\n{expected}\n{actual}", path.display()));
        }
    }
    assert_eq!(total, 89, "上流のテストが揃っていない");
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// 途中で切れた入力や、深い入れ子でも落ちず、読めない型の一部だけを答えない。
#[test]
fn broken_docblocks_do_not_panic() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/phpactor/docblock");
    for file in fs::read_dir(directory).unwrap() {
        let example = fs::read_to_string(file.unwrap().path()).unwrap();
        for (end, _) in example.char_indices() {
            tags(&example[..end]).for_each(drop);
        }
    }
    for part in [
        "(", "?", "a<", "a{", "a{b:", "a(", "a(b,", "[]", "a|", "$x is ", "é", "'",
    ] {
        for tag in ["return", "param", "method", "implements", "phpstan-type"] {
            let source = format!("/** @{tag} a{} */", part.repeat(20_000));
            tags(&source).for_each(drop);
        }
    }
    for broken in [
        "array<int",
        "Foo|",
        "array{a: int",
        "(Foo",
        "A&B|C",
        "T['a']",
    ] {
        let source = format!("/** @return {broken} */");
        let Some(Tag {
            kind: TagKind::Return(Some(found)),
            ..
        }) = tags(&source).next()
        else {
            panic!("{broken}");
        };
        let unsupported = match &found {
            TypeSyntax::Union(types) => types.contains(&TypeSyntax::Unsupported),
            other => *other == TypeSyntax::Unsupported,
        };
        assert!(unsupported, "{broken}: {found:?}");
    }
}

#[test]
fn tags_are_told_from_prose() {
    let kinds = |source: &'static str| tags(source).map(|tag| tag.kind).collect::<Vec<_>>();
    let name = |name: &'static str| Some(TypeSyntax::Name(name));
    assert_eq!(kinds("/** a@var.jp {@see Foo} `@var Foo` */"), []);
    // 型は、タグと同じ行から始まるものだけを読む。
    assert_eq!(
        kinds("/**\n * @return\n * Returns it\n * @mixin Foo\n */"),
        [TagKind::Return(None), TagKind::Mixin(name("Foo"))]
    );
    assert_eq!(
        kinds("/** @param Foo &$a\n * @param int ...$b */"),
        [
            TagKind::Param(Typed {
                r#type: name("Foo"),
                name: Some("a")
            }),
            TagKind::Param(Typed {
                r#type: name("int"),
                name: Some("b")
            }),
        ]
    );
}

#[test]
fn methods_may_omit_the_type() {
    let method = |source: &'static str| match tags(source).next().unwrap().kind {
        TagKind::Method { returned, name, .. } => (returned, name.map(|name| name.text)),
        other => panic!("{other:?}"),
    };
    let name = |name: &'static str| Some(TypeSyntax::Name(name));
    assert_eq!(method("/** @method foo() */"), (None, Some("foo")));
    assert_eq!(
        method("/** @method static foo() */"),
        (name("static"), Some("foo"))
    );
    assert_eq!(
        method("/** @method static static foo() */"),
        (name("static"), Some("foo"))
    );
    assert_eq!(
        method("/** @method int foo(array $a = [1, (2)], $b) */"),
        (name("int"), Some("foo"))
    );
    assert_eq!(
        method("/** @method $this foo() */"),
        (Some(TypeSyntax::This), Some("foo"))
    );
}

#[test]
fn assertions_name_what_they_check() {
    let assertion = |source: &'static str| match tags(source).next().unwrap().kind {
        TagKind::Assert {
            when,
            negated,
            equality,
            name,
            ..
        } => (when, negated, equality, name),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        assertion("/** @phpstan-assert !=null $a */"),
        (AssertWhen::Returned, true, true, Some("a"))
    );
    assert_eq!(
        assertion("/** @psalm-assert-if-true =Foo $this->foo */"),
        (AssertWhen::True, false, true, Some("this->foo"))
    );
    // 変数とプロパティのほかは、`$this` や `$a` と取り違えない。
    for source in [
        "/** @phpstan-assert-if-false Foo $this->foo() */",
        "/** @phpstan-assert-if-false Foo $a->foo */",
        "/** @phpstan-assert-if-false Foo $this->foo->bar */",
    ] {
        assert_eq!(
            assertion(source),
            (AssertWhen::False, false, false, None),
            "{source}"
        );
    }
}
