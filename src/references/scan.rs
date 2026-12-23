//! 1 つのファイルから、記号の参照を集める。
//!
//! 推論が評価しない場所の名前も漏らさないように、同じ名前の場所は構文木から集め、指すものを推論の結果で
//! 確かめる。

use std::collections::HashMap;

use mago_span::HasSpan;
use mago_syntax::cst::{
    AnonymousClass, Argument, ArgumentList, ClassLikeConstantSelector, ClassLikeMember,
    ClassLikeMemberSelector, Expression, FullyQualifiedIdentifier, Identifier, LiteralString,
    LocalIdentifier, Method, Node, PartialArgument, PartialArgumentList, Program, Property,
    TraitUse, TraitUseAdaptation, TraitUseMethodReference, TraitUseSpecification, TriviaKind, Use,
    UseItem, UseItems, UseType, Variable,
};

use super::documented::{Documented, Named, documented};
use super::target::{Member, MemberKind, Reach, Target, receivers, short};
use super::variables::{braced_name, string_content};
use crate::index::{Index, is_word_byte};
use crate::infer::{Observer, Symbol, analyze};
use crate::names::{NameScope, text, variable_name, written};
use crate::parse::TextRange;
use crate::types::Type;

/// 推論が無名クラスに付ける名前。
const ANONYMOUS: &str = "class@anonymous";
const CONSTRUCTOR: &str = "__construct";

#[derive(Debug, Default)]
pub(crate) struct Hits {
    /// 確かな参照の、名前だけの範囲。
    pub references: Vec<TextRange>,
    /// 参照のうち、別名で書いたもの。
    pub aliased: Vec<TextRange>,
    /// 無名クラスでの、上書きの宣言。
    pub overrides: Vec<TextRange>,
    /// 同じ名前だが、持ち主が分からないもの。
    pub maybe: Vec<TextRange>,
    /// トレイトのメソッドに、`as` で付けた別名。
    pub aliases: Vec<String>,
    /// 改名した後の名前を、別の意味で使っている場所。
    pub taken: Vec<TextRange>,
}

/// 推論の答え。
#[derive(Default)]
struct Answers {
    types: HashMap<TextRange, Type>,
    symbols: HashMap<TextRange, Symbol>,
}

impl Observer for Answers {
    fn expression(&mut self, range: TextRange, r#type: &Type) {
        self.types.insert(range, r#type.clone());
    }

    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        if let Some(symbol) = symbol {
            self.symbols.insert(range, symbol.clone());
        }
    }
}

/// `new_name` は、改名した後の名前。クラスと関数の名前の重なりを調べる。
pub(crate) fn scan(
    program: &Program,
    index: &Index,
    target: &Target,
    new_name: Option<&str>,
) -> Hits {
    let mut answers = Answers::default();
    analyze(program, index, &mut answers);
    let mut scanner = Scanner {
        source: program.source_text,
        index,
        answers: &answers,
        target,
        new_name,
        block: Block::default(),
        blocks: Vec::new(),
        anonymous: Vec::new(),
        strings: Vec::new(),
        hits: Hits::default(),
    };
    Node::Program(program).visit_children(|child| scanner.visit(child));
    scanner.close_block();
    scanner.known_strings();
    scanner.documented(program);
    scanner.hits
}

/// 名前空間 1 つの中の、名前の解決。
#[derive(Default)]
struct Block {
    start: u32,
    names: NameScope,
    /// 探す記号に `as` で付けた別名。
    aliases: Vec<String>,
}

struct Scanner<'a> {
    source: &'a [u8],
    index: &'a Index,
    answers: &'a Answers,
    target: &'a Target,
    new_name: Option<&'a str>,
    block: Block,
    /// 読み終えた名前空間。
    blocks: Vec<Block>,
    /// 囲んでいる無名クラスの、直接の祖先の名前。
    anonymous: Vec<Vec<String>>,
    /// 探す名前を含む文字列の、中身の範囲。ソースの順。
    strings: Vec<TextRange>,
    hits: Hits,
}

/// メンバーの使い方。
struct Access<'a, 'b> {
    kind: MemberKind,
    /// `->` か `::` の左。
    receiver: &'b Expression<'a>,
    name: TextRange,
    written: String,
}

impl Scanner<'_> {
    fn visit(&mut self, node: Node) {
        match node {
            Node::Namespace(namespace) => {
                let outer = std::mem::replace(
                    &mut self.block,
                    Block {
                        start: TextRange::of(namespace).start,
                        names: NameScope::of(namespace),
                        aliases: Vec::new(),
                    },
                );
                Node::NamespaceBody(&namespace.body).visit_children(|child| self.visit(child));
                self.close_block();
                self.block = outer;
                return;
            }
            Node::Use(r#use) => return self.imports(r#use),
            Node::Class(class) => self.declares(&class.name),
            Node::Interface(class) => self.declares(&class.name),
            Node::Trait(class) => self.declares(&class.name),
            Node::Enum(class) => self.declares(&class.name),
            Node::AnonymousClass(class) => return self.anonymous_class(class),
            Node::TraitUse(r#use) => self.trait_use(r#use),
            Node::Identifier(name) => return self.class_name(name),
            // 定数の名前は、クラスの名前ではない。
            Node::ConstantAccess(constant) => return self.constant(&constant.name),
            Node::LiteralString(string) => self.string(string),
            // `"${name}"` の名前は、クラスの名前ではない。
            Node::IndirectVariable(variable) if braced_name(variable).is_some() => {
                if let Expression::ArrayAccess(access) = variable.expression {
                    self.visit(Node::Expression(access.index));
                }
                return;
            }
            Node::Attribute(attribute) => {
                let class = self.block.names.class(&attribute.name);
                let names = attribute.argument_list.iter().flat_map(partially_named);
                self.passed(names, CONSTRUCTOR, |this, member| {
                    this.reach(member, &class, MemberKind::Method)
                });
            }
            Node::Instantiation(new) => {
                let names = new.argument_list.iter().flat_map(named);
                self.passed(names, CONSTRUCTOR, |this, member| match new.class {
                    // 推論が評価しない場所でも、書かれたクラスの名前は分かる。
                    Expression::Identifier(name) => {
                        let class = this.block.names.class(name);
                        this.reach(member, &class, MemberKind::Method)
                    }
                    _ => this.reach_type(member, TextRange::of(new), MemberKind::Method),
                });
            }
            Node::FunctionCall(call) => {
                self.function(call.function, named(&call.argument_list));
                self.visit(Node::ArgumentList(&call.argument_list));
                return;
            }
            Node::FunctionPartialApplication(call) => {
                self.function(call.function, partially_named(&call.argument_list));
                self.visit(Node::PartialArgumentList(&call.argument_list));
                return;
            }
            _ => self.member_node(&node),
        }
        node.visit_children(|child| self.visit(child));
    }

    fn close_block(&mut self) {
        self.blocks.push(std::mem::take(&mut self.block));
    }

    fn found(&mut self, range: TextRange, reach: Reach) {
        match reach {
            Reach::Certain => self.hits.references.push(range),
            Reach::Maybe => self.hits.maybe.push(range),
            Reach::Not => {}
        }
    }

    /// `name` が、改名した後の名前と重なるなら覚える。
    fn occupies(&mut self, name: &str, range: TextRange) {
        if self
            .new_name
            .is_some_and(|new| self.target.same_name(new, name))
        {
            self.hits.taken.push(range);
        }
    }

    /// `written` が、探す記号に `as` で付けた別名か。
    fn is_alias(&self, block: &Block, written: &str) -> bool {
        let mut aliases = block.aliases.iter();
        aliases.any(|alias| self.target.same_name(alias, written))
    }

    // クラスの名前。

    fn declares(&mut self, name: &LocalIdentifier) {
        let short = text(name.value);
        if let Target::Class(class) = self.target
            && !class.eq_ignore_ascii_case(&self.block.names.qualify(&short))
        {
            self.occupies(&short, TextRange::of(name));
        }
    }

    fn class_name(&mut self, name: &Identifier) {
        let Target::Class(_) = self.target else {
            return;
        };
        let written = written(name);
        let range = last(name, &written);
        let found = self.answers.symbols.get(&range);
        if matches!(found, Some(Symbol::Class(class)) if self.target.is_named(class)) {
            let aliased =
                matches!(name, Identifier::Local(_)) && self.is_alias(&self.block, &written);
            if aliased {
                self.hits.aliased.push(range);
            } else {
                self.hits.references.push(range);
            }
        } else if !matches!(name, Identifier::FullyQualified(_)) {
            let first = written.split('\\').next().unwrap_or(&written);
            self.occupies(first, TextRange::of(name));
        }
    }

    fn imports(&mut self, r#use: &Use) {
        self.block.names.import(r#use);
        match &r#use.items {
            UseItems::Sequence(list) => {
                list.items
                    .iter()
                    .for_each(|item| self.import(None, None, item));
            }
            UseItems::TypedSequence(list) => {
                let kind = Some(&list.r#type);
                list.items
                    .iter()
                    .for_each(|item| self.import(kind, None, item));
            }
            UseItems::TypedList(list) => {
                let kind = Some(&list.r#type);
                let prefix = Some(&list.namespace);
                list.items
                    .iter()
                    .for_each(|item| self.import(kind, prefix, item));
            }
            UseItems::MixedList(list) => {
                let prefix = Some(&list.namespace);
                for item in &list.items {
                    self.import(item.r#type.as_ref(), prefix, &item.item);
                }
            }
        }
    }

    fn import(&mut self, kind: Option<&UseType>, prefix: Option<&Identifier>, item: &UseItem) {
        let name = written(&item.name);
        let range = last(&item.name, &name);
        let full = prefix.map_or(name.clone(), |p| format!("{}\\{name}", written(p)));
        let same = match (self.target, kind) {
            // 別名のクラス（`use DB;`）は、推論の答えで分かる。
            (Target::Class(_), None) => {
                let found = self.answers.symbols.get(&range);
                self.target.is_named(&full)
                    || matches!(found, Some(Symbol::Class(class)) if self.target.is_named(class))
            }
            (Target::Function(_), Some(UseType::Function(_)))
            | (Target::GlobalConstant(_), Some(UseType::Const(_))) => self.target.is_named(&full),
            _ => return,
        };
        if same {
            self.hits.references.push(range);
            if let Some(alias) = &item.alias {
                self.block.aliases.push(text(alias.identifier.value));
            }
        } else {
            match &item.alias {
                Some(alias) => {
                    let name = text(alias.identifier.value);
                    self.occupies(&name, TextRange::of(&alias.identifier));
                }
                None => self.occupies(short(&name), range),
            }
        }
    }

    // docblock。

    fn documented(&mut self, program: &Program) {
        if matches!(self.target, Target::Argument { .. }) {
            return;
        }
        let words: Vec<&str> = [Some(self.target.name()), self.new_name]
            .into_iter()
            .flatten()
            .collect();
        let names = documented(program, |docblock| {
            words.iter().any(|word| mentions(docblock.value, word))
        });
        let mut maybe = Vec::new();
        for name in &names {
            let reach = match (self.target, &name.named) {
                (Target::Class(_), Named::Class(full)) => self.documented_class(name, full),
                (Target::Member(member), Named::Member { class, name, kind })
                    if member.kind.same_name(&member.name, name) =>
                {
                    self.documented_member(member, class, *kind)
                }
                (
                    Target::Member(member),
                    Named::Call {
                        class: Some(class),
                        name,
                        ..
                    },
                ) if member.kind == MemberKind::Method
                    && member.kind.same_name(&member.name, name) =>
                {
                    self.reach(member, class, member.kind).at_most_maybe()
                }
                (Target::Function(_), Named::Call { functions, .. }) => {
                    let is = functions.iter().any(|name| self.target.is_named(name));
                    if is { Reach::Maybe } else { Reach::Not }
                }
                _ => Reach::Not,
            };
            match reach {
                Reach::Certain if name.is_certain => {
                    if self.is_documented_alias(name) {
                        self.hits.aliased.push(name.range);
                    } else {
                        self.hits.references.push(name.range);
                    }
                }
                Reach::Certain if self.is_documented_alias(name) => {}
                Reach::Certain | Reach::Maybe => maybe.push(name.range),
                Reach::Not => {}
            }
        }
        if let Target::Class(class) = self.target {
            self.described(program, class, &mut maybe);
        }
        // タグと文章の両方で読んだものは、タグとして扱う。
        let known = |range: &TextRange| {
            self.hits.references.contains(range) || self.hits.aliased.contains(range)
        };
        maybe.retain(|range| !known(range));
        self.hits.maybe.extend(maybe);
    }

    fn documented_class(&mut self, name: &Documented, full: &str) -> Reach {
        let class = self.index.class(full);
        if self
            .target
            .is_named(class.map_or(full, |class| &class.name))
        {
            return Reach::Certain;
        }
        // 改名した後の名前を書いているなら、別のものを指すようになる。
        if name.is_certain && name.written == name.range {
            self.occupies(short(full), name.range);
        }
        Reach::Not
    }

    fn documented_member(&self, member: &Member, class: &str, kind: Option<MemberKind>) -> Reach {
        let reach = self.reach(member, class, member.kind);
        match kind {
            Some(kind) if kind == member.kind => reach,
            Some(_) => Reach::Not,
            // `Foo::bar` だけでは、同じ名前のメソッドと定数を見分けられない。
            None => {
                let other = match member.kind {
                    MemberKind::Method => Some(MemberKind::Constant),
                    MemberKind::Constant => Some(MemberKind::Method),
                    MemberKind::Property => None,
                };
                let told_apart =
                    other.is_some_and(|k| k.owner(self.index, class, &member.name).is_none());
                if told_apart {
                    reach
                } else {
                    reach.at_most_maybe()
                }
            }
        }
    }

    /// 探すクラスに `as` で付けた別名で書いたものか。
    fn is_documented_alias(&self, name: &Documented) -> bool {
        let Named::Class(_) = name.named else {
            return false;
        };
        let written = self.block_at(name.range.start).is_some_and(|block| {
            let source = &self.source[name.range.start as usize..name.range.end as usize];
            self.is_alias(block, &text(source))
        });
        written && name.written == name.range
    }

    /// `position` を含む、読み終えた名前空間。
    fn block_at(&self, position: u32) -> Option<&Block> {
        let before = self.blocks.iter().filter(|block| block.start <= position);
        before.max_by_key(|block| block.start)
    }

    /// 文章の中の、同じクラスを指すように読める名前。
    fn described(&self, program: &Program, class: &str, found: &mut Vec<TextRange>) {
        for trivia in &program.trivia {
            if trivia.kind != TriviaKind::DocBlockComment {
                continue;
            }
            let start = TextRange::of(trivia).start;
            let Some(block) = self.block_at(start) else {
                continue;
            };
            let mut at = start as usize;
            for word in trivia.value.split(|b| !is_word_byte(*b) && *b != b'\\') {
                let end = at + word.len();
                let span = trivia.span;
                let name = if word.starts_with(b"\\") {
                    Identifier::FullyQualified(FullyQualifiedIdentifier { span, value: word })
                } else {
                    Identifier::Local(LocalIdentifier { span, value: word })
                };
                let last = name.last_segment();
                // 文章の中の、小文字の単語は除く。
                if last == short(class).as_bytes()
                    && !self.is_alias(block, &text(word))
                    && block.names.class(&name).eq_ignore_ascii_case(class)
                {
                    found.push(TextRange::at(end - last.len(), last.len()));
                }
                at = end + 1;
            }
        }
    }

    // 関数の呼び出しと、クラスの外の定数。

    fn function<'b>(
        &mut self,
        function: &Expression,
        arguments: impl Iterator<Item = &'b LocalIdentifier<'b>>,
    ) {
        let Expression::Identifier(name) = function else {
            return self.visit(Node::Expression(function));
        };
        let candidates = self.block.names.function(name);
        let called = candidates.iter().find_map(|name| self.index.function(name));
        let is = |target: &Target| called.is_some_and(|f| target.is_named(&f.name));
        match self.target {
            Target::Function(target) => {
                let index = self.index;
                self.global(name, target, is(self.target), |name| {
                    index.function(name).is_some()
                });
            }
            Target::Argument { function, name } if is(function) => {
                let same = arguments.filter(|written| written.value == name.as_bytes());
                self.hits.references.extend(same.map(TextRange::of));
            }
            _ => {}
        }
    }

    fn constant(&mut self, name: &Identifier) {
        let Target::GlobalConstant(target) = self.target else {
            return;
        };
        let index = self.index;
        let candidates = self.block.names.constant(name);
        let mut candidates = candidates.iter();
        let used = candidates.find_map(|name| index.constants(name).next());
        let is = used.is_some_and(|(_, constant)| self.target.is_named(&constant.name));
        self.global(name, target, is, |name| {
            index.constants(name).next().is_some()
        });
    }

    /// 関数か定数を使った場所。`is` は、完全な名前が `target` の、探す記号か。
    fn global(&mut self, name: &Identifier, target: &str, is: bool, exists: impl Fn(&str) -> bool) {
        let written = written(name);
        let range = last(name, &written);
        let local = matches!(name, Identifier::Local(_));
        if !is {
            if local {
                self.occupies(&written, range);
            }
            return;
        }
        if local && self.is_alias(&self.block, &written) {
            self.hits.aliased.push(range);
            return;
        }
        self.hits.references.push(range);
        // 名前空間を書かない名前は、同じ名前空間に宣言があれば、外のものより先にそちらを指す。
        if let Some(new) = self.new_name
            && local
            && !target.contains('\\')
        {
            let nearer = self.block.names.qualify(new);
            if nearer != new && exists(&nearer) {
                self.hits.taken.push(range);
            }
        }
    }

    // クラスのメンバー。

    fn member_node(&mut self, node: &Node) {
        use MemberKind::{Constant, Property};
        match node {
            Node::MethodCall(call) => {
                self.method_call(call.object, &call.method, named(&call.argument_list));
            }
            Node::NullSafeMethodCall(call) => {
                self.method_call(call.object, &call.method, named(&call.argument_list));
            }
            Node::StaticMethodCall(call) => {
                self.method_call(call.class, &call.method, named(&call.argument_list));
            }
            Node::MethodPartialApplication(call) => {
                self.method_call(
                    call.object,
                    &call.method,
                    partially_named(&call.argument_list),
                );
            }
            Node::StaticMethodPartialApplication(call) => {
                self.method_call(
                    call.class,
                    &call.method,
                    partially_named(&call.argument_list),
                );
            }
            Node::PropertyAccess(access) => {
                self.selected(Property, access.object, &access.property);
            }
            Node::NullSafePropertyAccess(access) => {
                self.selected(Property, access.object, &access.property);
            }
            Node::StaticPropertyAccess(access) => {
                if let Variable::Direct(variable) = &access.property {
                    let written = variable_name(variable);
                    self.access(&Access {
                        kind: Property,
                        receiver: access.class,
                        name: TextRange::of(variable).last(written.len()),
                        written,
                    });
                }
            }
            Node::ClassConstantAccess(access) => {
                if let ClassLikeConstantSelector::Identifier(name) = &access.constant {
                    self.access(&Access {
                        kind: Constant,
                        receiver: access.class,
                        name: TextRange::of(name),
                        written: text(name.value),
                    });
                }
            }
            _ => {}
        }
    }

    fn selected(
        &mut self,
        kind: MemberKind,
        receiver: &Expression,
        selector: &ClassLikeMemberSelector,
    ) {
        if let ClassLikeMemberSelector::Identifier(name) = selector {
            self.access(&Access {
                kind,
                receiver,
                name: TextRange::of(name),
                written: text(name.value),
            });
        }
    }

    fn method_call<'b>(
        &mut self,
        receiver: &Expression,
        selector: &ClassLikeMemberSelector,
        arguments: impl Iterator<Item = &'b LocalIdentifier<'b>>,
    ) {
        if let ClassLikeMemberSelector::Identifier(name) = selector {
            let access = Access {
                kind: MemberKind::Method,
                receiver,
                name: TextRange::of(name),
                written: text(name.value),
            };
            self.access(&access);
            self.passed(arguments, &access.written, |this, member| {
                this.judge(member, &access)
            });
        }
    }

    fn access(&mut self, access: &Access) {
        if let Target::Member(member) = self.target
            && member.kind.same_name(&member.name, &access.written)
            // メソッドをプロパティのように読む仕組み（`__get`）があるので、持ち主しだいで含める。
            && (member.kind == access.kind
                || (member.kind, access.kind) == (MemberKind::Method, MemberKind::Property))
        {
            self.found(access.name, self.judge(member, access));
        }
    }

    fn judge(&self, member: &Member, access: &Access) -> Reach {
        if let Some(symbol) = self.answers.symbols.get(&access.name) {
            if member.is(symbol) {
                return Reach::Certain;
            }
            // 探す宣言と同じ名前なら、別のクラスのもの。
            let aliased = matches!(symbol, Symbol::Method { name, .. }
                if !name.eq_ignore_ascii_case(&access.written) && !member.is_declared_as(name));
            if !aliased {
                return Reach::Not;
            }
        }
        // 推論が評価しない場所でも、書かれたクラスの名前は分かる。
        match access.receiver {
            Expression::Identifier(name) => {
                self.reach(member, &self.block.names.class(name), access.kind)
            }
            receiver => self.reach_type(member, TextRange::of(receiver), access.kind),
        }
    }

    fn reach_type(&self, member: &Member, value: TextRange, kind: MemberKind) -> Reach {
        let classes = self.answers.types.get(&value).and_then(receivers);
        classes.map_or(Reach::Maybe, |classes| {
            Reach::any(classes.iter().map(|class| self.reach(member, class, kind)))
        })
    }

    fn reach(&self, member: &Member, class: &str, kind: MemberKind) -> Reach {
        match self.anonymous.last() {
            Some(ancestors) if class == ANONYMOUS => {
                let each = ancestors
                    .iter()
                    .map(|class| self.reach(member, class, kind));
                strongest(each)
            }
            _ => member.reach(self.index, class, kind),
        }
    }

    fn anonymous_class(&mut self, class: &AnonymousClass) {
        let extended = class.extends.iter().flat_map(|e| e.types.iter());
        let implemented = class.implements.iter().flat_map(|i| i.types.iter());
        let used = class.members.iter().filter_map(|member| match member {
            ClassLikeMember::TraitUse(r#use) => Some(r#use.trait_names.iter()),
            _ => None,
        });
        let ancestors: Vec<String> = extended
            .chain(implemented)
            .chain(used.flatten())
            .map(|name| self.block.names.class(name))
            .collect();
        self.anonymous.push(ancestors);
        let arguments = class.argument_list.iter().flat_map(partially_named);
        self.passed(arguments, CONSTRUCTOR, |this, member| {
            this.reach(member, ANONYMOUS, MemberKind::Method)
        });
        if let Target::Member(member) = self.target {
            let mut declared = Vec::new();
            class
                .members
                .iter()
                .for_each(|item| declarations(item, member.kind, &mut declared));
            for (name, range) in declared {
                if member.kind.same_name(&member.name, &name) {
                    match self.reach(member, ANONYMOUS, member.kind) {
                        Reach::Certain => self.hits.overrides.push(range),
                        Reach::Maybe => self.hits.maybe.push(range),
                        Reach::Not => {}
                    }
                }
            }
        }
        Node::AnonymousClass(class).visit_children(|child| self.visit(child));
        self.anonymous.pop();
    }

    /// `use A, B { A::foo insteadof B; foo as bar; }` のメソッドの名前。
    fn trait_use(&mut self, r#use: &TraitUse) {
        let (Target::Member(member), TraitUseSpecification::Concrete(body)) =
            (self.target, &r#use.specification)
        else {
            return;
        };
        let same = |name: &LocalIdentifier, expected: &Member| {
            let name = text(name.value);
            expected.kind == MemberKind::Method && expected.name.eq_ignore_ascii_case(&name)
        };
        // 別名を探しているときも、もとのメソッドは宣言の名前で書いてある。
        let original = member.original();
        let matches = |name: &LocalIdentifier| same(name, &original);
        for adaptation in &body.adaptations {
            let (absolute, local, alias) = match adaptation {
                TraitUseAdaptation::Precedence(rule) => (Some(&rule.method_reference), None, None),
                TraitUseAdaptation::Alias(rule) => match &rule.method_reference {
                    TraitUseMethodReference::Absolute(name) => {
                        (Some(name), None, rule.alias.as_ref())
                    }
                    TraitUseMethodReference::Identifier(name) => {
                        (None, Some(name), rule.alias.as_ref())
                    }
                },
            };
            let mut reach = Reach::Not;
            if let Some(name) = absolute.filter(|name| matches(&name.method_name)) {
                let class = self.block.names.class(&name.trait_name);
                reach = self.reach(&original, &class, MemberKind::Method);
                self.found(TextRange::of(&name.method_name), reach);
            }
            if let Some(name) = local.filter(|name| matches(name)) {
                let traits = r#use.trait_names.iter();
                let classes = traits.map(|name| self.block.names.class(name));
                reach = strongest(classes.map(|c| self.reach(&original, &c, MemberKind::Method)));
                self.found(TextRange::of(name), reach);
            }
            let Some(alias) = alias else {
                continue;
            };
            if reach != Reach::Not {
                self.hits.aliases.push(text(alias.value));
            }
            if same(alias, member) {
                // 同じ名前の別名（`T::foo as foo`）のほかは、別名の宣言で、使った場所ではない。別の
                // メソッドに付けた名前でも、親の宣言を上書きしていることがある。
                let uses = reach == Reach::Certain && same(alias, &original);
                let reach = if uses { reach } else { Reach::Maybe };
                self.found(TextRange::of(alias), reach);
            }
        }
    }

    // 名前付き引数。

    /// `called` を呼ぶときに書いた、引数の名前。
    fn passed<'b>(
        &mut self,
        arguments: impl Iterator<Item = &'b LocalIdentifier<'b>>,
        called: &str,
        reach: impl Fn(&Self, &Member) -> Reach,
    ) {
        if let Target::Argument { function, name } = self.target
            && let Target::Member(member) = &**function
            && member.name.eq_ignore_ascii_case(called)
        {
            for argument in arguments.filter(|written| written.value == name.as_bytes()) {
                self.found(TextRange::of(argument), reach(self, member));
            }
        }
    }

    // 文字列。

    /// 推論がメソッドの名前と分かった文字列は、確かな参照か、別のもの。
    fn known_strings(&mut self) {
        let Target::Member(member) = self.target else {
            return;
        };
        if self.strings.is_empty() {
            return;
        }
        for (range, symbol) in &self.answers.symbols {
            let after = self.strings.partition_point(|s| s.start <= range.start);
            let string = after.checked_sub(1).map(|at| self.strings[at]);
            let length = (range.end - range.start) as usize;
            if length != member.name.len() || string.is_none_or(|s| range.end > s.end) {
                continue;
            }
            self.hits.maybe.retain(|maybe| maybe != range);
            if member.is(symbol) {
                self.hits.references.push(*range);
            }
        }
    }

    /// 文字列は、名前として使われるか分からないので、確かな参照とはしない。
    fn string(&mut self, string: &LiteralString) {
        let Some((content, range)) = string_content(string) else {
            return;
        };
        let value = text(string.value.unwrap_or(content));
        if mentions(value.as_bytes(), self.target.name()) {
            self.strings.push(range);
        }
        // `Foo::bar` と `Foo@bar`。
        let split = value.split_once("::").or_else(|| value.split_once('@'));
        let class = split.map_or(&*value, |(class, _)| class);
        let class = class.trim_start_matches('\\');
        let name = self.target.name();
        let end = match self.target {
            Target::Class(full) if full.eq_ignore_ascii_case(class) => {
                let member = split.map_or(0, |(class, _)| value.len() - class.len());
                content.len().checked_sub(member)
            }
            Target::Function(_) | Target::GlobalConstant(_)
                if self.target.is_named(class) && split.is_none() =>
            {
                Some(content.len())
            }
            Target::Member(member) => {
                let written = split.map_or(&*value, |(_, name)| name.trim_start_matches('$'));
                let unrelated =
                    split.is_some_and(|_| self.reach(member, class, member.kind) == Reach::Not);
                // 定数の名前だけを書いた文字列は、定数を指さない。
                let alone = member.kind == MemberKind::Constant && split.is_none();
                (member.kind.same_name(&member.name, written) && !unrelated && !alone)
                    .then_some(content.len())
            }
            _ => None,
        };
        if let Some(start) = end.and_then(|end| end.checked_sub(name.len())) {
            let start = range.start as usize + start;
            self.hits.maybe.push(TextRange::at(start, name.len()));
        }
    }
}

/// `text` に `word` があるか。大文字と小文字は区別しない。
fn mentions(text: &[u8], word: &str) -> bool {
    let mut windows = text.windows(word.len());
    windows.any(|window| window.eq_ignore_ascii_case(word.as_bytes()))
}

/// 祖先のどれかから受け継ぐもの。1 つでも確かなら確か。
fn strongest(each: impl Iterator<Item = Reach>) -> Reach {
    let each: Vec<Reach> = each.collect();
    [Reach::Certain, Reach::Maybe]
        .into_iter()
        .find(|reach| each.contains(reach))
        .unwrap_or(Reach::Not)
}

/// 名前空間を除いた、最後の部分の範囲。
fn last(name: &impl HasSpan, written: &str) -> TextRange {
    TextRange::of(name).last(short(written).len())
}

/// 名前付き引数の名前。
fn named<'a>(list: &'a ArgumentList<'a>) -> impl Iterator<Item = &'a LocalIdentifier<'a>> {
    list.arguments.iter().filter_map(|argument| match argument {
        Argument::Named(argument) => Some(&argument.name),
        Argument::Positional(_) => None,
    })
}

fn partially_named<'a>(
    list: &'a PartialArgumentList<'a>,
) -> impl Iterator<Item = &'a LocalIdentifier<'a>> {
    list.arguments.iter().filter_map(|argument| match argument {
        PartialArgument::Named(argument) => Some(&argument.name),
        PartialArgument::NamedPlaceholder(argument) => Some(&argument.name),
        _ => None,
    })
}

/// 無名クラスのメンバー 1 つが宣言する名前。
fn declarations(member: &ClassLikeMember, kind: MemberKind, found: &mut Vec<(String, TextRange)>) {
    let mut add = |name: &LocalIdentifier| found.push((text(name.value), TextRange::of(name)));
    match (member, kind) {
        (ClassLikeMember::Method(method), MemberKind::Method) => add(&method.name),
        (ClassLikeMember::Constant(constant), MemberKind::Constant) => {
            constant.items.iter().for_each(|item| add(&item.name));
        }
        (ClassLikeMember::Property(property), MemberKind::Property) => {
            let items = match property {
                Property::Plain(property) => property.items.as_slice(),
                Property::Hooked(property) => std::slice::from_ref(&property.item),
            };
            for item in items {
                let variable = item.variable();
                let name = variable_name(variable);
                let range = TextRange::of(variable).last(name.len());
                found.push((name, range));
            }
        }
        (ClassLikeMember::Method(method), MemberKind::Property) => promoted(method, found),
        _ => {}
    }
}

fn promoted(method: &Method, found: &mut Vec<(String, TextRange)>) {
    for parameter in &method.parameter_list.parameters {
        if parameter.is_promoted_property() {
            let name = variable_name(&parameter.variable);
            let range = TextRange::of(&parameter.variable).last(name.len());
            found.push((name, range));
        }
    }
}
