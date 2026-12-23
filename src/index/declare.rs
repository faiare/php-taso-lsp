//! 構文木から宣言を集める。

use std::sync::Arc;

use mago_syntax::cst::{
    Argument, Call, ClassLikeMember, EnumCaseItem, Expression, FunctionCall,
    FunctionLikeParameterList, FunctionLikeReturnTypeHint, Hint, Identifier, IfBody, Literal,
    LocalIdentifier, Method, Modifier, Program, Property as PropertySyntax, PropertyItem,
    Statement, TraitUse, TraitUseAdaptation, TraitUseMethodReference, TraitUseSpecification,
};

use super::{
    Class, ClassKind, Constant, ConstantValue, FileSummary, Function, Parameter, Property,
    TraitAlias, Words,
};
use crate::hint::{hint_type, parameter_type};
use crate::names::{NameScope, text, variable_name, written};
use crate::parse::TextRange;
use crate::types::Type;

/// ファイルの宣言を集める。
#[must_use]
pub fn summarize(program: &Program) -> FileSummary {
    let mut summary = FileSummary {
        words: Words::of(program),
        ..FileSummary::default()
    };
    let mut names = Names {
        source: program.source_text,
        scope: Arc::default(),
    };
    statements(program.statements.as_slice(), &mut names, &mut summary);
    summary
}

/// 名前の解決と、定数の値を写すためのソース。
struct Names<'a> {
    source: &'a [u8],
    /// 定数の値と共有する。
    scope: Arc<NameScope>,
}

impl Names<'_> {
    fn constant(&self, name: String, range: TextRange, value: &Expression) -> Constant {
        let written = TextRange::of(value);
        let source = &self.source[written.start as usize..written.end as usize];
        Constant {
            name: name.into(),
            range,
            r#type: Type::Missing,
            value: Some(ConstantValue {
                source: source.into(),
                names: self.scope.clone(),
            }),
            conditional: false,
            private: false,
        }
    }
}

fn statements(statements: &[Statement], names: &mut Names, summary: &mut FileSummary) {
    for statement in statements {
        declaration(statement, names, summary);
    }
}

fn declaration(statement: &Statement, names: &mut Names, summary: &mut FileSummary) {
    let class = match statement {
        Statement::Namespace(namespace) => {
            let body = crate::names::namespace_body(namespace);
            let mut names = Names {
                source: names.source,
                scope: NameScope::of(namespace).into(),
            };
            return statements(body, &mut names, summary);
        }
        Statement::Use(r#use) => return Arc::make_mut(&mut names.scope).import(r#use),
        // `if (! function_exists(...)) { ... }` の中の宣言も集める。
        Statement::Block(block) => {
            return statements(block.statements.as_slice(), names, summary);
        }
        Statement::If(r#if) => {
            let before = summary.constants.len();
            conditional(&r#if.body, names, summary);
            for constant in &mut summary.constants[before..] {
                constant.conditional = true;
            }
            return;
        }
        Statement::Constant(constant) => {
            for item in &constant.items {
                let name = names.scope.qualify(&text(item.name.value));
                let constant = names.constant(name, TextRange::of(&item.name), item.value);
                summary.constants.push(constant);
            }
            return;
        }
        Statement::Expression(statement) => {
            if let Expression::Call(Call::Function(call)) = statement.expression {
                summary.constants.extend(define(call, names));
            }
            return;
        }
        Statement::Function(function) => {
            summary.functions.push(Function {
                name: names.scope.qualify(&text(function.name.value)).into(),
                range: TextRange::of(&function.name),
                parameters: parameters(&function.parameter_list, &names.scope),
                returned: returned(function.return_type_hint.as_ref(), &names.scope),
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
            if let Some(backing) = &class.backing_type_hint {
                declared.backing = Some(hint_type(&backing.hint, &names.scope));
            }
            declared
        }
        _ => return,
    };
    summary.classes.push(class);
}

fn conditional(body: &IfBody, names: &mut Names, summary: &mut FileSummary) {
    match body {
        IfBody::Statement(body) => {
            declaration(body.statement, names, summary);
            for clause in &body.else_if_clauses {
                declaration(clause.statement, names, summary);
            }
            if let Some(clause) = &body.else_clause {
                declaration(clause.statement, names, summary);
            }
        }
        IfBody::ColonDelimited(body) => {
            statements(body.statements.as_slice(), names, summary);
            for clause in &body.else_if_clauses {
                statements(clause.statements.as_slice(), names, summary);
            }
            if let Some(clause) = &body.else_clause {
                statements(clause.statements.as_slice(), names, summary);
            }
        }
    }
}

/// `define('NAME', 値)` の定数。
fn define(call: &FunctionCall, names: &Names) -> Option<Constant> {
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
    Some(names.constant(defined, TextRange::of(name), value))
}

fn resolve<'a>(
    identifiers: impl Iterator<Item = &'a Identifier<'a>>,
    names: &Names,
) -> Vec<Arc<str>> {
    identifiers
        .map(|name| names.scope.class(name).into())
        .collect()
}

fn parameters(list: &FunctionLikeParameterList, names: &NameScope) -> Vec<Parameter> {
    let parameters = list.parameters.iter();
    parameters
        .map(|parameter| Parameter {
            name: variable_name(&parameter.variable).into(),
            r#type: parameter_type(parameter, names),
            by_reference: parameter.is_reference(),
            variadic: parameter.is_variadic(),
        })
        .collect()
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
    names: &Names,
) -> Class {
    let scope = &*names.scope;
    let mut class = Class {
        name: scope.qualify(&text(name.value)).into(),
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
    };
    for member in members {
        match member {
            ClassLikeMember::TraitUse(r#use) => {
                class
                    .traits
                    .extend(resolve(r#use.trait_names.iter(), names));
                adaptations(r#use, &mut class, scope);
            }
            ClassLikeMember::Constant(constant) => {
                let r#type = declared_type(constant.hint.as_ref(), scope);
                class
                    .constants
                    .extend(constant.items.iter().map(|item| Constant {
                        r#type: r#type.clone(),
                        private: constant.modifiers.iter().any(Modifier::is_private),
                        ..names.constant(
                            text(item.name.value),
                            TextRange::of(&item.name),
                            item.value,
                        )
                    }));
            }
            ClassLikeMember::EnumCase(case) => {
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
                });
            }
            ClassLikeMember::Property(property) => {
                let (modifiers, hint, items, hooked) = match property {
                    PropertySyntax::Plain(property) => (
                        &property.modifiers,
                        &property.hint,
                        property.items.as_slice(),
                        false,
                    ),
                    PropertySyntax::Hooked(property) => (
                        &property.modifiers,
                        &property.hint,
                        std::slice::from_ref(&property.item),
                        true,
                    ),
                };
                let private = modifiers.iter().any(Modifier::is_private);
                let r#type = declared_type(hint.as_ref(), scope);
                class.properties.extend(items.iter().map(|item| {
                    let variable = match item {
                        PropertyItem::Abstract(item) => &item.variable,
                        PropertyItem::Concrete(item) => &item.variable,
                    };
                    Property {
                        name: variable_name(variable).into(),
                        range: TextRange::of(variable),
                        r#type: r#type.clone(),
                        hooked,
                        private,
                    }
                }));
            }
            ClassLikeMember::Method(method) => {
                class.properties.extend(promoted(method, scope));
                class.methods.push(Function {
                    name: text(method.name.value).into(),
                    range: TextRange::of(&method.name),
                    parameters: parameters(&method.parameter_list, scope),
                    returned: returned(method.return_type_hint.as_ref(), scope),
                    private: method.modifiers.iter().any(Modifier::is_private),
                });
            }
        }
    }
    class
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
                });
            }
        }
    }
}

/// コンストラクターの引数で宣言したプロパティ。
fn promoted(method: &Method, names: &NameScope) -> impl Iterator<Item = Property> {
    let parameters = method.parameter_list.parameters.iter();
    parameters
        .filter(|p| !p.modifiers.is_empty() || p.hooks.is_some())
        .map(|parameter| Property {
            name: variable_name(&parameter.variable).into(),
            range: TextRange::of(&parameter.variable),
            r#type: parameter_type(parameter, names),
            hooked: parameter.hooks.is_some(),
            private: parameter.modifiers.iter().any(Modifier::is_private),
        })
}
