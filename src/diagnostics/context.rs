//! 見つからない名前を、誤りと言い切れない書き方。構文だけから決める。

use foldhash::HashSet;
use mago_span::HasSpan;
use mago_syntax::cst::{
    Access, ArgumentList, ArrayElement, BinaryOperator, Call, ClassLikeConstantSelector,
    ClassLikeMemberSelector, Expression, Identifier, Literal, Node, Program, UnaryPrefixOperator,
    Variable,
};

use crate::names::{imports, text, variable_name, written};
use crate::parse::TextRange;

/// クラスがあるかを確かめる標準の関数と、クラスを作る関数。
const CLASS_CHECKS: [&str; 5] = [
    "class_exists",
    "interface_exists",
    "trait_exists",
    "enum_exists",
    "class_alias",
];
/// 関数や定数があるかを確かめる標準の関数。
const FUNCTION_CHECKS: [&str; 4] = [
    "function_exists",
    "is_callable",
    "defined",
    "extension_loaded",
];
/// メンバーがあるかを確かめる標準の関数。
const MEMBER_CHECKS: [&str; 3] = ["method_exists", "property_exists", "is_callable"];

/// 1 つのファイルの、誤りと言い切れない名前。
///
/// あるかを確かめた結果は、変数やメソッドを通してほかの所でも使えるので、ファイル全体で通じるとする。
#[derive(Default)]
pub(super) struct Context {
    /// [`FUNCTION_CHECKS`] を使っている。調べたものと使うものの名前は、同じとは限らない。
    pub checks_functions: bool,
    /// [`MEMBER_CHECKS`] を使っている。なければ古い版のメソッドを呼ぶことがある。
    pub checks_members: bool,
    /// `version_compare` を使っている。版によって、渡す引数を変えることがある。
    pub checks_version: bool,
    /// 小文字にした、名前空間を除いた名前。[`CLASS_CHECKS`] や `isset` で確かめているか、関数の中で宣言している。
    excused: HashSet<String>,
    /// 文字列と `::class` に書かれた名前。
    mentioned: HashSet<String>,
    /// [`CLASS_CHECKS`] に、書かれた名前でないものを渡している。
    checks_unknown: bool,
    /// `use` で付けた名前。小文字にする。
    imported: HashSet<String>,
    /// なくても動く所に書いた、クラスの名前の範囲と、`use` で付けたかもしれない名前。
    optional: Vec<(TextRange, Option<String>)>,
    /// 属性。読まれるまで評価されないので、中の名前はなくても動く。
    attributes: Vec<TextRange>,
    /// 持ち主の型が、推論したものとは違うことのあるメンバーの名前の始まり。
    uncertain: HashSet<u32>,
    /// 推論したものとは違う値のことのある引数の始まり。
    unstable: HashSet<u32>,
    /// `(new A)->name` のように、ちょうどそのクラスのオブジェクトから読むメンバーの名前の始まり。
    made: HashSet<u32>,
    /// 代入されるプロパティの名前。宣言がなくても、代入で作られる。
    written_properties: HashSet<String>,
    /// `$this->$name = 1` のように、名前の分からないプロパティに代入する。
    pub writes_unknown: bool,
}

impl Context {
    pub(super) fn of(program: &Program) -> Self {
        let mut reader = Reader {
            context: Self::default(),
            closures: 0,
            functions: 0,
            loops: Vec::new(),
            carried: Vec::new(),
            shared: Vec::new(),
        };
        reader.visit(Node::Program(program));
        reader.context
    }

    /// `name` は、名前空間を含んでもよい。
    pub(super) fn excuses(&self, name: &str) -> bool {
        let last = last(name);
        self.excused.contains(&last) || self.checks_unknown && self.mentioned.contains(&last)
    }

    pub(super) fn is_in_attribute(&self, range: TextRange) -> bool {
        self.attributes
            .iter()
            .any(|around| contains(*around, range))
    }

    /// `range` のクラスが、なくても動く所にあり、使うパッケージを入れていないだけかもしれないか。
    ///
    /// `use` も名前空間もない名前は、書き忘れなので当てはまらない。
    pub(super) fn is_optional(&self, range: TextRange) -> bool {
        let mut optional = self.optional.iter();
        optional.any(|(around, local)| {
            let is_inside = contains(*around, range);
            let is_local = local
                .as_ref()
                .is_some_and(|name| !self.imported.contains(name));
            is_inside && !is_local
        })
    }

    /// プロパティ `name` に代入するか。
    pub(super) fn writes(&self, name: &str) -> bool {
        self.written_properties.contains(name)
    }

    pub(super) fn is_unstable(&self, argument: TextRange) -> bool {
        self.unstable.contains(&argument.start)
    }

    pub(super) fn is_made(&self, member: TextRange) -> bool {
        self.made.contains(&member.start)
    }

    pub(super) fn is_uncertain(&self, member: TextRange) -> bool {
        self.uncertain.contains(&member.start)
    }
}

fn contains(around: TextRange, range: TextRange) -> bool {
    around.start <= range.start && range.end <= around.end
}

/// 名前空間を除いて、小文字にした名前。
fn last(name: &str) -> String {
    name.rsplit('\\').next().unwrap_or(name).to_lowercase()
}

struct Reader {
    context: Context,
    /// 囲んでいるクロージャの数。別のオブジェクトに結び付けられると、`$this` と `self` の指すものが変わる。
    closures: usize,
    /// 囲んでいる関数とメソッドの数。
    functions: usize,
    /// 囲んでいるループごとの、中で代入する変数と、最初の代入の終わり。
    loops: Vec<Vec<(String, u32)>>,
    /// 囲んでいるループごとの、回るたびに入れ直すとは限らない変数。
    carried: Vec<HashSet<String>>,
    /// `static` と `global` の変数。ほかの呼び出しやほかの関数が入れた値のことがある。
    shared: Vec<(String, u32)>,
}

impl Reader {
    fn visit(&mut self, node: Node) {
        match node {
            Node::Function(function) => {
                if self.functions > 0 {
                    self.excuse(function.name.value);
                }
                return self.function(node);
            }
            Node::Method(_) | Node::PropertyHook(_) => return self.function(node),
            Node::Class(class) => self.declared(class.name.value),
            Node::Interface(class) => self.declared(class.name.value),
            Node::Trait(class) => self.declared(class.name.value),
            Node::Enum(class) => self.declared(class.name.value),
            Node::Closure(_) | Node::ArrowFunction(_) => {
                self.closures += 1;
                self.function(node);
                self.closures -= 1;
                return;
            }
            Node::AnonymousClass(_) => {
                // 中のメソッドの `$this` は、このクラスのもの。
                let closures = std::mem::take(&mut self.closures);
                node.visit_children(|child| self.visit(child));
                self.closures = closures;
                return;
            }
            Node::For(_) | Node::Foreach(_) | Node::While(_) | Node::DoWhile(_) => {
                let mut assigned = Vec::new();
                node.visit_children(|child| assignments(child, &mut assigned));
                let mut carried = HashSet::default();
                node.visit_children(|child| carry(child, &mut carried));
                self.loops.push(assigned);
                self.carried.push(carried);
                node.visit_children(|child| self.visit(child));
                self.carried.pop();
                self.loops.pop();
                return;
            }
            Node::IssetConstruct(_) | Node::EmptyConstruct(_) => {
                node.visit_children(|child| self.tested(child));
            }
            Node::Binary(binary) => match binary.operator {
                BinaryOperator::NullCoalesce(_) => self.tested(Node::Expression(binary.lhs)),
                BinaryOperator::Instanceof(_) => {
                    if let Expression::Identifier(class) = binary.rhs {
                        self.optional(class);
                    }
                }
                _ => {}
            },
            Node::TryCatchClause(clause) => {
                Node::Hint(&clause.hint).visit_children(|child| self.caught(child));
            }
            Node::AttributeList(list) => self.context.attributes.push(TextRange::of(list)),
            Node::Static(_) | Node::Global(_) => {
                let shared = &mut self.shared;
                node.visit_children(|child| targets(child, 0, shared));
            }
            Node::Use(r#use) => {
                let aliases = imports(r#use).into_iter();
                let aliases = aliases.map(|import| import.alias.to_lowercase());
                self.context.imported.extend(aliases);
                return;
            }
            Node::Assignment(assignment) => self.written(assignment.lhs),
            // 参照で受け取る引数なら、代入になる。
            Node::Argument(argument) => {
                self.written(argument.value());
                if self.varies(Node::Expression(argument.value())) {
                    let start = TextRange::of(argument.value()).start;
                    self.context.unstable.insert(start);
                }
            }
            Node::Return(r#return) => {
                if let Some(value) = r#return.value
                    && self.varies(Node::Expression(value))
                {
                    self.context.unstable.insert(TextRange::of(value).start);
                }
            }
            Node::UnaryPrefix(unary)
                if matches!(unary.operator, UnaryPrefixOperator::Reference(_)) =>
            {
                self.written(unary.operand);
            }
            Node::ForeachTarget(target) => {
                target.key().into_iter().for_each(|key| self.written(key));
                self.written(target.value());
            }
            Node::Access(access) => self.access(access),
            Node::Call(call) => self.call(call),
            Node::MethodPartialApplication(call) => self.selected(call.object, &call.method),
            Node::StaticMethodPartialApplication(call) => self.selected(call.class, &call.method),
            Node::Expression(Expression::Literal(Literal::String(string))) => {
                let value = text(string.value.unwrap_or(string.raw));
                let names = value.split("::").map(last);
                self.context.mentioned.extend(names);
            }
            _ => {}
        }
        node.visit_children(|child| self.visit(child));
    }

    fn function(&mut self, node: Node) {
        self.functions += 1;
        let loops = std::mem::take(&mut self.loops);
        let carried = std::mem::take(&mut self.carried);
        node.visit_children(|child| self.visit(child));
        (self.loops, self.carried) = (loops, carried);
        self.functions -= 1;
    }

    /// 関数の中で宣言したクラスは、索引に入らない。
    fn declared(&mut self, name: &[u8]) {
        if self.functions > 0 {
            self.excuse(name);
        }
    }

    fn excuse(&mut self, name: &[u8]) {
        self.context.excused.insert(text(name).to_lowercase());
    }

    /// なくてもよいものとして読む式の、プロパティの名前を覚える。
    fn tested(&mut self, node: Node) {
        if let Node::ClassLikeMemberSelector(ClassLikeMemberSelector::Identifier(name)) = node {
            self.excuse(name.value);
        }
        if let Node::DirectVariable(variable) = node {
            // `isset(Foo::$bar)`
            self.context
                .excused
                .insert(variable_name(variable).to_lowercase());
        }
        node.visit_children(|child| self.tested(child));
    }

    fn caught(&mut self, node: Node) {
        if let Node::Identifier(class) = node {
            self.optional(class);
        } else {
            node.visit_children(|child| self.caught(child));
        }
    }

    fn optional(&mut self, class: &Identifier) {
        let local = match class {
            Identifier::Local(name) => Some(text(name.value).to_lowercase()),
            Identifier::Qualified(_) | Identifier::FullyQualified(_) => None,
        };
        self.context.optional.push((TextRange::of(class), local));
    }

    fn written(&mut self, target: &Expression) {
        match target {
            Expression::Access(Access::Property(access)) => {
                if let ClassLikeMemberSelector::Identifier(name) = &access.property {
                    self.context.written_properties.insert(text(name.value));
                } else {
                    self.context.writes_unknown = true;
                }
            }
            Expression::ArrayAccess(access) => self.written(access.array),
            Expression::ArrayAppend(append) => self.written(append.array),
            Expression::Array(array) => {
                let elements = array.elements.iter();
                let values = elements.filter_map(ArrayElement::get_value);
                values.for_each(|value| self.written(value));
            }
            Expression::List(list) => {
                let elements = list.elements.iter();
                let values = elements.filter_map(ArrayElement::get_value);
                values.for_each(|value| self.written(value));
            }
            _ => {}
        }
    }

    fn access(&mut self, access: &Access) {
        match access {
            Access::Property(access) => self.selected(access.object, &access.property),
            Access::NullSafeProperty(access) => self.selected(access.object, &access.property),
            Access::StaticProperty(access) => {
                if let Variable::Direct(name) = &access.property {
                    self.member(access.class, TextRange::of(name).start + 1);
                }
            }
            Access::ClassConstant(access) => {
                if let ClassLikeConstantSelector::Identifier(name) = &access.constant {
                    self.member(access.class, TextRange::of(name).start);
                    if name.value.eq_ignore_ascii_case(b"class")
                        && let Expression::Identifier(class) = access.class
                    {
                        self.context.mentioned.insert(last(&written(class)));
                        self.optional(class);
                    }
                }
            }
        }
    }

    fn call(&mut self, call: &Call) {
        match call {
            Call::Function(call) => {
                if let Expression::Identifier(name) = call.function {
                    let name = last(&written(name));
                    let name = &&*name;
                    self.context.checks_functions |= FUNCTION_CHECKS.contains(name);
                    self.context.checks_members |= MEMBER_CHECKS.contains(name);
                    self.context.checks_version |= *name == "version_compare";
                    if CLASS_CHECKS.contains(name) || FUNCTION_CHECKS.contains(name) {
                        self.checked(&call.argument_list);
                    }
                }
            }
            Call::Method(call) => self.selected(call.object, &call.method),
            Call::NullSafeMethod(call) => self.selected(call.object, &call.method),
            Call::StaticMethod(call) => self.selected(call.class, &call.method),
        }
    }

    /// `list` の名前は、ないかもしれないと分かって書いている。
    fn checked(&mut self, list: &ArgumentList) {
        for argument in &list.arguments {
            match argument.value() {
                Expression::Literal(Literal::String(string)) => {
                    let value = text(string.value.unwrap_or(string.raw));
                    self.context.excused.insert(last(&value));
                }
                Expression::Access(Access::ClassConstant(access)) => {
                    if let Expression::Identifier(class) = access.class {
                        self.context.excused.insert(last(&written(class)));
                    }
                }
                Expression::Literal(_) => {}
                _ => self.context.checks_unknown = true,
            }
        }
    }

    fn selected(&mut self, object: &Expression, selector: &ClassLikeMemberSelector) {
        if let ClassLikeMemberSelector::Identifier(name) = selector {
            let start = TextRange::of(name).start;
            self.member(object, start);
            if is_made(object) {
                self.context.made.insert(start);
            }
        }
    }

    /// 前から 1 回評価しただけでは決まらない値を、`node` の中で使うか。
    fn varies(&self, node: Node) -> bool {
        match node {
            Node::DirectVariable(variable) => {
                let name = variable_name(variable);
                let start = TextRange::of(variable).start;
                if name == "this" {
                    return self.closures > 0;
                }
                if self.carried.iter().any(|carried| carried.contains(&name)) {
                    return true;
                }
                self.shared.iter().any(|(shared, _)| *shared == name)
                    || self
                        .loops
                        .iter()
                        .flatten()
                        .any(|(assigned, end)| *assigned == name && start < *end)
            }
            // ループの前の回で、入れ直していることがある。
            Node::Access(
                Access::Property(_) | Access::NullSafeProperty(_) | Access::StaticProperty(_),
            ) if !self.loops.is_empty() => true,
            _ => {
                let mut varies = false;
                node.visit_children(|child| varies = varies || self.varies(child));
                varies
            }
        }
    }

    /// `object` のメンバーの名前が `start` にある。
    fn member(&mut self, object: &Expression, start: u32) {
        if self.closures == 0 && self.shared.is_empty() && self.loops.iter().all(Vec::is_empty) {
            return;
        }
        let is_uncertain = match root(object) {
            Expression::Variable(Variable::Direct(variable)) => {
                let name = variable_name(variable);
                let is_reassigned =
                    |(assigned, end): &(String, u32)| *assigned == name && start < *end;
                self.closures > 0 && name == "this"
                    || self.shared.iter().any(|(shared, _)| *shared == name)
                    || self.loops.iter().flatten().any(is_reassigned)
            }
            Expression::Self_(_) | Expression::Static(_) | Expression::Parent(_) => {
                self.closures > 0
            }
            _ => false,
        };
        if is_uncertain {
            self.context.uncertain.insert(start);
        }
    }
}

/// メンバーをたどる式の、左の端。
fn root<'a>(mut expression: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        expression = match expression {
            Expression::Parenthesized(inner) => inner.expression,
            Expression::ArrayAccess(access) => access.array,
            Expression::Access(Access::Property(access)) => access.object,
            Expression::Access(Access::NullSafeProperty(access)) => access.object,
            Expression::Access(Access::StaticProperty(access)) => access.class,
            Expression::Access(Access::ClassConstant(access)) => access.class,
            Expression::Call(Call::Method(call)) => call.object,
            Expression::Call(Call::NullSafeMethod(call)) => call.object,
            Expression::Call(Call::StaticMethod(call)) => call.class,
            other => return other,
        };
    }
}

/// 代入する変数と、その式の終わり。関数とクロージャの中は、別の変数なので含まない。
fn assignments(node: Node, found: &mut Vec<(String, u32)>) {
    match node {
        Node::Closure(_) | Node::Function(_) | Node::AnonymousClass(_) => return,
        Node::Assignment(assignment) => {
            let end = assignment.span().end.offset;
            targets(Node::Expression(assignment.lhs), end, found);
        }
        Node::ForeachTarget(target) => targets(node, target.span().end.offset, found),
        _ => {}
    }
    node.visit_children(|child| assignments(child, found));
}

/// `new A` か。
fn is_made(object: &Expression) -> bool {
    match object {
        Expression::Parenthesized(inner) => is_made(inner.expression),
        Expression::Instantiation(new) => matches!(new.class, Expression::Identifier(_)),
        _ => false,
    }
}

/// `foreach` の受け取る変数のほかに、代入する変数。
fn carry(node: Node, found: &mut HashSet<String>) {
    match node {
        Node::Closure(_) | Node::Function(_) | Node::AnonymousClass(_) => return,
        Node::Assignment(assignment) => {
            let mut assigned = Vec::new();
            targets(Node::Expression(assignment.lhs), 0, &mut assigned);
            found.extend(assigned.into_iter().map(|(name, _)| name));
        }
        _ => {}
    }
    node.visit_children(|child| carry(child, found));
}

/// 代入の左辺の変数。
fn targets(node: Node, end: u32, found: &mut Vec<(String, u32)>) {
    match node {
        Node::DirectVariable(variable) => {
            let name = variable_name(variable);
            if !found.iter().any(|(other, _)| *other == name) {
                found.push((name, end));
            }
        }
        // `$a->b = 1` で、`$a` は変わらない。
        Node::Access(_) => {}
        _ => node.visit_children(|child| targets(child, end, found)),
    }
}
