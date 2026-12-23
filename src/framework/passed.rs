//! API リソースに渡す値のうち、書かれた宣言だけで型の分かるもの。
//!
//! 推論は使わず、型を書いた引数・`$this`・`new`・モデルの静的な呼び出しから始まる式だけを読む。索引より下に置く。

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use mago_syntax::cst::{
    Access, Argument, ArgumentList, AssignmentOperator, Call, ClassLikeMemberSelector, Expression,
    ForeachTarget, FunctionLikeParameterList, Node, Program, Statement, Variable,
};

use crate::hint::parameter_type;
use crate::names::{NameScope, namespace_body, text, variable_name};

const USE_RESOURCE: &str = "Illuminate\\Database\\Eloquent\\Attributes\\UseResource";

/// `new PostResource($post)`・`PostResource::make($post)`・`PostResource::collection($posts)`。
#[derive(Debug, PartialEq)]
pub struct Passed {
    /// 作るクラス。API リソースとは限らない。
    pub resource: Arc<str>,
    /// `collection` に渡した、値の並びか。
    pub many: bool,
    pub value: Value,
}

/// `class` の値かクラスそのものから、`methods` を順に呼んだもの。
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub class: Arc<str>,
    pub methods: Vec<Arc<str>>,
}

/// 変数の名前（`$` は付けない）から値。何度も入れた変数は `None`。
type Variables = HashMap<String, Option<Value>>;

/// 木の 1 か所から見える名前。
#[derive(Clone, Default)]
struct Scope {
    names: Rc<NameScope>,
    /// 囲んでいるクラス。
    class: Option<Arc<str>>,
    variables: Rc<Variables>,
}

/// 索引を作るスレッドのスタックは小さく、vendor には長い式があるので、再帰しないでたどる。
pub fn collect(program: &Program) -> Vec<Passed> {
    let mut found = Vec::new();
    let mut rest = vec![(Node::Program(program), Rc::new(Scope::default()))];
    while let Some((node, outer)) = rest.pop() {
        let scope = match outer.inside(node) {
            Some(inner) => Rc::new(inner),
            None => outer,
        };
        match node {
            Node::Instantiation(new) => {
                let first = new.argument_list.as_ref().and_then(first);
                found.extend(scope.passed(new.class, false, first));
            }
            // `#[UseResource(PostResource::class)] class Post` は、`new PostResource($post)` と同じ。
            Node::Class(class) => {
                let attributes = class
                    .attribute_lists
                    .iter()
                    .flat_map(|l| l.attributes.iter());
                let mut named = attributes.filter(|a| scope.names.class(&a.name) == USE_RESOURCE);
                found.extend(named.next().and_then(|attribute| {
                    let list = attribute.argument_list.as_ref()?;
                    let resource = list.arguments.iter().next()?.value()?;
                    let Expression::Access(Access::ClassConstant(resource)) = resource else {
                        return None;
                    };
                    Some(Passed {
                        resource: scope.named(resource.class)?,
                        many: false,
                        value: Value {
                            class: scope.class.clone()?,
                            methods: Vec::new(),
                        },
                    })
                }));
            }
            Node::StaticMethodCall(call) => {
                if let ClassLikeMemberSelector::Identifier(name) = &call.method {
                    let many = name.value.eq_ignore_ascii_case(b"collection");
                    if many || name.value.eq_ignore_ascii_case(b"make") {
                        found.extend(scope.passed(call.class, many, first(&call.argument_list)));
                    }
                }
            }
            _ => {}
        }
        node.visit_children(|child| rest.push((child, scope.clone())));
    }
    found
}

impl Scope {
    /// `node` の中で見えるものが変わるなら、その中のもの。
    fn inside(&self, node: Node) -> Option<Self> {
        let class = |name: Option<&[u8]>| Self {
            class: name.map(|name| self.names.qualify(&text(name)).into()),
            ..self.clone()
        };
        Some(match node {
            Node::Program(_) | Node::Namespace(_) => {
                let mut names = match node {
                    Node::Namespace(namespace) => NameScope::of(namespace),
                    _ => NameScope::default(),
                };
                let statements = match node {
                    Node::Namespace(namespace) => namespace_body(namespace),
                    Node::Program(program) => program.statements.as_slice(),
                    _ => &[],
                };
                for statement in statements {
                    if let Statement::Use(r#use) = statement {
                        names.import(r#use);
                    }
                }
                let scope = Self {
                    names: Rc::new(names),
                    ..Self::default()
                };
                let variables = scope.assigned(node, Variables::new());
                Self {
                    variables: Rc::new(variables),
                    ..scope
                }
            }
            Node::Class(node) => class(Some(node.name.value)),
            Node::Trait(node) => class(Some(node.name.value)),
            Node::Enum(node) => class(Some(node.name.value)),
            Node::AnonymousClass(_) => class(None),
            Node::Function(function) => {
                self.function(&function.parameter_list, Variables::new(), node)
            }
            Node::Method(method) => self.function(&method.parameter_list, Variables::new(), node),
            Node::Closure(closure) => {
                let used = closure.use_clause.iter().flat_map(|c| c.variables.iter());
                let used = used.filter_map(|used| {
                    let name = variable_name(&used.variable);
                    let value = self.variables.get(&name)?.clone();
                    Some((name, value.filter(|_| used.ampersand.is_none())))
                });
                self.function(&closure.parameter_list, used.collect(), node)
            }
            Node::ArrowFunction(function) => {
                let outer = Variables::clone(&self.variables);
                self.function(&function.parameter_list, outer, node)
            }
            _ => return None,
        })
    }

    /// 関数の中。`variables` は、外側から見える変数。
    fn function(
        &self,
        parameters: &FunctionLikeParameterList,
        mut variables: Variables,
        node: Node,
    ) -> Self {
        for parameter in &parameters.parameters {
            let r#type = parameter_type(parameter, &self.names).strip_null();
            let class = r#type.class_name().filter(|_| parameter.ellipsis.is_none());
            let value = class.map(|class| Value {
                class: class.clone(),
                methods: Vec::new(),
            });
            variables.insert(variable_name(&parameter.variable), value);
        }
        Self {
            variables: Rc::new(self.assigned(node, variables)),
            ..self.clone()
        }
    }

    /// `function` の中で値を入れる変数を、`known` に加える。中の関数の変数は、別のもの。
    fn assigned(&self, function: Node, known: Variables) -> Variables {
        // 書いた順に読めば、前に入れた変数から始まる値も分かる。
        let mut scope = Self {
            variables: Rc::new(known),
            ..self.clone()
        };
        let mut rest = Vec::new();
        push_children(function, &mut rest);
        while let Some(node) = rest.pop() {
            match node {
                Node::Function(_)
                | Node::Class(_)
                | Node::Trait(_)
                | Node::Enum(_)
                | Node::Interface(_)
                | Node::AnonymousClass(_)
                | Node::Closure(_)
                | Node::ArrowFunction(_)
                | Node::Namespace(_) => continue,
                Node::Assignment(assignment) => {
                    if let Expression::Variable(Variable::Direct(variable)) = assignment.lhs {
                        let is_plain = matches!(assignment.operator, AssignmentOperator::Assign(_));
                        let value = scope.value(assignment.rhs).filter(|_| is_plain);
                        let variables = Rc::make_mut(&mut scope.variables);
                        let assigned = variables.entry(variable_name(variable));
                        assigned.and_modify(|known| *known = None).or_insert(value);
                    } else {
                        scope.forget(assignment.lhs);
                    }
                }
                Node::Foreach(foreach) => match &foreach.target {
                    ForeachTarget::Value(target) => scope.forget(target.value),
                    ForeachTarget::KeyValue(target) => {
                        scope.forget(target.key);
                        scope.forget(target.value);
                    }
                },
                _ => {}
            }
            push_children(node, &mut rest);
        }
        Rc::unwrap_or_clone(scope.variables)
    }

    /// 式 `target` に出てくる変数を、分からないものにする。
    fn forget(&mut self, target: &Expression) {
        let mut rest = vec![Node::Expression(target)];
        while let Some(node) = rest.pop() {
            if let Node::DirectVariable(variable) = node {
                Rc::make_mut(&mut self.variables).insert(variable_name(variable), None);
            }
            push_children(node, &mut rest);
        }
    }

    fn passed(&self, class: &Expression, many: bool, value: Option<&Expression>) -> Option<Passed> {
        let resource = self.named(class)?;
        let value = self.value(value?)?;
        Some(Passed {
            resource,
            many,
            value,
        })
    }

    fn value(&self, mut value: &Expression) -> Option<Value> {
        // 後に呼ぶものから順に読む。
        let mut methods = Vec::new();
        let mut from = loop {
            match value {
                Expression::Parenthesized(inner) => value = inner.expression,
                Expression::Call(Call::Method(call)) => {
                    methods.push(method_name(&call.method)?);
                    value = call.object;
                }
                Expression::Variable(Variable::Direct(variable)) => {
                    let name = variable_name(variable);
                    break if name == "this" {
                        Value {
                            class: self.class.clone()?,
                            methods: Vec::new(),
                        }
                    } else {
                        self.variables.get(&name)?.clone()?
                    };
                }
                Expression::Instantiation(new) => {
                    break Value {
                        class: self.named(new.class)?,
                        methods: Vec::new(),
                    };
                }
                Expression::Call(Call::StaticMethod(call)) => {
                    break Value {
                        class: self.named(call.class)?,
                        methods: vec![method_name(&call.method)?],
                    };
                }
                _ => return None,
            }
        };
        from.methods.extend(methods.into_iter().rev());
        Some(from)
    }

    fn named(&self, class: &Expression) -> Option<Arc<str>> {
        match class {
            Expression::Identifier(name) => Some(self.names.class(name).into()),
            _ => None,
        }
    }
}

fn method_name(selector: &ClassLikeMemberSelector) -> Option<Arc<str>> {
    match selector {
        ClassLikeMemberSelector::Identifier(name) => Some(text(name.value).into()),
        _ => None,
    }
}

fn first<'a>(list: &'a ArgumentList<'a>) -> Option<&'a Expression<'a>> {
    match list.arguments.iter().next()? {
        Argument::Positional(argument) => Some(argument.value),
        Argument::Named(_) => None,
    }
}

/// `node` の子を、書いた順に取り出せるように積む。
fn push_children<'a>(node: Node<'a, 'a>, rest: &mut Vec<Node<'a, 'a>>) {
    let start = rest.len();
    node.visit_children(|child| rest.push(child));
    rest[start..].reverse();
}
