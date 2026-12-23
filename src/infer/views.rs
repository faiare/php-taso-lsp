//! テンプレートの始まりで見える変数と、文字列に書かれたテンプレートなどの名前。
//!
//! 値を渡しているファイルを、ふだんと同じように評価して求める。`@include` で使うテンプレートには、使う側の
//! 変数も渡るので、使う側に渡る値からたどる。

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_syntax::cst::{
    ArgumentList, ArrayElement, Expression, Identifier, Literal, LiteralString, PartialArgument,
    PartialArgumentList,
};

use super::functions::Arguments;
use super::{Analyzer, Env, Observer, Symbol, evaluate};
use crate::blade::view;
use crate::framework::{Framework, Keys, Renders};
use crate::index::{Index, MemberKind, Parameter, Visibility};
use crate::names::string_content;
use crate::parse::TextRange;
use crate::types::Type;

/// テンプレートをたどる深さ。
const MAX_DEPTH: usize = 8;
/// 1 つのテンプレートのために評価するファイルの数。超えたら、渡す値は分からないとする。
const MAX_FILES: usize = 64;

/// 評価しているテンプレートと、残りの手間。
pub(super) struct Rendering {
    /// 使う側をたどっている途中のもの。
    views: RefCell<Vec<FileId>>,
    left: Cell<usize>,
}

impl Default for Rendering {
    fn default() -> Self {
        Self {
            views: RefCell::default(),
            left: Cell::new(MAX_FILES),
        }
    }
}

/// `view` に渡した変数と、その型。何か所かで渡していれば、並べる。
struct Given {
    view: FileId,
    variables: Vec<(Arc<str>, Vec<Type>)>,
    is_open: bool,
}

impl Observer for Given {
    fn rendered(&mut self, name: &str, variables: &[(Arc<str>, Type)], is_open: bool) {
        if view(name) != self.view {
            return;
        }
        self.is_open |= is_open;
        for (name, r#type) in variables {
            let r#type = r#type.generalize();
            match self.variables.iter_mut().find(|(known, _)| known == name) {
                Some((_, types)) => types.push(r#type),
                None => self.variables.push((name.clone(), vec![r#type])),
            }
        }
    }
}

/// `view` の始まりで見える変数と、ほかにも変数を渡すことがあるか。
pub(super) fn given(
    view: FileId,
    index: &Index,
    framework: &Framework,
    rendering: &Rendering,
) -> (Env, bool) {
    let shared = framework.shared().into_iter();
    let mut types: Env = shared.map(|(name, t)| (name.into(), t)).collect();
    if rendering.views.borrow().contains(&view) {
        // 自分に戻ってきた。引き継ぐ変数は、始めに外から渡したものしかない。
        return (types, false);
    }
    if rendering.views.borrow().len() >= MAX_DEPTH {
        return (types, true);
    }
    rendering.views.borrow_mut().push(view);
    let mut given = Given {
        view,
        variables: Vec::new(),
        is_open: false,
    };
    let mut is_used = false;
    for renderer in index.renderers(view) {
        let Some(left) = rendering.left.get().checked_sub(1) else {
            given.is_open = true;
            break;
        };
        is_used = true;
        rendering.left.set(left);
        let arena = LocalArena::new();
        let program = renderer.syntax.parse(&arena, &renderer.source);
        evaluate(program, index, &mut given, false, rendering);
    }
    rendering.views.borrow_mut().pop();
    // 使う所が見つからなければ、名前を組み立てて使っている。
    let is_open = given.is_open || !is_used;
    for (name, given) in given.variables {
        let r#type = if is_open {
            Type::Missing
        } else {
            Type::known_union(given)
        };
        types.insert(name, r#type);
    }
    (types, is_open)
}

impl Analyzer<'_> {
    /// テンプレートに渡す変数を知らせる。`object` は、メソッドを呼んだもの。
    pub(super) fn render(
        &mut self,
        renders: Option<Renders>,
        object: Option<&Expression>,
        (list, types): (&ArgumentList, &[Type]),
        parameters: &[Parameter],
    ) {
        let Some(renders) = renders else {
            return;
        };
        let Some(arguments) = Arguments::new(list, types, parameters) else {
            return;
        };
        let arguments: Vec<_> = (0..arguments.len())
            .map(|at| arguments.r#type(at))
            .collect();
        self.render_with(renders, object, &arguments);
    }

    /// [`Self::render`] と同じ。`arguments` は、宣言の順に並べた引数の型。
    pub(super) fn render_with(
        &mut self,
        renders: Renders,
        object: Option<&Expression>,
        arguments: &[Option<&Type>],
    ) {
        for rendered in renders.rendered(object, arguments) {
            let mut variables = if rendered.inherits {
                let visible = self.scope.visible().into_iter();
                visible.map(|(name, t)| (name.into(), t)).collect()
            } else {
                self.exposed()
            };
            // 書いて渡したものが、引き継いだものより優先される。
            variables.retain(|(name, _)| !rendered.given.iter().any(|(given, _)| given == name));
            variables.extend(rendered.given);
            let is_open = rendered.is_open || rendered.inherits && self.scope.has_unknown_names;
            self.observer.rendered(&rendered.view, &variables, is_open);
        }
    }

    /// 引数に書いた、設定やビューの名前を知らせる。
    pub(super) fn report_keys(
        &mut self,
        keys: Option<Keys>,
        (list, types): (&ArgumentList, &[Type]),
        parameters: &[Parameter],
    ) {
        let Some(keys) = keys else {
            return;
        };
        let Some(arguments) = Arguments::new(list, types, parameters) else {
            return;
        };
        let end = arguments.len().min(keys.from.saturating_add(keys.count));
        for (value, _) in (keys.from..end).filter_map(|at| arguments.get(at)) {
            match value {
                Expression::Literal(Literal::String(string)) => {
                    self.report_key(keys, string, keys.is_required);
                }
                // どれかを使うか、すべてを読む。
                Expression::Array(array) => {
                    for element in &array.elements {
                        if let ArrayElement::Value(element) = element
                            && let Expression::Literal(Literal::String(string)) = element.value
                        {
                            self.report_key(keys, string, false);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// `#[Config('app.name')]` の名前を知らせる。
    pub(super) fn report_attribute_key(&mut self, class: &Identifier, list: &PartialArgumentList) {
        let called = Symbol::Method {
            class: self.names.class(class).into(),
            name: "__construct".into(),
        };
        if let Some(keys) = self.framework.keys(&called)
            && let Some(PartialArgument::Positional(argument)) =
                list.arguments.iter().nth(keys.from)
            && let Expression::Literal(Literal::String(string)) = argument.value
        {
            self.report_key(keys, string, keys.is_required);
        }
    }

    fn report_key(&mut self, keys: Keys, string: &LiteralString, is_required: bool) {
        if let Some((name, start)) = string_content(string) {
            let range = TextRange::at(start, name.len());
            self.observer.key(range, keys.kind, &name, is_required);
        }
    }

    /// 評価しているクラスが、使うテンプレートに渡す変数。
    fn exposed(&self) -> Vec<(Arc<str>, Type)> {
        let Some(class) = &self.class else {
            return Vec::new();
        };
        let this = self.this_class();
        let mut variables = Vec::new();
        if self.framework.exposes_properties(class) {
            let members = self.index.members(class).into_iter().filter(|member| {
                let is_public = matches!(member.visibility, Visibility::Public);
                member.kind == MemberKind::Property && is_public && !member.is_static
            });
            variables.extend(members.map(|member| {
                let r#type = self.declared_property(&this, member.name);
                (member.name.clone(), r#type.unwrap_or_default())
            }));
        }
        if self.framework.exposes_itself(class) {
            variables.push(("this".into(), this));
        }
        variables
    }
}
