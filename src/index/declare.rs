//! 構文木から宣言を集める。

use std::sync::Arc;

use mago_syntax::cst::{
    ClassLikeMember, EnumCaseItem, FunctionLikeReturnTypeHint, Hint, Identifier, IfBody,
    LocalIdentifier, Method, Modifier, Program, Property as PropertySyntax, PropertyItem,
    Statement,
};

use super::{Class, ClassKind, Constant, FileSummary, Function, Property, Words};
use crate::hint::hint_type;
use crate::names::{NameScope, text, variable_name};
use crate::parse::TextRange;
use crate::types::Type;

/// ファイルの宣言を集める。
#[must_use]
pub fn summarize(program: &Program) -> FileSummary {
    let mut summary = FileSummary {
        words: Words::of(program),
        ..FileSummary::default()
    };
    statements(
        program.statements.as_slice(),
        &mut NameScope::default(),
        &mut summary,
    );
    summary
}

fn statements(statements: &[Statement], names: &mut NameScope, summary: &mut FileSummary) {
    for statement in statements {
        declaration(statement, names, summary);
    }
}

fn declaration(statement: &Statement, names: &mut NameScope, summary: &mut FileSummary) {
    let class = match statement {
        Statement::Namespace(namespace) => {
            let body = crate::names::namespace_body(namespace);
            return statements(body, &mut NameScope::of(namespace), summary);
        }
        Statement::Use(r#use) => return names.import(r#use),
        // `if (! function_exists(...)) { ... }` の中の宣言も集める。
        Statement::Block(block) => {
            return statements(block.statements.as_slice(), names, summary);
        }
        Statement::If(r#if) => {
            if let IfBody::Statement(body) = &r#if.body {
                declaration(body.statement, names, summary);
            }
            return;
        }
        Statement::Function(function) => {
            summary.functions.push(Function {
                name: names.qualify(&text(function.name.value)).into(),
                range: TextRange::of(&function.name),
                returned: returned(function.return_type_hint.as_ref(), names),
                private: false,
            });
            return;
        }
        Statement::Class(class) => Class {
            parents: resolve(class.extends.iter().flat_map(|e| e.types.iter()), names),
            interfaces: resolve(class.implements.iter().flat_map(|i| i.types.iter()), names),
            ..self::class(
                ClassKind::Class,
                &class.name,
                class.members.as_slice(),
                names,
            )
        },
        Statement::Interface(class) => Class {
            parents: resolve(class.extends.iter().flat_map(|e| e.types.iter()), names),
            ..self::class(
                ClassKind::Interface,
                &class.name,
                class.members.as_slice(),
                names,
            )
        },
        Statement::Trait(class) => self::class(
            ClassKind::Trait,
            &class.name,
            class.members.as_slice(),
            names,
        ),
        Statement::Enum(class) => {
            let mut declared = self::class(
                ClassKind::Enum,
                &class.name,
                class.members.as_slice(),
                names,
            );
            declared.interfaces =
                resolve(class.implements.iter().flat_map(|i| i.types.iter()), names);
            // 列挙型の決まったメソッドは、PHP のインターフェースが宣言している。
            let implicit = if class.backing_type_hint.is_some() {
                "BackedEnum"
            } else {
                "UnitEnum"
            };
            declared.interfaces.push(implicit.into());
            declared
        }
        _ => return,
    };
    summary.classes.push(class);
}

fn resolve<'a>(
    identifiers: impl Iterator<Item = &'a Identifier<'a>>,
    names: &NameScope,
) -> Vec<Arc<str>> {
    identifiers.map(|name| names.class(name).into()).collect()
}

fn returned(hint: Option<&FunctionLikeReturnTypeHint>, names: &NameScope) -> Type {
    declared_type(hint.map(|hint| &hint.hint), names)
}

fn declared_type(hint: Option<&Hint>, names: &NameScope) -> Type {
    hint.map_or(Type::Missing, |hint| hint_type(hint, names))
}

fn class(
    kind: ClassKind,
    name: &LocalIdentifier,
    members: &[ClassLikeMember],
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
    };
    for member in members {
        match member {
            ClassLikeMember::TraitUse(r#use) => {
                class
                    .traits
                    .extend(resolve(r#use.trait_names.iter(), names));
            }
            ClassLikeMember::Constant(constant) => {
                let r#type = declared_type(constant.hint.as_ref(), names);
                class
                    .constants
                    .extend(constant.items.iter().map(|item| Constant {
                        name: text(item.name.value).into(),
                        range: TextRange::of(&item.name),
                        r#type: r#type.clone(),
                        private: constant.modifiers.iter().any(Modifier::is_private),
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
                    private: false,
                });
            }
            ClassLikeMember::Property(property) => {
                let (modifiers, hint, items) = match property {
                    PropertySyntax::Plain(property) => (
                        &property.modifiers,
                        &property.hint,
                        property.items.as_slice(),
                    ),
                    PropertySyntax::Hooked(property) => (
                        &property.modifiers,
                        &property.hint,
                        std::slice::from_ref(&property.item),
                    ),
                };
                let private = modifiers.iter().any(Modifier::is_private);
                let r#type = declared_type(hint.as_ref(), names);
                class.properties.extend(items.iter().map(|item| {
                    let variable = match item {
                        PropertyItem::Abstract(item) => &item.variable,
                        PropertyItem::Concrete(item) => &item.variable,
                    };
                    Property {
                        name: variable_name(variable).into(),
                        range: TextRange::of(variable),
                        r#type: r#type.clone(),
                        private,
                    }
                }));
            }
            ClassLikeMember::Method(method) => {
                class.properties.extend(promoted(method, names));
                class.methods.push(Function {
                    name: text(method.name.value).into(),
                    range: TextRange::of(&method.name),
                    returned: returned(method.return_type_hint.as_ref(), names),
                    private: method.modifiers.iter().any(Modifier::is_private),
                });
            }
        }
    }
    class
}

/// コンストラクターの引数で宣言したプロパティ。
fn promoted(method: &Method, names: &NameScope) -> impl Iterator<Item = Property> {
    let parameters = method.parameter_list.parameters.iter();
    parameters
        .filter(|p| !p.modifiers.is_empty() || p.hooks.is_some())
        .map(|parameter| Property {
            name: variable_name(&parameter.variable).into(),
            range: TextRange::of(&parameter.variable),
            r#type: declared_type(parameter.hint.as_ref(), names),
            private: parameter.modifiers.iter().any(Modifier::is_private),
        })
}
