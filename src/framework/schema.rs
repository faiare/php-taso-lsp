//! マイグレーションに書かれた、表への操作。
//!
//! 索引より下に置き、マイグレーションを要約するときに `up()` の構文だけを読む。読めない操作は飛ばす。

use std::cell::Cell;
use std::sync::Arc;

use foldhash::HashMap;
use mago_syntax::cst::{
    Access, Argument, ArgumentList, ArrayElement, BinaryOperator, Call, ClassLikeConstantSelector,
    ClassLikeMember, ClassLikeMemberSelector, Expression, ForeachTarget, IfBody, Literal,
    MethodBody, Property, PropertyItem, Statement, StringPart, UnaryPrefixOperator, Variable,
};

use super::naming::snake;
use crate::names::{NameScope, text, variable_name};

/// 表への操作。書かれた順に並べる。
#[derive(Debug, PartialEq)]
pub enum Operation {
    /// すでにあれば、作り直す。
    Create(Arc<str>),
    Drop(Arc<str>),
    Rename {
        from: Arc<str>,
        to: Arc<str>,
    },
    /// 列を足す。すでにあれば、定義を置き換える。
    Add {
        table: Arc<str>,
        column: Arc<str>,
        kind: ColumnKind,
    },
    Remove {
        table: Arc<str>,
        column: Arc<str>,
    },
    RenameColumn {
        table: Arc<str>,
        from: Arc<str>,
        to: Arc<str>,
    },
    When {
        condition: Condition,
        then: Vec<Operation>,
        otherwise: Vec<Operation>,
    },
    /// コールバックの中身。
    Block(Vec<Operation>),
    /// 囲む [`Self::Block`] か、`up()` を終える。
    Stop,
}

/// 操作を適用する時点の表で決まる条件。
#[derive(Debug, PartialEq)]
pub enum Condition {
    HasTable(Arc<str>),
    /// どの列もある。
    HasColumns(Arc<str>, Vec<Arc<str>>),
    Not(Box<Condition>),
    Both(Box<Condition>, Box<Condition>),
    Either(Box<Condition>, Box<Condition>),
}

/// 列の値として、PHP が受け取るもの。`tests/fixtures/schema/*.json` で確かめたもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnKind {
    Integer,
    Float,
    /// PostgreSQL では `bool`、MySQL と SQLite では `int`。
    Boolean,
    /// 日時と JSON も、変換しなければ文字列。
    String,
    /// データベースによって違うか、分からない。
    Unknown,
}

/// 表の列。足した順に並べる。
pub type Columns = Vec<(Arc<str>, ColumnKind)>;

/// 1 つのマイグレーションで読む文と値の数の上限。入れ子の `foreach` で終わらなくなるのを防ぐ。
const MAX_STEPS: usize = 100_000;

/// 組み立てた文字列の長さの上限。繰り返しつなぐと、倍々に長くなる。
const MAX_LENGTH: usize = 1_000;

/// 文と条件の入れ子の上限。
const MAX_DEPTH: usize = 32;

/// クラスがマイグレーションなら、`up()` の操作。
pub fn of_migration(
    parents: &[Arc<str>],
    members: &[ClassLikeMember],
    names: &NameScope,
) -> Option<Vec<Operation>> {
    if !parents.iter().any(|parent| parent.ends_with("Migration")) {
        return None;
    }
    let up = members.iter().find_map(|member| match member {
        ClassLikeMember::Method(method) if method.name.value.eq_ignore_ascii_case(b"up") => {
            Some(&method.body)
        }
        _ => None,
    })?;
    let MethodBody::Concrete(body) = up else {
        return None;
    };
    let mut reader = Reader {
        names,
        values: HashMap::default(),
        steps: Cell::new(0),
        depth: 0,
    };
    reader.members(members);
    let mut operations = Vec::new();
    reader.statements(body.statements.as_slice(), &mut operations);
    Some(operations)
}

/// 書かれたままで分かる値。
#[derive(Clone, Debug)]
enum Value {
    String(Arc<str>),
    /// キーは、書かれているときだけ持つ。
    List(Arc<[(Option<Value>, Value)]>),
    /// `Schema::connection(...)`。
    Schema,
    /// 表 `$table` の `Blueprint`。
    Blueprint(Arc<str>),
}

struct Reader<'a> {
    names: &'a NameScope,
    /// 変数（`$name`）、プロパティ（`this->name`）、定数（`::NAME`）。
    values: HashMap<String, Value>,
    steps: Cell<usize>,
    depth: usize,
}

impl Reader<'_> {
    fn members(&mut self, members: &[ClassLikeMember]) {
        for member in members {
            match member {
                ClassLikeMember::Constant(constant) => {
                    for item in &constant.items {
                        let name = format!("::{}", text(item.name.value));
                        self.set(name, item.value);
                    }
                }
                ClassLikeMember::Property(Property::Plain(property)) => {
                    for item in &property.items {
                        if let PropertyItem::Concrete(item) = item {
                            let name = format!("this->{}", variable_name(&item.variable));
                            self.set(name, item.value);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// 分からない値を入れたら、前の値も忘れる。
    fn set(&mut self, name: String, value: &Expression) {
        match self.value(value) {
            Some(value) => self.values.insert(name, value),
            None => self.values.remove(&name),
        };
    }

    /// 1 つ進む。上限に達していれば `false`。
    fn step(&self) -> bool {
        self.steps.set(self.steps.get() + 1);
        self.steps.get() <= MAX_STEPS
    }

    fn statements(&mut self, statements: &[Statement], found: &mut Vec<Operation>) {
        if self.depth >= MAX_DEPTH {
            return;
        }
        self.depth += 1;
        for statement in statements {
            if !self.step() {
                break;
            }
            self.statement(statement, found);
        }
        self.depth -= 1;
    }

    fn statement(&mut self, statement: &Statement, found: &mut Vec<Operation>) {
        match statement {
            Statement::Expression(statement) => self.expression(statement.expression, found),
            Statement::Return(r#return) => {
                if let Some(value) = r#return.value {
                    self.expression(value, found);
                }
                found.push(Operation::Stop);
            }
            Statement::Block(block) => self.statements(block.statements.as_slice(), found),
            Statement::Try(r#try) => self.statements(r#try.block.statements.as_slice(), found),
            Statement::If(r#if) => self.conditional(r#if.condition, &r#if.body, found),
            Statement::Foreach(foreach) => {
                let Some(Value::List(items)) = self.value(foreach.expression) else {
                    return;
                };
                for (at, (key, value)) in items.iter().enumerate() {
                    if !self.step() {
                        break;
                    }
                    if let ForeachTarget::KeyValue(target) = &foreach.target {
                        let key = key.clone();
                        let key = key.unwrap_or_else(|| Value::String(at.to_string().into()));
                        self.assign(target.key, Some(key));
                    }
                    self.assign(foreach.target.value(), Some(value.clone()));
                    self.statements(foreach.body.statements(), found);
                }
            }
            _ => {}
        }
    }

    /// 条件が分からなければ、どちらの枝も読まない。
    fn conditional(&mut self, condition: &Expression, body: &IfBody, found: &mut Vec<Operation>) {
        let mut branches = Vec::new();
        let mut otherwise = Vec::new();
        match body {
            IfBody::Statement(body) => {
                branches.push((condition, std::slice::from_ref(body.statement)));
                for clause in &body.else_if_clauses {
                    branches.push((clause.condition, std::slice::from_ref(clause.statement)));
                }
                if let Some(clause) = &body.else_clause {
                    self.statements(std::slice::from_ref(clause.statement), &mut otherwise);
                }
            }
            IfBody::ColonDelimited(body) => {
                branches.push((condition, body.statements.as_slice()));
                for clause in &body.else_if_clauses {
                    branches.push((clause.condition, clause.statements.as_slice()));
                }
                if let Some(clause) = &body.else_clause {
                    self.statements(clause.statements.as_slice(), &mut otherwise);
                }
            }
        }
        for (condition, statements) in branches.into_iter().rev() {
            let Some(condition) = self.condition(condition, 0) else {
                otherwise.clear();
                continue;
            };
            let mut then = Vec::new();
            self.statements(statements, &mut then);
            otherwise = vec![Operation::When {
                condition,
                then,
                otherwise,
            }];
        }
        found.append(&mut otherwise);
    }

    fn condition(&self, value: &Expression, depth: usize) -> Option<Condition> {
        if depth > MAX_DEPTH {
            return None;
        }
        match value {
            Expression::Parenthesized(inner) => self.condition(inner.expression, depth + 1),
            Expression::UnaryPrefix(unary)
                if matches!(unary.operator, UnaryPrefixOperator::Not(_)) =>
            {
                let inner = self.condition(unary.operand, depth + 1)?;
                Some(Condition::Not(Box::new(inner)))
            }
            Expression::Binary(binary) => {
                let join = match binary.operator {
                    BinaryOperator::And(_) => Condition::Both,
                    BinaryOperator::Or(_) => Condition::Either,
                    _ => return None,
                };
                let left = self.condition(binary.lhs, depth + 1)?;
                let right = self.condition(binary.rhs, depth + 1)?;
                Some(join(Box::new(left), Box::new(right)))
            }
            Expression::Call(call) => {
                let (method, arguments) = self.schema_call(call)?;
                let table = self.string(argument(arguments, 0)?)?;
                match &*method {
                    "hastable" => Some(Condition::HasTable(table)),
                    "hascolumn" | "hascolumns" => {
                        let columns = self.strings(argument(arguments, 1)?)?;
                        Some(Condition::HasColumns(table, columns))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn assign(&mut self, target: &Expression, value: Option<Value>) {
        match target {
            Expression::Variable(Variable::Direct(variable)) => {
                let name = text(variable.name);
                match value {
                    Some(value) => self.values.insert(name, value),
                    None => self.values.remove(&name),
                };
            }
            // `[$type, $length]`
            Expression::Array(array) => {
                for (at, element) in array.elements.iter().enumerate() {
                    if let ArrayElement::Value(element) = element {
                        let item = match &value {
                            Some(Value::List(items)) => items.get(at).cloned(),
                            _ => None,
                        };
                        // 入れ子の分け方は読まない。
                        if let Expression::Variable(_) = element.value {
                            self.assign(element.value, item.map(|(_, value)| value));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn expression(&mut self, value: &Expression, found: &mut Vec<Operation>) {
        match value {
            Expression::Assignment(assignment) if assignment.operator.is_assign() => {
                let value = self.value(assignment.rhs);
                self.assign(assignment.lhs, value);
                // `$column = $table->string('name');`
                if let Expression::Call(call) = assignment.rhs {
                    self.call(call, found);
                }
            }
            Expression::Call(call) => self.call(call, found),
            _ => {}
        }
    }

    fn call(&mut self, call: &Call, found: &mut Vec<Operation>) {
        if let Some((method, arguments)) = self.schema_call(call) {
            self.on_schema(&method, arguments, found);
            return;
        }
        // `$table->string('name')->nullable()->index()` の、最初の呼び出し。
        let mut first = call;
        while let Call::Method(call) = first {
            match call.object {
                Expression::Call(inner) => first = inner,
                Expression::Variable(_) => {
                    if let Some(Value::Blueprint(table)) = self.value(call.object)
                        && let Some(method) = self.selector(&call.method)
                    {
                        self.on_blueprint(&table, &method, &call.argument_list, found);
                    }
                    return;
                }
                _ => return,
            }
        }
        // `DB::transaction(function () { ... })`
        if let Call::StaticMethod(call) = call
            && self.is_class(call.class, "DB")
            && self.selector(&call.method).as_deref() == Some("transaction")
            && let Some(callback) = argument(&call.argument_list, 0)
        {
            self.callback(callback, None, found);
        }
    }

    /// `callback` の中身。`blueprint` は、最初の引数に渡るもの。
    fn callback(
        &mut self,
        callback: &Expression,
        blueprint: Option<&Arc<str>>,
        found: &mut Vec<Operation>,
    ) {
        let parameters = match callback {
            Expression::Closure(closure) => &closure.parameter_list,
            Expression::ArrowFunction(function) => &function.parameter_list,
            _ => return,
        };
        if let Some(table) = blueprint
            && let Some(parameter) = parameters.parameters.iter().next()
        {
            let name = text(parameter.variable.name);
            self.values.insert(name, Value::Blueprint(table.clone()));
        }
        match callback {
            Expression::Closure(closure) => {
                let mut inner = Vec::new();
                self.statements(closure.body.statements.as_slice(), &mut inner);
                found.push(Operation::Block(inner));
            }
            Expression::ArrowFunction(function) => self.expression(function.expression, found),
            _ => {}
        }
    }

    /// `Schema` のメソッド（小文字）と、その引数。
    fn schema_call<'b>(&self, call: &'b Call<'b>) -> Option<(String, &'b ArgumentList<'b>)> {
        let (method, arguments) = match call {
            Call::StaticMethod(call) if self.is_class(call.class, "Schema") => {
                (&call.method, &call.argument_list)
            }
            Call::Method(call) if matches!(self.value(call.object), Some(Value::Schema)) => {
                (&call.method, &call.argument_list)
            }
            _ => return None,
        };
        Some((self.selector(method)?, arguments))
    }

    /// ファサード `short` か、その別名。
    fn is_class(&self, class: &Expression, short: &str) -> bool {
        let Expression::Identifier(name) = class else {
            return false;
        };
        let name = self.names.class(name);
        name == short || name.strip_prefix("Illuminate\\Support\\Facades\\") == Some(short)
    }

    /// 小文字にしたメソッドの名前。
    fn selector(&self, method: &ClassLikeMemberSelector) -> Option<String> {
        let name = match method {
            ClassLikeMemberSelector::Identifier(name) => text(name.value),
            ClassLikeMemberSelector::Variable(Variable::Direct(variable)) => {
                self.known_string(&text(variable.name))?.to_string()
            }
            ClassLikeMemberSelector::Expression(selector) => {
                self.string(selector.expression)?.to_string()
            }
            _ => return None,
        };
        Some(name.to_ascii_lowercase())
    }

    fn on_schema(&mut self, method: &str, list: &ArgumentList, found: &mut Vec<Operation>) {
        let first = argument(list, 0);
        let table = first.and_then(|first| self.string(first));
        match (method, table) {
            ("withoutforeignkeyconstraints", _) => {
                if let Some(callback) = first {
                    self.callback(callback, None, found);
                }
            }
            ("create" | "table", Some(table)) => {
                if method == "create" {
                    found.push(Operation::Create(table.clone()));
                }
                if let Some(callback) = argument(list, 1) {
                    self.callback(callback, Some(&table), found);
                }
            }
            ("drop" | "dropifexists", Some(table)) => found.push(Operation::Drop(table)),
            ("rename", Some(from)) => {
                if let Some(to) = argument(list, 1).and_then(|to| self.string(to)) {
                    found.push(Operation::Rename { from, to });
                }
            }
            ("dropcolumns", Some(table)) => {
                let columns = argument(list, 1).and_then(|columns| self.strings(columns));
                remove(&table, columns.unwrap_or_default(), found);
            }
            ("whentablehascolumn" | "whentabledoesnthavecolumn", Some(table)) => {
                let column = argument(list, 1).and_then(|column| self.string(column));
                let (Some(column), Some(callback)) = (column, argument(list, 2)) else {
                    return;
                };
                let mut condition = Condition::HasColumns(table.clone(), vec![column]);
                if method == "whentabledoesnthavecolumn" {
                    condition = Condition::Not(Box::new(condition));
                }
                let mut then = Vec::new();
                self.callback(callback, Some(&table), &mut then);
                found.push(Operation::When {
                    condition,
                    then,
                    otherwise: Vec::new(),
                });
            }
            _ => {}
        }
    }

    /// `method` は小文字。
    fn on_blueprint(
        &mut self,
        table: &Arc<str>,
        method: &str,
        list: &ArgumentList,
        found: &mut Vec<Operation>,
    ) {
        let first = argument(list, 0);
        let mut add = |column: Arc<str>, kind| {
            found.push(Operation::Add {
                table: table.clone(),
                column,
                kind,
            });
        };
        if let Some((kind, default)) = column(method) {
            let name = match first {
                Some(first) => self.string(first),
                None => default.map(Arc::from),
            };
            if let Some(name) = name {
                add(name, kind);
            }
            return;
        }
        if let Some(prefix) = method.strip_suffix("morphs")
            && !prefix.starts_with("drop")
        {
            if let Some(name) = first.and_then(|first| self.string(first)) {
                let kind = match prefix {
                    "numeric" | "nullablenumeric" => ColumnKind::Integer,
                    "uuid" | "nullableuuid" | "ulid" | "nullableulid" => ColumnKind::String,
                    // `Builder::defaultMorphKeyType` で変わる。
                    _ => ColumnKind::Unknown,
                };
                add(format!("{name}_type").into(), ColumnKind::String);
                add(format!("{name}_id").into(), kind);
            }
            return;
        }
        match method {
            "timestamps"
            | "timestampstz"
            | "nullabletimestamps"
            | "nullabletimestampstz"
            | "datetimes" => {
                add("created_at".into(), ColumnKind::String);
                add("updated_at".into(), ColumnKind::String);
            }
            "foreignidfor" | "foreignuuidfor" | "foreignulidfor" => {
                if let Some(column) = self.foreign_key(list) {
                    add(column, ColumnKind::Unknown);
                }
            }
            "addcolumn" => {
                let name = argument(list, 1).and_then(|name| self.string(name));
                let r#type = first.and_then(|first| self.string(first));
                if let Some(name) = name {
                    let known = r#type.and_then(|r#type| column(&r#type.to_ascii_lowercase()));
                    add(name, known.map_or(ColumnKind::Unknown, |(kind, _)| kind));
                }
            }
            "dropcolumn" | "removecolumn" => {
                let columns = match list.arguments.len() {
                    0 | 1 => first.and_then(|first| self.strings(first)),
                    _ => list
                        .arguments
                        .iter()
                        .map(|a| self.string(a.value()))
                        .collect(),
                };
                remove(table, columns.unwrap_or_default(), found);
            }
            "dropconstrainedforeignid" => {
                remove(table, first.and_then(|first| self.string(first)), found);
            }
            "dropconstrainedforeignidfor" => remove(table, self.foreign_key(list), found),
            "droptimestamps" | "droptimestampstz" => {
                remove(table, ["created_at".into(), "updated_at".into()], found);
            }
            "dropsoftdeletes" | "dropsoftdeletestz" => {
                let column = match first {
                    Some(first) => self.string(first),
                    None => Some("deleted_at".into()),
                };
                remove(table, column, found);
            }
            "dropremembertoken" => remove(table, ["remember_token".into()], found),
            "dropmorphs" => {
                if let Some(name) = first.and_then(|first| self.string(first)) {
                    let columns = ["type", "id"].map(|end| format!("{name}_{end}").into());
                    remove(table, columns, found);
                }
            }
            "renamecolumn" => {
                let from = first.and_then(|first| self.string(first));
                let to = argument(list, 1).and_then(|to| self.string(to));
                if let (Some(from), Some(to)) = (from, to) {
                    found.push(Operation::RenameColumn {
                        table: table.clone(),
                        from,
                        to,
                    });
                }
            }
            "after" => {
                if let Some(callback) = argument(list, 1) {
                    self.callback(callback, Some(table), found);
                }
            }
            _ => {}
        }
    }

    /// `foreignIdFor(User::class)` の列。モデルの主キーは `id` とみなす。
    fn foreign_key(&self, list: &ArgumentList) -> Option<Arc<str>> {
        if let Some(column) = argument(list, 1) {
            return self.string(column);
        }
        let class = self.string(argument(list, 0)?)?;
        let short = class.rsplit('\\').next().unwrap_or(&class);
        Some(format!("{}_id", snake(short)).into())
    }

    fn known_string(&self, name: &str) -> Option<Arc<str>> {
        match self.values.get(name)? {
            Value::String(value) => Some(value.clone()),
            _ => None,
        }
    }

    fn string(&self, value: &Expression) -> Option<Arc<str>> {
        match self.value(value)? {
            Value::String(value) => Some(value),
            _ => None,
        }
    }

    /// 文字列か、文字列だけを並べた配列。
    fn strings(&self, value: &Expression) -> Option<Vec<Arc<str>>> {
        match self.value(value)? {
            Value::String(value) => Some(vec![value]),
            Value::List(items) => {
                let strings = items.iter().map(|(_, item)| match item {
                    Value::String(value) => Some(value.clone()),
                    _ => None,
                });
                strings.collect()
            }
            _ => None,
        }
    }

    fn value(&self, value: &Expression) -> Option<Value> {
        self.value_in(value, 0)
    }

    fn value_in(&self, value: &Expression, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH || !self.step() {
            return None;
        }
        let inner = |value| self.value_in(value, depth + 1);
        let string = |value| match inner(value)? {
            Value::String(value) => Some(value),
            _ => None,
        };
        match value {
            Expression::Literal(Literal::String(string)) => {
                Some(Value::String(text(string.value?).into()))
            }
            Expression::Literal(Literal::Integer(integer)) => {
                Some(Value::String(integer.value?.to_string().into()))
            }
            Expression::Parenthesized(value) => inner(value.expression),
            // 引数の中の `$column = 'deleted_at'`。
            Expression::Assignment(assignment) if assignment.operator.is_assign() => {
                inner(assignment.rhs)
            }
            Expression::Binary(binary) if binary.operator.is_concatenation() => {
                let (left, right) = (string(binary.lhs)?, string(binary.rhs)?);
                joined(format!("{left}{right}"))
            }
            Expression::CompositeString(composite) => {
                let mut whole = String::new();
                for part in composite.parts() {
                    match part {
                        StringPart::Literal(part) => {
                            whole.push_str(&text(part.value.unwrap_or(part.raw)));
                        }
                        StringPart::Expression(value) => whole.push_str(&string(value)?),
                        StringPart::BracedExpression(part) => {
                            whole.push_str(&string(part.expression)?);
                        }
                    }
                }
                joined(whole)
            }
            Expression::Variable(Variable::Direct(variable)) => {
                self.values.get(&text(variable.name)).cloned()
            }
            Expression::Array(array) => self.list(array.elements.iter(), depth),
            Expression::LegacyArray(array) => self.list(array.elements.iter(), depth),
            Expression::Access(Access::Property(access)) => {
                let (Expression::Variable(Variable::Direct(this)), property) =
                    (access.object, &access.property)
                else {
                    return None;
                };
                let ClassLikeMemberSelector::Identifier(name) = property else {
                    return None;
                };
                let name = format!("this->{}", text(name.value));
                (this.name == b"$this").then(|| self.values.get(&name).cloned())?
            }
            Expression::Access(Access::ClassConstant(access)) => {
                let ClassLikeConstantSelector::Identifier(constant) = &access.constant else {
                    return None;
                };
                match access.class {
                    Expression::Self_(_) | Expression::Static(_) => {
                        let name = format!("::{}", text(constant.value));
                        self.values.get(&name).cloned()
                    }
                    Expression::Identifier(name)
                        if constant.value.eq_ignore_ascii_case(b"class") =>
                    {
                        Some(Value::String(self.names.class(name).into()))
                    }
                    _ => None,
                }
            }
            Expression::Call(Call::StaticMethod(call))
                if self.is_class(call.class, "Schema")
                    && self.selector(&call.method).as_deref() == Some("connection") =>
            {
                Some(Value::Schema)
            }
            _ => None,
        }
    }

    fn list<'b>(
        &self,
        elements: impl Iterator<Item = &'b ArrayElement<'b>>,
        depth: usize,
    ) -> Option<Value> {
        let items = elements.filter_map(|element| match element {
            ArrayElement::KeyValue(element) => {
                let key = self.value_in(element.key, depth + 1);
                let value = self.value_in(element.value, depth + 1);
                Some(key.zip(value).map(|(key, value)| (Some(key), value)))
            }
            ArrayElement::Value(element) => {
                let value = self.value_in(element.value, depth + 1);
                Some(value.map(|value| (None, value)))
            }
            ArrayElement::Missing(_) => None,
            ArrayElement::Variadic(_) => Some(None),
        });
        Some(Value::List(items.collect::<Option<_>>()?))
    }
}

fn joined(whole: String) -> Option<Value> {
    (whole.len() <= MAX_LENGTH).then(|| Value::String(whole.into()))
}

/// 位置で渡した引数。
fn argument<'a>(list: &'a ArgumentList<'a>, at: usize) -> Option<&'a Expression<'a>> {
    match list.arguments.iter().nth(at)? {
        Argument::Positional(argument) if argument.ellipsis.is_none() => Some(argument.value),
        _ => None,
    }
}

fn remove(
    table: &Arc<str>,
    columns: impl IntoIterator<Item = Arc<str>>,
    found: &mut Vec<Operation>,
) {
    let removed = columns.into_iter().map(|column| Operation::Remove {
        table: table.clone(),
        column,
    });
    found.extend(removed);
}

/// 列を 1 つ足す `Blueprint` のメソッド（小文字）の、値の種類と、書かないときの名前。
fn column(method: &str) -> Option<(ColumnKind, Option<&'static str>)> {
    use ColumnKind::{Boolean, Float, Integer, String, Unknown};
    Some(match method {
        "id" => (Integer, Some("id")),
        "increments"
        | "integerincrements"
        | "tinyincrements"
        | "smallincrements"
        | "mediumincrements"
        | "bigincrements"
        | "integer"
        | "tinyinteger"
        | "smallinteger"
        | "mediuminteger"
        | "biginteger"
        | "unsignedinteger"
        | "unsignedtinyinteger"
        | "unsignedsmallinteger"
        | "unsignedmediuminteger"
        | "unsignedbiginteger"
        | "foreignid" => (Integer, None),
        "boolean" => (Boolean, None),
        "char" | "string" | "tinytext" | "text" | "mediumtext" | "longtext" | "enum" | "json"
        | "jsonb" | "date" | "datetime" | "datetimetz" | "time" | "timetz" | "timestamp"
        | "timestamptz" | "foreignuuid" | "foreignulid" => (String, None),
        "uuid" => (String, Some("uuid")),
        "ulid" => (String, Some("ulid")),
        "ipaddress" => (String, Some("ip_address")),
        "macaddress" => (String, Some("mac_address")),
        "softdeletes" | "softdeletestz" | "softdeletesdatetime" => (String, Some("deleted_at")),
        "remembertoken" => (String, Some("remember_token")),
        "float" | "double" | "unsignedfloat" | "unsigneddouble" => (Float, None),
        // `decimal` は、SQLite では `float`、ほかでは `string`。`year` は、MySQL では `string`、ほかでは
        // `int`。`binary` は、PostgreSQL ではリソース。
        "decimal" | "unsigneddecimal" | "year" | "binary" | "set" | "geometry" | "geography"
        | "point" | "linestring" | "polygon" | "geometrycollection" | "multipoint"
        | "multilinestring" | "multipolygon" | "computed" | "vector" | "tsvector" | "rawcolumn" => {
            (Unknown, None)
        }
        _ => return None,
    })
}
