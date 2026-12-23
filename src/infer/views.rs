//! テンプレートの始まりで見える変数と、文字列に書かれたテンプレートなどの名前。
//!
//! 値を渡しているファイルを、ふだんと同じように評価して求める。`@include` で使うテンプレートには、使う側の
//! 変数も渡るので、使う側に渡る値からたどる。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use foldhash::HashMap;
use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_syntax::cst::{
    Argument, ArgumentList, ArrayElement, Expression, Identifier, Literal, LiteralString,
    PartialArgument, PartialArgumentList, Variable,
};

use super::functions::Arguments;
use super::{Analyzer, Env, KeyKind, Observer, Passed, Symbol, evaluate};
use crate::blade::view;
use crate::framework::views::Renderer;
use crate::framework::{Declared, Framework, Keys, Renders, SLOT};
use crate::index::{Index, MemberKind, Parameter, Visibility};
use crate::names::{string_content, text, variable_name};
use crate::parse::TextRange;
use crate::types::Type;

/// テンプレートをたどる深さ。
const MAX_DEPTH: usize = 8;
/// 1 つのテンプレートのために評価するファイルの数。超えたら、渡す値は分からないとする。1 つに約 0.05 ミリ秒
/// かかる。
const MAX_FILES: usize = 1_000;

/// 評価しているテンプレートと、残りの手間。
pub(super) struct Rendering {
    /// 使う側をたどっている途中のもの。
    views: RefCell<Vec<FileId>>,
    left: Cell<usize>,
    /// 途中でやめて、評価の結果が [`Self::views`] によって変わった回数。
    cuts: Cell<usize>,
    /// 評価したファイルが渡すもの。
    read: RefCell<HashMap<*const Renderer, Rc<Vec<Given>>>>,
}

impl Default for Rendering {
    fn default() -> Self {
        Self {
            views: RefCell::default(),
            left: Cell::new(MAX_FILES),
            cuts: Cell::default(),
            read: RefCell::default(),
        }
    }
}

impl Rendering {
    fn cut(&self) {
        self.cuts.set(self.cuts.get() + 1);
    }

    /// `renderer` が渡すもの。手間がかかりすぎるなら `None`。
    fn given_by(&self, renderer: &Renderer, index: &Index) -> Option<Rc<Vec<Given>>> {
        let key = std::ptr::from_ref(renderer);
        if let Some(known) = self.read.borrow().get(&key) {
            return Some(known.clone());
        }
        self.left.set(self.left.get().checked_sub(1)?);
        let cuts = self.cuts.get();
        let mut found = Rendered(Vec::new());
        let arena = LocalArena::new();
        let program = renderer.syntax.parse(&arena, &renderer.source);
        evaluate(program, index, &mut found, false, self);
        let found = Rc::new(found.0);
        if self.cuts.get() == cuts {
            self.read.borrow_mut().insert(key, found.clone());
        }
        Some(found)
    }
}

/// 1 か所で `view` に渡したもの。
struct Given {
    view: FileId,
    passed: Passed,
}

struct Rendered(Vec<Given>);

impl Observer for Rendered {
    fn rendered(&mut self, name: &str, passed: &Passed) {
        let general = |given: &[(Arc<str>, Type)]| {
            let given = given.iter();
            given
                .map(|(name, t)| (name.clone(), t.generalize()))
                .collect()
        };
        self.0.push(Given {
            view: view(name),
            passed: Passed {
                variables: general(&passed.variables),
                attributes: general(&passed.attributes),
                is_open: passed.is_open,
            },
        });
    }
}

/// `<x-…>` の属性として渡されたもの。
#[derive(Default)]
pub(super) struct Attributes {
    /// 書いたとおりの名前と、その型。
    types: Env,
    /// 同じ名前の変数が、属性のほかからも渡されるときの、その型。
    others: Env,
}

/// `view` の始まりで分かること。
pub(super) struct Start {
    pub variables: Env,
    pub attributes: Attributes,
    /// ほかにも変数を渡すことがあるか。
    pub is_open: bool,
}

/// 名前ごとの、渡した型。
#[derive(Default)]
struct Types(HashMap<Arc<str>, Vec<Type>>);

impl Types {
    fn add(&mut self, name: &Arc<str>, r#type: &Type) {
        let types = self.0.entry(name.clone()).or_default();
        if !types.contains(r#type) {
            types.push(r#type.clone());
        }
    }

    /// `is_open` なら、型は分からない。
    fn joined(self, is_open: bool) -> impl Iterator<Item = (Arc<str>, Type)> {
        let types = self.0.into_iter();
        types.map(move |(name, given)| {
            let known = || Type::known_union(given);
            (name, if is_open { Type::Missing } else { known() })
        })
    }
}

/// `view` の始まりで見える変数。
pub(super) fn given(
    view: FileId,
    index: &Index,
    framework: &Framework,
    rendering: &Rendering,
) -> Start {
    let shared = framework.shared().into_iter();
    let mut start = Start {
        variables: shared.map(|(name, t)| (name.into(), t)).collect(),
        attributes: Attributes::default(),
        is_open: false,
    };
    if rendering.views.borrow().contains(&view) {
        // 自分に戻ってきた。引き継ぐ変数は、始めに外から渡したものしかない。
        rendering.cut();
        return start;
    }
    if rendering.views.borrow().len() >= MAX_DEPTH {
        rendering.cut();
        start.is_open = true;
        return start;
    }
    rendering.views.borrow_mut().push(view);
    let (mut variables, mut attributes) = (Types::default(), Types::default());
    let mut others = Types::default();
    let mut is_used = false;
    for renderer in index.renderers(view) {
        is_used = true;
        let Some(given) = rendering.given_by(renderer, index) else {
            start.is_open = true;
            break;
        };
        for Given { passed, .. } in given.iter().filter(|given| given.view == view) {
            start.is_open |= passed.is_open;
            for (name, r#type) in &passed.variables {
                variables.add(name, r#type);
                if !passed.attributes.iter().any(|(written, _)| written == name) {
                    others.add(name, r#type);
                }
            }
            for (name, r#type) in &passed.attributes {
                attributes.add(name, r#type);
            }
        }
    }
    rendering.views.borrow_mut().pop();
    // 使う所が見つからなければ、名前を組み立てて使っている。
    start.is_open |= !is_used;
    let is_open = start.is_open;
    start.variables.extend(variables.joined(is_open));
    start.attributes = Attributes {
        types: attributes.joined(is_open).collect(),
        others: others.joined(is_open).collect(),
    };
    start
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
            let passed = Passed {
                variables,
                is_open,
                ..Passed::default()
            };
            self.observer.rendered(&rendered.view, &passed);
        }
    }

    /// テンプレートの `<x-…>`・`</x-…>`・`<x-slot>`。[`crate::blade`] が、呼び出しにしたもの。
    pub(super) fn component(&mut self, tag: &Identifier, list: &ArgumentList, types: &[Type]) {
        let written = text(tag.value());
        if let Some(closed) = written.strip_prefix('/') {
            let opened = self.components.iter().rposition(|open| {
                let name = closed.strip_prefix("x-");
                name.is_none_or(|name| name == &**open)
            });
            self.components.truncate(opened.unwrap_or(usize::MAX));
            if closed.is_empty() {
                return;
            }
        }
        let is_closing = written.starts_with('/');
        let name = written.trim_start_matches('/');
        let name = name.strip_prefix("x-").unwrap_or(name);
        let slot = name
            .strip_prefix("slot")
            .filter(|rest| rest.is_empty() || rest.starts_with(':'));
        if let Some(slot) = slot {
            self.slot(slot.strip_prefix(':'), list, types);
            return;
        }
        let mut range = TextRange::of(tag);
        range.start += u32::from(is_closing);
        self.observer.key(range, KeyKind::Component, name, false);
        if is_closing {
            return;
        }
        let views = self.framework.component(name);
        self.components.push(name.into());
        let mut passed = Passed::default();
        for (argument, r#type) in list.arguments.iter().zip(types) {
            let name = match argument {
                Argument::Named(argument) => text(argument.name.value),
                Argument::Positional(argument) => match argument.value {
                    // `{{ $attributes }}` で、受け取った属性をまとめて渡す。
                    _ if argument.ellipsis.is_some() => {
                        passed.is_open = true;
                        continue;
                    }
                    // `:$post`。
                    Expression::Variable(Variable::Direct(variable)) => {
                        variable_name(variable).to_string()
                    }
                    _ => continue,
                },
            };
            // 渡した中身も変数になる。`{{ $attributes }}` は、これの略。
            passed.is_open |= name == "attributes";
            let variable = self.framework.attribute_variable(&name);
            passed
                .variables
                .extend(variable.map(|variable| (variable, r#type.clone())));
            passed.attributes.push((name.into(), r#type.clone()));
        }
        for view in views {
            self.observer.rendered(&view, &passed);
        }
    }

    /// `<x-slot:name>` か `<x-slot name="name">`。囲んでいるコンポーネントの変数になる。
    fn slot(&mut self, name: Option<&str>, list: &ArgumentList, types: &[Type]) {
        let Some(component) = self.components.last() else {
            return;
        };
        let given = list
            .arguments
            .iter()
            .zip(types)
            .find_map(|(argument, r#type)| {
                let is_name =
                    matches!(argument, Argument::Named(named) if named.name.value == b"name");
                is_name.then_some(r#type)
            });
        let (name, is_inline) = match (name, given) {
            (Some(name), _) => (Some(name), true),
            (None, Some(Type::StringLiteral(name))) => (Some(&**name), false),
            (None, None) => return,
            (None, Some(_)) => (None, false),
        };
        let variable = name.and_then(|name| self.framework.slot_variable(name, is_inline));
        let passed = Passed {
            variables: variable
                .map(|name| (name, Type::class(SLOT)))
                .into_iter()
                .collect(),
            is_open: name.is_none(),
            ..Passed::default()
        };
        for view in self.framework.component(component) {
            self.observer.rendered(&view, &passed);
        }
    }

    /// `@props` か `@aware` を読んだ後の変数にする。
    pub(super) fn declare_received(&mut self, declared: Declared) {
        let received = std::mem::take(&mut self.received);
        if declared.is_complete && !self.scope.has_unknown_names {
            let is_declared =
                |name: &str| declared.variables.iter().any(|(known, _)| **known == *name);
            for name in received.types.keys().filter(|name| !is_declared(name)) {
                match received.others.get(name) {
                    Some(other) => self.scope.types.insert(name.clone(), other.clone()),
                    None => self.scope.types.remove(name),
                };
            }
        }
        for (name, default) in declared.variables {
            // `@props(['user_name'])` には、`<x-a user_name="…">` の値が入る。
            let written = || received.types.get(&name).cloned().unwrap_or_default();
            let given = self.scope.types.entry(name.clone()).or_insert_with(written);
            if let Some(default) = default {
                *given = Type::known_union([given.clone(), default]);
            }
        }
        self.received = received;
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
