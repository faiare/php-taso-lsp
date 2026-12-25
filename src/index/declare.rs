//! 構文木と docblock から宣言を集める。

use std::borrow::Cow;
use std::sync::Arc;

use mago_span::HasSpan;
use mago_syntax::comments::docblock::get_docblock_before_position;
use mago_syntax::cst::{
    Access, AnonymousClass, Argument, AttributeList, BinaryOperator, Call,
    ClassLikeConstantSelector, ClassLikeMember, EnumCaseItem, Expression, FunctionCall,
    FunctionLikeParameterList, FunctionLikeReturnTypeHint, Hint, Identifier, IfBody, Literal,
    LocalIdentifier, Method, MethodBody, Modifier, PartialArgument, Program,
    Property as PropertySyntax, PropertyItem, Sequence, Statement, TraitUse, TraitUseAdaptation,
    TraitUseMethodReference, TraitUseSpecification, Trivia,
};

use super::narrow::narrow;
use super::{
    Assert, Class, ClassDocs, ClassKind, Constant, ConstantValue, FileSummary, Function,
    FunctionDocs, Parameter, Property, Template, TraitAlias, Visibility, Words, attribute_target,
    local_names,
};
use crate::compact::{Compact, Strings};
use crate::docblock::{Name, Tag, TagKind, TypeSyntax, tags};
use crate::documented::{DocScope, LocalNames};
use crate::framework::{facts, passed, schema, views};
use crate::hint::{hint_type, parameter_type, with_default};
use crate::names::{NameScope, text, variable_name, written};
use crate::parse::{Syntax, TextRange};
use crate::types::Type;

/// ファイルの宣言を集める。
#[must_use]
pub fn summarize(program: &Program) -> FileSummary {
    summarize_with(program, &Strings::default())
}

/// [`summarize`] と同じ。同じ `strings` を使う要約の間で、文字列を共有する。
pub(crate) fn summarize_with(program: &Program, strings: &Strings) -> FileSummary {
    let mut collector = Collector {
        source: program.source_text,
        trivia: program.trivia.as_slice(),
        summary: FileSummary {
            words: Words::of(program),
            ..FileSummary::default()
        },
    };
    collector.statements(program.statements.as_slice(), &mut Arc::default());
    let mut summary = collector.summary;
    // API リソースの名前空間。ほとんどのファイルにはないので、先に調べて木をたどる手間を省く。
    if summary.words.contains("Resources") {
        let passed = passed::collect(program);
        if !passed.is_empty() {
            summary.framework.get_or_insert_default().passed = passed;
        }
    }
    let may_render = Syntax::written(program).is_blade()
        || ["view", "markdown", "loadView"]
            .iter()
            .any(|word| summary.words.contains(word));
    if may_render && let Some(renderer) = views::collect(program) {
        summary.framework.get_or_insert_default().renderer = Some(renderer);
    }
    summary.compact(strings);
    summary
}

/// 無名クラスの宣言。索引には入れない。`names` は、その場所で通じる名前。
pub(crate) fn anonymous_class(
    program: &Program,
    syntax: &AnonymousClass,
    names: &NameScope,
) -> Class {
    let collector = Collector {
        source: program.source_text,
        trivia: program.trivia.as_slice(),
        summary: FileSummary::default(),
    };
    let name = LocalIdentifier {
        span: syntax.class.span,
        value: b"class@anonymous",
    };
    let names = Arc::new(names.clone());
    let members = syntax.members.as_slice();
    let mut class = collector.class(ClassKind::Class, &name, members, None, &names);
    class.parents = resolve(syntax.extends.iter().flat_map(|e| e.types.iter()), &names);
    class.interfaces = resolve(
        syntax.implements.iter().flat_map(|i| i.types.iter()),
        &names,
    );
    class
}

struct Collector<'a> {
    /// 定数の値を写すためのソース。
    source: &'a [u8],
    trivia: &'a [Trivia<'a>],
    summary: FileSummary,
}

/// `@phpstan-return` などの詳しいものを先にした、docblock のタグ。
fn by_priority(text: &str) -> impl Iterator<Item = Tag<'_>> {
    let (specific, general): (Vec<_>, Vec<_>) = tags(text).partition(|tag| tag.is_specific);
    specific.into_iter().chain(general)
}

/// 宣言の前の docblock。
struct Docblock<'a> {
    text: Cow<'a, str>,
    start: u32,
}

impl Docblock<'_> {
    fn range(&self, name: Name) -> TextRange {
        let offset = |position: usize| self.start + u32::try_from(position).unwrap_or(u32::MAX);
        TextRange {
            start: offset(name.start),
            end: offset(name.start + name.text.len()),
        }
    }

    /// 変数 `name` の `@var`。名前を書かなければ、すぐ後ろの宣言のもの。
    fn variable(&self, name: &str, scope: DocScope) -> Type {
        let found = by_priority(&self.text).find_map(|tag| match tag.kind {
            TagKind::Var(var) if var.name.is_none_or(|written| written == name) => var.r#type,
            _ => None,
        });
        known(found.as_ref(), scope)
    }

    /// `@deprecated` があるか。
    fn deprecates(&self) -> bool {
        // ほとんどの docblock にはないので、タグを読む手間を省く。
        self.text.contains("deprecated")
            && tags(&self.text).any(|tag| tag.kind == TagKind::Deprecated)
    }
}

impl<'a> Collector<'a> {
    fn docblock(&self, node: &impl HasSpan) -> Option<Docblock<'a>> {
        let docblock = get_docblock_before_position(self.trivia, node.span().start.offset)?;
        Some(Docblock {
            text: String::from_utf8_lossy(docblock.value),
            start: docblock.span.start.offset,
        })
    }

    // `names` は、定数の値と共有する。
    fn statements(&mut self, statements: &[Statement], names: &mut Arc<NameScope>) {
        for statement in statements {
            self.declaration(statement, names);
        }
    }

    fn declaration(&mut self, statement: &Statement, names: &mut Arc<NameScope>) {
        let (kind, name, members) = match statement {
            Statement::Namespace(namespace) => {
                let body = crate::names::namespace_body(namespace);
                return self.statements(body, &mut NameScope::of(namespace).into());
            }
            Statement::Use(r#use) => return Arc::make_mut(names).import(r#use),
            // `if (! function_exists(...)) { ... }` の中の宣言も集める。
            Statement::Block(block) => return self.statements(block.statements.as_slice(), names),
            Statement::If(r#if) => {
                let before = self.summary.constants.len();
                self.conditional(&r#if.body, names);
                for constant in &mut self.summary.constants[before..] {
                    constant.conditional = true;
                }
                return;
            }
            Statement::Constant(constant) => {
                let docblock = self.docblock(constant);
                let deprecated = is_deprecated(docblock.as_ref(), &constant.attribute_lists, names);
                for item in &constant.items {
                    let name = names.qualify(&text(item.name.value));
                    let constant = Constant {
                        deprecated,
                        ..self.constant(name, TextRange::of(&item.name), item.value, names)
                    };
                    self.summary.constants.push(constant);
                }
                return;
            }
            Statement::Expression(statement) => {
                if let Expression::Call(Call::Function(call)) = statement.expression
                    && let Some(mut constant) = self.define(call, names)
                {
                    let docblock = self.docblock(statement);
                    constant.deprecated = docblock.is_some_and(|d| d.deprecates());
                    self.summary.constants.push(constant);
                }
                return;
            }
            // 設定のファイル。
            Statement::Return(r#return) => {
                let facts = r#return.value.map(|value| facts::of_returned(value, names));
                self.summary.framework = facts.flatten();
                // `return new class extends Migration { ... };`
                if let Some(Expression::AnonymousClass(class)) = r#return.value {
                    let parents = class.extends.iter().flat_map(|e| e.types.iter());
                    self.migration(&resolve(parents, names), class.members.as_slice(), names);
                }
                return;
            }
            Statement::Function(function) => {
                let mut declared = self.function(
                    function,
                    &function.name,
                    function.return_type_hint.as_ref(),
                    &function.parameter_list,
                    names,
                    &[],
                );
                declared.deprecated |= has_deprecated(&function.attribute_lists, names);
                declared.name = names.qualify(&declared.name).into();
                self.summary.functions.push(declared);
                return;
            }
            Statement::Class(class) => (ClassKind::Class, &class.name, &class.members),
            Statement::Interface(class) => (ClassKind::Interface, &class.name, &class.members),
            Statement::Trait(class) => (ClassKind::Trait, &class.name, &class.members),
            Statement::Enum(class) => (ClassKind::Enum, &class.name, &class.members),
            _ => return,
        };
        let docblock = self.docblock(statement);
        let mut class = self.class(kind, name, members.as_slice(), docblock.as_ref(), names);
        match statement {
            Statement::Class(syntax) => {
                class.r#abstract = syntax.modifiers.iter().any(Modifier::is_abstract);
                class.r#final = syntax.modifiers.iter().any(Modifier::is_final);
                class.attribute = attribute_targets(&syntax.attribute_lists, names);
                if syntax.modifiers.iter().any(Modifier::is_readonly) {
                    class.properties.iter_mut().for_each(|p| p.readonly = true);
                }
                class.parents = resolve(syntax.extends.iter().flat_map(|e| e.types.iter()), names);
                class.interfaces =
                    resolve(syntax.implements.iter().flat_map(|i| i.types.iter()), names);
            }
            Statement::Interface(syntax) => {
                class.parents = resolve(syntax.extends.iter().flat_map(|e| e.types.iter()), names);
            }
            Statement::Enum(syntax) => {
                class.interfaces =
                    resolve(syntax.implements.iter().flat_map(|i| i.types.iter()), names);
                // 列挙型の決まったメソッドは、PHP のインターフェースが宣言している。
                let implicit = if syntax.backing_type_hint.is_some() {
                    "BackedEnum"
                } else {
                    "UnitEnum"
                };
                class.interfaces.push(implicit.into());
                let backing = syntax.backing_type_hint.as_ref();
                class.backing = backing.map(|backing| hint_type(&backing.hint, names));
            }
            _ => {}
        }
        let attributes = match statement {
            Statement::Class(syntax) => syntax.attribute_lists.as_slice(),
            _ => &[],
        };
        let marks = match statement {
            Statement::Class(syntax) => &syntax.attribute_lists,
            Statement::Interface(syntax) => &syntax.attribute_lists,
            Statement::Trait(syntax) => &syntax.attribute_lists,
            Statement::Enum(syntax) => &syntax.attribute_lists,
            _ => return,
        };
        class.deprecated = is_deprecated(docblock.as_ref(), marks, names);
        let members = members.as_slice();
        self.migration(&class.parents, members, names);
        class.framework = facts::of_class(&class.name, &class.parents, attributes, members, names);
        self.summary.classes.push(class);
    }

    fn migration(&mut self, parents: &[Arc<str>], members: &[ClassLikeMember], names: &NameScope) {
        if let Some(operations) = schema::of_migration(parents, members, names) {
            self.summary.framework.get_or_insert_default().migration = Some(operations);
        }
    }

    fn conditional(&mut self, body: &IfBody, names: &mut Arc<NameScope>) {
        match body {
            IfBody::Statement(body) => {
                self.declaration(body.statement, names);
                for clause in &body.else_if_clauses {
                    self.declaration(clause.statement, names);
                }
                if let Some(clause) = &body.else_clause {
                    self.declaration(clause.statement, names);
                }
            }
            IfBody::ColonDelimited(body) => {
                self.statements(body.statements.as_slice(), names);
                for clause in &body.else_if_clauses {
                    self.statements(clause.statements.as_slice(), names);
                }
                if let Some(clause) = &body.else_clause {
                    self.statements(clause.statements.as_slice(), names);
                }
            }
        }
    }

    fn constant(
        &self,
        name: String,
        range: TextRange,
        value: &Expression,
        names: &Arc<NameScope>,
    ) -> Constant {
        let written = TextRange::of(value);
        let source = &self.source[written.start as usize..written.end as usize];
        Constant {
            name: name.into(),
            range,
            r#type: Type::Missing,
            value: Some(ConstantValue {
                source: source.into(),
                names: names.clone(),
            }),
            conditional: false,
            private: false,
            protected: false,
            deprecated: false,
        }
    }

    /// `define('NAME', 値)` の定数。
    fn define(&self, call: &FunctionCall, names: &Arc<NameScope>) -> Option<Constant> {
        let (name, range, value) = defined(call)?;
        Some(self.constant(name, range, value, names))
    }

    /// 関数かメソッド。`local` は、外側のクラスの docblock で通じる名前。
    fn function(
        &self,
        node: &impl HasSpan,
        name: &LocalIdentifier,
        hint: Option<&FunctionLikeReturnTypeHint>,
        parameters: &FunctionLikeParameterList,
        names: &NameScope,
        local: &[(Arc<str>, Type)],
    ) -> Function {
        let mut function = Function {
            name: text(name.value).into(),
            range: TextRange::of(name),
            parameters: declared_parameters(parameters, names),
            returned: declared_type(hint.map(|hint| &hint.hint), names),
            enforced: true,
            documented: None,
            private: false,
            protected: false,
            r#static: false,
            r#abstract: false,
            deprecated: false,
        };
        let hinted = checked(&function);
        enforce(&mut function, &hinted);
        let Some(docblock) = self.docblock(node) else {
            return function;
        };
        let mut docs = FunctionDocs {
            templates: templates(&docblock.text, names, local),
            ..FunctionDocs::default()
        };
        let mut inner = LocalNames::new();
        if !docs.templates.is_empty() {
            inner.extend(local.iter().cloned());
            inner.extend(local_names(&docs.templates));
        }
        let scope = DocScope {
            names,
            local: if inner.is_empty() { local } else { &inner },
        };
        let mut has_return = false;
        for tag in by_priority(&docblock.text) {
            match tag.kind {
                TagKind::Deprecated => function.deprecated = true,
                TagKind::Return(r#type) if !has_return => {
                    has_return = true;
                    let documented = known(r#type.as_ref(), scope);
                    if documented.is_open() {
                        let declared = std::mem::replace(&mut function.returned, documented);
                        docs.declared = declared.is_defined().then_some(declared);
                        docs.returns = true;
                    } else if let Some((returned, declared)) =
                        declared_narrow(&function.returned, &documented)
                    {
                        function.returned = returned;
                        docs.declared = declared;
                        docs.returns = true;
                    }
                }
                TagKind::Param(param) => {
                    let Some(name) = param.name else { continue };
                    let mut declared = function.parameters.iter_mut().zip(&parameters.parameters);
                    let Some((parameter, syntax)) =
                        declared.find(|(p, _)| *p.name == *name && !p.documented)
                    else {
                        continue;
                    };
                    let documented = known(param.r#type.as_ref(), scope);
                    if documented.is_open() {
                        // 既定値の null は、使う場所で決まった後に加える。
                        let declared = std::mem::replace(&mut parameter.r#type, documented);
                        parameter.declared = kept(declared);
                        parameter.documented = true;
                    } else if let Some((r#type, declared)) =
                        declared_narrow(&parameter.r#type, &documented)
                    {
                        parameter.r#type = with_default(r#type, syntax);
                        parameter.declared = declared.map(Box::new);
                        parameter.documented = true;
                    }
                }
                TagKind::Assert {
                    when,
                    negated,
                    equality,
                    r#type: Some(r#type),
                    name: Some(name),
                } => docs.asserts.push(Assert {
                    target: name.into(),
                    when,
                    exact: is_exact(&r#type, scope),
                    r#type: scope.known(&r#type),
                    negated,
                    equality,
                }),
                _ => {}
            }
        }
        if docs != FunctionDocs::default() {
            docs.templates.shrink_to_fit();
            docs.asserts.shrink_to_fit();
            function.documented = Some(Box::new(docs));
        }
        enforce(&mut function, &hinted);
        function
    }

    fn class(
        &self,
        kind: ClassKind,
        name: &LocalIdentifier,
        members: &[ClassLikeMember],
        docblock: Option<&Docblock>,
        names: &Arc<NameScope>,
    ) -> Class {
        let mut class = Class {
            name: names.qualify(&text(name.value)).into(),
            kind,
            range: TextRange::of(name),
            parents: Vec::new(),
            interfaces: Vec::new(),
            traits: Vec::new(),
            excluded: Vec::new(),
            aliases: Vec::new(),
            backing: None,
            methods: Vec::new(),
            properties: Vec::new(),
            constants: Vec::new(),
            documented: None,
            r#abstract: false,
            r#final: false,
            deprecated: false,
            attribute: None,
            framework: None,
        };
        let mut docs = docblock.map_or_else(ClassDocs::default, |d| class_docs(d, names));
        let local = docs.local_names();
        let scope = DocScope {
            names,
            local: &local,
        };
        for member in members {
            match member {
                ClassLikeMember::TraitUse(r#use) => {
                    class
                        .traits
                        .extend(resolve(r#use.trait_names.iter(), names));
                    adaptations(r#use, &mut class, names);
                    if let Some(docblock) = self.docblock(r#use) {
                        ancestors(&docblock, scope, &mut docs);
                    }
                }
                ClassLikeMember::Constant(constant) => {
                    let declared = declared_type(constant.hint.as_ref(), names);
                    let docblock = self.docblock(constant);
                    let deprecated =
                        is_deprecated(docblock.as_ref(), &constant.attribute_lists, names);
                    class.constants.extend(constant.items.iter().map(|item| {
                        Constant {
                            // 値はクラスごとに 1 つなので、型引数では決まらない。
                            r#type: variable_type(&declared, docblock.as_ref(), "", scope)
                                .0
                                .replaced(&|_| Some(Type::Missing)),
                            private: constant.modifiers.iter().any(Modifier::is_private),
                            protected: constant.modifiers.iter().any(Modifier::is_protected),
                            deprecated,
                            ..self.constant(
                                text(item.name.value),
                                TextRange::of(&item.name),
                                item.value,
                                names,
                            )
                        }
                    }));
                }
                ClassLikeMember::EnumCase(case) => {
                    let docblock = self.docblock(case);
                    let deprecated = is_deprecated(docblock.as_ref(), &case.attribute_lists, names);
                    let name = match &case.item {
                        EnumCaseItem::Unit(item) => &item.name,
                        EnumCaseItem::Backed(item) => &item.name,
                    };
                    let case: Arc<str> = text(name.value).into();
                    class.constants.push(Constant {
                        name: case.clone(),
                        range: TextRange::of(name),
                        r#type: Type::EnumCase {
                            class: class.name.clone(),
                            case,
                        },
                        value: None,
                        conditional: false,
                        private: false,
                        protected: false,
                        deprecated,
                    });
                }
                ClassLikeMember::Property(property) => {
                    let (attributes, modifiers, hint, items, hooked) = match property {
                        PropertySyntax::Plain(property) => (
                            &property.attribute_lists,
                            &property.modifiers,
                            &property.hint,
                            property.items.as_slice(),
                            false,
                        ),
                        PropertySyntax::Hooked(property) => (
                            &property.attribute_lists,
                            &property.modifiers,
                            &property.hint,
                            std::slice::from_ref(&property.item),
                            true,
                        ),
                    };
                    let private = modifiers.iter().any(Modifier::is_private);
                    let protected = modifiers.iter().any(Modifier::is_protected);
                    let r#static = modifiers.iter().any(Modifier::is_static);
                    let readonly = modifiers.iter().any(Modifier::is_readonly);
                    let declared = declared_type(hint.as_ref(), names);
                    let docblock = self.docblock(property);
                    let deprecated = is_deprecated(docblock.as_ref(), attributes, names);
                    class.properties.extend(items.iter().map(|item| {
                        let variable = match item {
                            PropertyItem::Abstract(item) => &item.variable,
                            PropertyItem::Concrete(item) => &item.variable,
                        };
                        let name = variable_name(variable);
                        let hinted = declared.checked();
                        let (r#type, declared) =
                            variable_type(&declared, docblock.as_ref(), &name, scope);
                        let mut property = Property {
                            r#type,
                            declared,
                            enforced: true,
                            name: name.into(),
                            range: TextRange::of(variable),
                            hooked,
                            private,
                            protected,
                            r#static,
                            readonly,
                            deprecated,
                        };
                        property.enforced = is_same(property.checked(), hinted.as_ref());
                        property
                    }));
                }
                ClassLikeMember::Method(method) => {
                    let mut function = self.function(
                        method,
                        &method.name,
                        method.return_type_hint.as_ref(),
                        &method.parameter_list,
                        names,
                        &local,
                    );
                    function.private = method.modifiers.iter().any(Modifier::is_private);
                    function.protected = method.modifiers.iter().any(Modifier::is_protected);
                    function.r#static = method.modifiers.iter().any(Modifier::is_static);
                    function.r#abstract = matches!(method.body, MethodBody::Abstract(_));
                    function.deprecated |= has_deprecated(&method.attribute_lists, names);
                    self.promoted(method, &function, scope, &mut class.properties);
                    class.methods.push(function);
                }
            }
        }
        declare_documented(&mut class, &mut docs);
        if docs != ClassDocs::default() {
            class.documented = Some(Box::new(docs));
        }
        class
    }

    /// コンストラクターの引数で宣言したプロパティ。
    fn promoted(
        &self,
        method: &Method,
        declared: &Function,
        scope: DocScope,
        properties: &mut Vec<Property>,
    ) {
        let parameters = method.parameter_list.parameters.iter();
        let parameters = parameters.zip(&declared.parameters);
        for (parameter, declared) in
            parameters.filter(|(p, _)| !p.modifiers.is_empty() || p.hooks.is_some())
        {
            let docblock = self.docblock(parameter);
            let hint = declared.declared.as_deref().unwrap_or(&declared.r#type);
            let (r#type, hint) = match variable_type(hint, docblock.as_ref(), &declared.name, scope)
            {
                (r#type, None) if r#type == *hint => {
                    let mut r#type = declared.r#type.clone();
                    if r#type.is_open() && declared.default.as_deref() == Some(&Type::Null) {
                        r#type = Type::union([Type::Null, r#type]).reduce();
                    }
                    (r#type, declared.declared.clone())
                }
                documented => documented,
            };
            let mut property = Property {
                r#type,
                declared: hint,
                enforced: true,
                name: declared.name.clone(),
                range: TextRange::of(&parameter.variable),
                hooked: parameter.hooks.is_some(),
                private: parameter.modifiers.iter().any(Modifier::is_private),
                protected: parameter.modifiers.iter().any(Modifier::is_protected),
                r#static: false,
                readonly: parameter.modifiers.iter().any(Modifier::is_readonly),
                deprecated: docblock.is_some_and(|docblock| docblock.deprecates()),
            };
            property.enforced = is_same(property.checked(), declared.checked().as_ref());
            properties.push(property);
        }
    }
}

/// `define('NAME', 値)` の、定数の完全な名前・文字列の範囲（引用符を含む）・値。
pub(crate) fn defined<'a>(
    call: &FunctionCall<'a>,
) -> Option<(String, TextRange, &'a Expression<'a>)> {
    let Expression::Identifier(function) = call.function else {
        return None;
    };
    if !written(function).eq_ignore_ascii_case("define") {
        return None;
    }
    let mut arguments = call.argument_list.arguments.iter().map(Argument::value);
    let (name, value) = (arguments.next()?, arguments.next()?);
    let Expression::Literal(Literal::String(literal)) = name else {
        return None;
    };
    let defined = text(literal.value?);
    let defined = defined.strip_prefix('\\').unwrap_or(&defined).to_owned();
    Some((defined, TextRange::of(name), value))
}

fn visibility(modifier: &Modifier) -> Option<Visibility> {
    match modifier {
        Modifier::Public(_) => Some(Visibility::Public),
        Modifier::Protected(_) => Some(Visibility::Protected),
        Modifier::Private(_) => Some(Visibility::Private),
        _ => None,
    }
}

fn is_deprecated(
    docblock: Option<&Docblock>,
    attributes: &Sequence<AttributeList>,
    names: &NameScope,
) -> bool {
    docblock.is_some_and(Docblock::deprecates) || has_deprecated(attributes, names)
}

/// PHP の `#[Deprecated]` か、PhpStorm の同じ名前の属性が付いているか。
fn has_deprecated(attributes: &Sequence<AttributeList>, names: &NameScope) -> bool {
    let mut attributes = attributes.iter().flat_map(|list| &list.attributes);
    attributes.any(|attribute| {
        let last = attribute.name.last_segment();
        last.eq_ignore_ascii_case(b"Deprecated")
            && ["Deprecated", "JetBrains\\PhpStorm\\Deprecated"]
                .iter()
                .any(|name| names.class(&attribute.name).eq_ignore_ascii_case(name))
    })
}

/// `#[Attribute(...)]` の、付けられる相手。書かれていないか、読めない式なら、すべて。
fn attribute_targets(lists: &Sequence<AttributeList>, names: &NameScope) -> Option<u8> {
    let mut attributes = lists.iter().flat_map(|list| &list.attributes);
    let attribute = attributes.find(|attribute| {
        names
            .class(&attribute.name)
            .eq_ignore_ascii_case("Attribute")
    })?;
    let arguments = attribute.argument_list.as_ref();
    let flags = arguments.and_then(|list| match list.arguments.first()? {
        PartialArgument::Positional(argument) => Some(argument.value),
        PartialArgument::Named(argument) => Some(argument.value),
        _ => None,
    });
    Some(flags.map_or(attribute_target::ALL, targets))
}

fn targets(flags: &Expression) -> u8 {
    match flags {
        Expression::Parenthesized(inner) => targets(inner.expression),
        Expression::Binary(binary) if matches!(binary.operator, BinaryOperator::BitwiseOr(_)) => {
            targets(binary.lhs) | targets(binary.rhs)
        }
        Expression::Access(Access::ClassConstant(access)) => match &access.constant {
            ClassLikeConstantSelector::Identifier(name) => match name.value {
                b"TARGET_CLASS" => attribute_target::CLASS,
                b"TARGET_FUNCTION" => attribute_target::FUNCTION,
                b"TARGET_METHOD" => attribute_target::METHOD,
                b"TARGET_PROPERTY" => attribute_target::PROPERTY,
                b"TARGET_CLASS_CONSTANT" => attribute_target::CLASS_CONSTANT,
                b"TARGET_PARAMETER" => attribute_target::PARAMETER,
                b"TARGET_CONSTANT" => attribute_target::CONSTANT,
                b"IS_REPEATABLE" => 0,
                _ => attribute_target::ALL,
            },
            _ => attribute_target::ALL,
        },
        _ => attribute_target::ALL,
    }
}

fn resolve<'a>(
    identifiers: impl Iterator<Item = &'a Identifier<'a>>,
    names: &NameScope,
) -> Vec<Arc<str>> {
    identifiers.map(|name| names.class(name).into()).collect()
}

fn declared_parameters(list: &FunctionLikeParameterList, names: &NameScope) -> Vec<Parameter> {
    let parameters = list.parameters.iter();
    parameters
        .map(|parameter| Parameter {
            name: variable_name(&parameter.variable).into(),
            r#type: parameter_type(parameter, names),
            documented: false,
            declared: None,
            default: parameter
                .default_value
                .as_ref()
                .map(|default| Box::new(literal_type(default.value))),
            enforced: true,
            by_reference: parameter.is_reference(),
            variadic: parameter.is_variadic(),
        })
        .collect()
}

/// トレイトの `insteadof` と `as`。
fn adaptations(r#use: &TraitUse, class: &mut Class, names: &NameScope) {
    let TraitUseSpecification::Concrete(specification) = &r#use.specification else {
        return;
    };
    for adaptation in &specification.adaptations {
        match adaptation {
            TraitUseAdaptation::Precedence(rule) => {
                let method: Arc<str> = text(rule.method_reference.method_name.value).into();
                class.excluded.extend(
                    rule.trait_names
                        .iter()
                        .map(|name| (names.class(name).into(), method.clone())),
                );
            }
            TraitUseAdaptation::Alias(rule) => {
                // 名前のないものは、見える範囲だけを変える。
                let Some(alias) = &rule.alias else {
                    continue;
                };
                let (r#trait, method) = match &rule.method_reference {
                    TraitUseMethodReference::Identifier(method) => (None, method),
                    TraitUseMethodReference::Absolute(method) => (
                        Some(names.class(&method.trait_name).into()),
                        &method.method_name,
                    ),
                };
                class.aliases.push(TraitAlias {
                    r#trait,
                    method: text(method.value).into(),
                    alias: text(alias.value).into(),
                    visibility: rule.modifier.as_ref().and_then(visibility),
                });
            }
        }
    }
}

fn declared_type(hint: Option<&Hint>, names: &NameScope) -> Type {
    hint.map_or(Type::Missing, |hint| hint_type(hint, names))
}

fn known(syntax: Option<&TypeSyntax>, scope: DocScope) -> Type {
    syntax.map_or(Type::Missing, |syntax| scope.known(syntax))
}

/// 書かれた型が、[`Type`] でも同じ範囲の値を表すか。
fn is_exact(syntax: &TypeSyntax, scope: DocScope) -> bool {
    match syntax {
        TypeSyntax::Name(name) => {
            let is_local = scope.local.iter().any(|(local, _)| **local == **name);
            // `non-empty-string` などは、広い型にしている。
            !is_local && !name.contains('-') && !["list", "numeric"].contains(name)
        }
        TypeSyntax::String(_) | TypeSyntax::Integer(_) => true,
        TypeSyntax::Nullable(inner) | TypeSyntax::Parenthesized(inner) => is_exact(inner, scope),
        TypeSyntax::Union(types) => types.iter().all(|t| is_exact(t, scope)),
        _ => false,
    }
}

/// 同じ宣言に書かれた型と docblock から選ぶ。
///
/// 継承は分からないので、名前の違うクラスどうしなら docblock を採り、索引で選び直すための型宣言の型を添える。
fn declared_narrow(declared: &Type, documented: &Type) -> Option<(Type, Option<Type>)> {
    let narrowed = narrow(declared, documented, &|_, _| true)?;
    let same = narrow(declared, documented, &|_, _| false);
    let is_settled = same.as_ref() == Some(&narrowed);
    Some((narrowed, (!is_settled).then(|| declared.clone())))
}

/// 引数と戻り値の、PHP が確かめる型。
fn checked(function: &Function) -> (Vec<Option<Type>>, Option<Type>) {
    let parameters = function.parameters.iter().map(Parameter::checked);
    (parameters.collect(), function.checked())
}

/// docblock で詳しくした後の型から、型宣言の型 `hinted` が分かるかを決める。
fn enforce(function: &mut Function, hinted: &(Vec<Option<Type>>, Option<Type>)) {
    for (parameter, hinted) in function.parameters.iter_mut().zip(&hinted.0) {
        parameter.enforced = is_same(parameter.checked(), hinted.as_ref());
    }
    function.enforced = is_same(function.checked(), hinted.1.as_ref());
}

/// どちらも分かっていて、順を除いて同じ型か。
fn is_same(left: Option<Type>, right: Option<&Type>) -> bool {
    match (left, right) {
        (Some(Type::Union(left)), Some(Type::Union(right))) => {
            left.len() == right.len() && left.iter().all(|t| right.contains(t))
        }
        (Some(left), Some(right)) => left == *right,
        _ => false,
    }
}

/// 使う場所で決まる型の代わりに使うための、型宣言の型。
fn kept(declared: Type) -> Option<Box<Type>> {
    declared.is_defined().then(|| Box::new(declared))
}

/// プロパティか定数の型と、[`Property::declared`]。
fn variable_type(
    declared: &Type,
    docblock: Option<&Docblock>,
    name: &str,
    scope: DocScope,
) -> (Type, Option<Box<Type>>) {
    let documented = docblock.map_or(Type::Missing, |docblock| docblock.variable(name, scope));
    if documented.is_open() {
        return (documented, kept(declared.clone()));
    }
    match declared_narrow(declared, &documented) {
        Some((narrowed, declared)) => (narrowed, declared.map(Box::new)),
        None => (declared.clone(), None),
    }
}

/// 既定値の型。
fn literal_type(value: &Expression) -> Type {
    match value {
        Expression::Literal(literal) => match literal {
            Literal::Null(_) => Type::Null,
            Literal::True(_) => Type::BoolLiteral(true),
            Literal::False(_) => Type::BoolLiteral(false),
            Literal::String(literal) => literal
                .value
                .map_or(Type::String, |value| Type::string(&text(value))),
            Literal::Integer(literal) => {
                let value = literal.value.and_then(|value| i64::try_from(value).ok());
                value.map_or(Type::Missing, Type::int)
            }
            Literal::Float(_) => Type::Float,
        },
        Expression::Array(array) if array.elements.is_empty() => Type::ArrayLiteral([].into()),
        _ => Type::Missing,
    }
}

fn templates(text: &str, names: &NameScope, outer: &[(Arc<str>, Type)]) -> Vec<Template> {
    // ほとんどの docblock にはないので、タグを読む手間を省く。
    if !text.contains("template") {
        return Vec::new();
    }
    let mut templates = Vec::new();
    let mut bounds = Vec::new();
    for tag in tags(text) {
        if let TagKind::Template {
            name: Some(name),
            bound,
        } = tag.kind
        {
            templates.push(Template {
                name: name.into(),
                bound: Type::Missing,
            });
            bounds.push(bound);
        }
    }
    if bounds.iter().any(Option::is_some) {
        // 上限には、ほかの型引数も書ける。
        let mut local = outer.to_vec();
        local.extend(local_names(&templates));
        let scope = DocScope {
            names,
            local: &local,
        };
        for (template, bound) in templates.iter_mut().zip(bounds) {
            if let Some(bound) = bound {
                template.bound = scope.written(&bound);
            }
        }
    }
    templates
}

fn class_docs(docblock: &Docblock, names: &NameScope) -> ClassDocs {
    let mut docs = ClassDocs {
        templates: templates(&docblock.text, names, &[]),
        ..ClassDocs::default()
    };
    let mut aliases = Vec::new();
    for tag in tags(&docblock.text) {
        match tag.kind {
            TagKind::TypeAlias {
                name: Some(name),
                r#type,
            } => {
                docs.aliases.push((name.into(), Type::Missing));
                aliases.push(r#type);
            }
            TagKind::ImportType {
                imported: Some(imported),
                class: Some(class),
                name: Some(name),
            } => {
                let alias = Type::Alias {
                    class: names.documented_class(class).into(),
                    name: imported.into(),
                };
                docs.aliases.push((name.into(), alias));
                aliases.push(None);
            }
            _ => {}
        }
    }
    // 前の別名は、後の別名の中で使える。
    for (position, alias) in aliases.iter().enumerate() {
        if let Some(alias) = alias {
            let local = docs.local_names();
            let scope = DocScope {
                names,
                local: &local,
            };
            docs.aliases[position].1 = scope.written(alias);
        }
    }
    let local = docs.local_names();
    let scope = DocScope {
        names,
        local: &local,
    };
    ancestors(docblock, scope, &mut docs);
    for tag in by_priority(&docblock.text) {
        match tag.kind {
            TagKind::Mixin(Some(mixin)) => docs.mixins.push(scope.written(&mixin)),
            TagKind::Method {
                returned,
                name: Some(name),
                is_static,
                ..
            } => docs.methods.push(Function {
                name: name.text.into(),
                range: docblock.range(name),
                // `@method` は数万件あることがあるので、引数は見せるときに読む。
                parameters: Vec::new(),
                returned: known(returned.as_ref(), scope),
                enforced: false,
                documented: None,
                private: false,
                protected: false,
                r#static: is_static,
                r#abstract: false,
                deprecated: false,
            }),
            TagKind::Property {
                r#type,
                name: Some(name),
            } => docs.properties.push(Property {
                name: name.text.into(),
                range: docblock.range(name),
                r#type: known(r#type.as_ref(), scope),
                declared: None,
                enforced: false,
                // 読み書きは `__get` と `__set` を通る。
                hooked: true,
                private: false,
                protected: false,
                r#static: false,
                readonly: false,
                deprecated: false,
            }),
            _ => {}
        }
    }
    docs
}

fn ancestors(docblock: &Docblock, scope: DocScope, docs: &mut ClassDocs) {
    for tag in tags(&docblock.text) {
        match tag.kind {
            TagKind::Extends(Some(r#type)) | TagKind::Use(Some(r#type)) => {
                docs.ancestors.push(scope.written(&r#type));
            }
            TagKind::Implements(types) => {
                docs.ancestors
                    .extend(types.iter().map(|r#type| scope.written(r#type)));
            }
            _ => {}
        }
    }
}

/// `@method` と `@property` のうち、同じクラスに実際の宣言があるものは、型だけを使う。
fn declare_documented(class: &mut Class, docs: &mut ClassDocs) {
    docs.methods.retain_mut(|documented| {
        let declared = class
            .methods
            .iter_mut()
            .find(|m| m.name.eq_ignore_ascii_case(&documented.name));
        let Some(declared) = declared else {
            return true;
        };
        let hinted = declared.checked();
        if documented.returned.is_open() {
            let documented = std::mem::take(&mut documented.returned);
            let hint = std::mem::replace(&mut declared.returned, documented);
            let docs = declared.documented.get_or_insert_default();
            docs.declared = hint.is_defined().then_some(hint);
            docs.returns = true;
        } else if let Some((returned, hint)) =
            declared_narrow(&declared.returned, &documented.returned)
        {
            declared.returned = returned;
            let docs = declared.documented.get_or_insert_default();
            docs.declared = docs.declared.take().or(hint);
            docs.returns = true;
        }
        declared.enforced = is_same(declared.checked(), hinted.as_ref());
        false
    });
    docs.properties.retain_mut(|documented| {
        let declared = class
            .properties
            .iter_mut()
            .find(|p| p.name == documented.name);
        let Some(declared) = declared else {
            return true;
        };
        let hinted = declared.checked();
        if documented.r#type.is_open() {
            let documented = std::mem::take(&mut documented.r#type);
            declared.declared = kept(std::mem::replace(&mut declared.r#type, documented));
        } else if let Some((r#type, hint)) = declared_narrow(&declared.r#type, &documented.r#type) {
            declared.r#type = r#type;
            declared.declared = declared.declared.take().or(hint.map(Box::new));
        }
        declared.enforced = is_same(declared.checked(), hinted.as_ref());
        false
    });
}
