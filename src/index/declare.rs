//! 構文木と docblock から宣言を集める。

use std::borrow::Cow;
use std::sync::Arc;

use mago_span::HasSpan;
use mago_syntax::comments::docblock::get_docblock_before_position;
use mago_syntax::cst::{
    ClassLikeMember, EnumCaseItem, FunctionLikeParameterList, FunctionLikeReturnTypeHint, Hint,
    Identifier, IfBody, LocalIdentifier, Method, Program, Property as PropertySyntax, PropertyItem,
    Statement, Trivia,
};

use super::narrow::narrow;
use super::{
    Class, ClassDocs, ClassKind, Constant, FileSummary, Function, FunctionDocs, Property, Template,
    local_names,
};
use crate::docblock::{Name, Tag, TagKind, TypeSyntax, tags};
use crate::documented::{DocScope, LocalNames};
use crate::hint::hint_type;
use crate::names::{NameScope, text, variable_name};
use crate::parse::TextRange;
use crate::types::Type;

/// ファイルの宣言を集める。
#[must_use]
pub fn summarize(program: &Program) -> FileSummary {
    let mut collector = Collector {
        trivia: program.trivia.as_slice(),
        summary: FileSummary::default(),
    };
    collector.statements(program.statements.as_slice(), &mut NameScope::default());
    collector.summary
}

struct Collector<'a> {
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
}

impl<'a> Collector<'a> {
    fn docblock(&self, node: &impl HasSpan) -> Option<Docblock<'a>> {
        let docblock = get_docblock_before_position(self.trivia, node.span().start.offset)?;
        Some(Docblock {
            text: String::from_utf8_lossy(docblock.value),
            start: docblock.span.start.offset,
        })
    }

    fn statements(&mut self, statements: &[Statement], names: &mut NameScope) {
        for statement in statements {
            self.declaration(statement, names);
        }
    }

    fn declaration(&mut self, statement: &Statement, names: &mut NameScope) {
        let (kind, name, members) = match statement {
            Statement::Namespace(namespace) => {
                let body = crate::names::namespace_body(namespace);
                return self.statements(body, &mut NameScope::of(namespace));
            }
            Statement::Use(r#use) => return names.import(r#use),
            // `if (! function_exists(...)) { ... }` の中の宣言も集める。
            Statement::Block(block) => return self.statements(block.statements.as_slice(), names),
            Statement::If(r#if) => {
                if let IfBody::Statement(body) = &r#if.body {
                    self.declaration(body.statement, names);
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
            }
            _ => {}
        }
        self.summary.classes.push(class);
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
            returned: declared_type(hint.map(|hint| &hint.hint), names),
            documented: None,
        };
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
                TagKind::Return(r#type) if !has_return => {
                    has_return = true;
                    let documented = known(r#type.as_ref(), scope);
                    if let Some(returned) = declared_narrow(&function.returned, &documented) {
                        let same = narrow(&function.returned, &documented, &|_, _| false);
                        let declared = std::mem::replace(&mut function.returned, returned);
                        if same.as_ref() != Some(&function.returned) {
                            docs.declared = Some(declared);
                        }
                        docs.returns = true;
                    }
                }
                TagKind::Param(param) => {
                    let Some(name) = param.name else { continue };
                    let syntax = parameters
                        .parameters
                        .iter()
                        .find(|p| p.variable.name.strip_prefix(b"$") == Some(name.as_bytes()));
                    let declared =
                        declared_type(syntax.and_then(|syntax| syntax.hint.as_ref()), names);
                    let documented = known(param.r#type.as_ref(), scope);
                    if let Some(r#type) = declared_narrow(&declared, &documented)
                        && !docs.parameters.iter().any(|(known, _)| **known == *name)
                    {
                        docs.parameters.push((name.into(), r#type));
                    }
                }
                _ => {}
            }
        }
        if docs != FunctionDocs::default() {
            docs.templates.shrink_to_fit();
            docs.parameters.shrink_to_fit();
            function.documented = Some(Box::new(docs));
        }
        function
    }

    fn class(
        &self,
        kind: ClassKind,
        name: &LocalIdentifier,
        members: &[ClassLikeMember],
        docblock: Option<&Docblock>,
        names: &NameScope,
    ) -> Class {
        let mut class = Class {
            name: names.qualify(&text(name.value)).into(),
            kind,
            range: TextRange::of(name),
            parents: Vec::new(),
            interfaces: Vec::new(),
            traits: Vec::new(),
            methods: Vec::new(),
            properties: Vec::new(),
            constants: Vec::new(),
            documented: None,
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
                    if let Some(docblock) = self.docblock(r#use) {
                        ancestors(&docblock, scope, &mut docs);
                    }
                }
                ClassLikeMember::Constant(constant) => {
                    let declared = declared_type(constant.hint.as_ref(), names);
                    let docblock = self.docblock(constant);
                    class
                        .constants
                        .extend(constant.items.iter().map(|item| Constant {
                            name: text(item.name.value).into(),
                            range: TextRange::of(&item.name),
                            r#type: variable_type(&declared, docblock.as_ref(), "", scope),
                        }));
                }
                ClassLikeMember::EnumCase(case) => {
                    let name = match &case.item {
                        EnumCaseItem::Unit(item) => &item.name,
                        EnumCaseItem::Backed(item) => &item.name,
                    };
                    class.constants.push(Constant {
                        name: text(name.value).into(),
                        range: TextRange::of(name),
                        r#type: Type::SelfClass,
                    });
                }
                ClassLikeMember::Property(property) => {
                    let (hint, items) = match property {
                        PropertySyntax::Plain(property) => {
                            (&property.hint, property.items.as_slice())
                        }
                        PropertySyntax::Hooked(property) => {
                            (&property.hint, std::slice::from_ref(&property.item))
                        }
                    };
                    let declared = declared_type(hint.as_ref(), names);
                    let docblock = self.docblock(property);
                    class.properties.extend(items.iter().map(|item| {
                        let variable = match item {
                            PropertyItem::Abstract(item) => &item.variable,
                            PropertyItem::Concrete(item) => &item.variable,
                        };
                        let name = variable_name(variable);
                        Property {
                            r#type: variable_type(&declared, docblock.as_ref(), &name, scope),
                            name: name.into(),
                            range: TextRange::of(variable),
                        }
                    }));
                }
                ClassLikeMember::Method(method) => {
                    let function = self.function(
                        method,
                        &method.name,
                        method.return_type_hint.as_ref(),
                        &method.parameter_list,
                        names,
                        &local,
                    );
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
        for parameter in parameters.filter(|p| !p.modifiers.is_empty() || p.hooks.is_some()) {
            let name = variable_name(&parameter.variable);
            let documented = declared.documented.iter().flat_map(|d| &d.parameters);
            let r#type = documented
                .clone()
                .find(|(documented, _)| **documented == *name)
                .map_or_else(
                    || declared_type(parameter.hint.as_ref(), scope.names),
                    |(_, r#type)| r#type.clone(),
                );
            let docblock = self.docblock(parameter);
            properties.push(Property {
                r#type: variable_type(&r#type, docblock.as_ref(), &name, scope),
                name: name.into(),
                range: TextRange::of(&parameter.variable),
            });
        }
    }
}

fn resolve<'a>(
    identifiers: impl Iterator<Item = &'a Identifier<'a>>,
    names: &NameScope,
) -> Vec<Arc<str>> {
    identifiers.map(|name| names.class(name).into()).collect()
}

fn declared_type(hint: Option<&Hint>, names: &NameScope) -> Type {
    hint.map_or(Type::Missing, |hint| hint_type(hint, names))
}

fn known(syntax: Option<&TypeSyntax>, scope: DocScope) -> Type {
    syntax.map_or(Type::Missing, |syntax| scope.known(syntax))
}

/// 同じ宣言に書かれた型と docblock から選ぶ。継承は分からないので、クラスどうしなら docblock を採る。
fn declared_narrow(declared: &Type, documented: &Type) -> Option<Type> {
    narrow(declared, documented, &|_, _| true)
}

/// プロパティか定数の型。
fn variable_type(
    declared: &Type,
    docblock: Option<&Docblock>,
    name: &str,
    scope: DocScope,
) -> Type {
    docblock
        .and_then(|docblock| declared_narrow(declared, &docblock.variable(name, scope)))
        .unwrap_or_else(|| declared.clone())
}

fn templates(text: &str, names: &NameScope, outer: &[(Arc<str>, Type)]) -> Vec<Template> {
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
        if let TagKind::TypeAlias {
            name: Some(name), ..
        }
        | TagKind::ImportType { name: Some(name) } = tag.kind
        {
            docs.aliases.push((name.into(), Type::Missing));
            aliases.push(match tag.kind {
                TagKind::TypeAlias { r#type, .. } => r#type,
                _ => None,
            });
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
                ..
            } => docs.methods.push(Function {
                name: name.text.into(),
                range: docblock.range(name),
                returned: known(returned.as_ref(), scope),
                documented: None,
            }),
            TagKind::Property {
                r#type,
                name: Some(name),
            } => docs.properties.push(Property {
                name: name.text.into(),
                range: docblock.range(name),
                r#type: known(r#type.as_ref(), scope),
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
    docs.methods.retain(|documented| {
        let declared = class
            .methods
            .iter_mut()
            .find(|m| m.name.eq_ignore_ascii_case(&documented.name));
        let Some(declared) = declared else {
            return true;
        };
        if let Some(returned) = declared_narrow(&declared.returned, &documented.returned) {
            declared.returned = returned;
            declared.documented.get_or_insert_default().returns = true;
        }
        false
    });
    docs.properties.retain(|documented| {
        let declared = class
            .properties
            .iter_mut()
            .find(|p| p.name == documented.name);
        let Some(declared) = declared else {
            return true;
        };
        if let Some(r#type) = declared_narrow(&declared.r#type, &documented.r#type) {
            declared.r#type = r#type;
        }
        false
    });
}
