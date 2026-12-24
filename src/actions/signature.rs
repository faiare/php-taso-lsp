//! メソッドの宣言を、別のファイルでも同じ意味になるように書き直す。
//!
//! 索引には既定値の式がなく、型も docblock で詳しくしてあるので、宣言したファイルから読む。

use mago_syntax::cst::{
    Access, ClassLikeConstantSelector, ClassLikeMember, Expression, FunctionLikeParameter, Hint,
    Method, Modifier, Node, Program,
};

use crate::completion::refer;
use crate::header::{Edit, Header};
use crate::index::{Class, ClassKind, Index, Visibility};
use crate::names::{ImportKind, NameScope, text, variable_name};
use crate::parse::TextRange;

/// 型か式。書かれた名前は、指すものの完全な名前にしてある。
#[derive(Debug)]
struct Code(Vec<Piece>);

#[derive(Debug)]
enum Piece {
    Text(String),
    Name(ImportKind, String),
}

impl Code {
    /// 同じ型か。書く順の違うものは、違うとみなす。
    fn is(&self, other: &Self) -> bool {
        let key = |code: &Self| -> String {
            let pieces = code.0.iter().map(|piece| match piece {
                Piece::Text(text) => text.split_whitespace().collect(),
                Piece::Name(_, name) => format!("\\{name}"),
            });
            pieces.collect::<String>().to_lowercase()
        };
        key(self) == key(other)
    }
}

#[derive(Debug)]
struct Parameter {
    hint: Option<Code>,
    by_reference: bool,
    variadic: bool,
    name: String,
    default: Option<Code>,
}

/// メソッドの宣言の、`{` より前。
#[derive(Debug)]
pub(super) struct Signature {
    pub name: String,
    visibility: Visibility,
    is_static: bool,
    by_reference: bool,
    parameters: Vec<Parameter>,
    returned: Option<Code>,
}

impl Signature {
    /// この宣言で書いたメソッドが、`other` も満たすと言い切れるか。
    pub(super) fn satisfies(&self, other: &Self) -> bool {
        let openness = |visibility| match visibility {
            Visibility::Public => 2,
            Visibility::Protected => 1,
            Visibility::Private => 0,
        };
        let is_optional = |parameter: &Parameter| parameter.default.is_some() || parameter.variadic;
        let mut own = self.parameters.iter();
        let accepts = other.parameters.iter().all(|theirs| {
            own.next().is_some_and(|own| {
                own.by_reference == theirs.by_reference
                    && own.variadic == theirs.variadic
                    && (is_optional(own) || !is_optional(theirs))
                    && match (&own.hint, &theirs.hint) {
                        (None, _) => true,
                        (Some(own), Some(theirs)) => own.is(theirs),
                        (Some(_), None) => false,
                    }
            })
        });
        accepts
            && own.all(is_optional)
            && self.is_static == other.is_static
            && self.by_reference == other.by_reference
            && openness(self.visibility) >= openness(other.visibility)
            && match (&self.returned, &other.returned) {
                (_, None) => true,
                (Some(own), Some(theirs)) => own.is(theirs),
                (None, Some(_)) => false,
            }
    }

    pub(super) fn write(&self, writer: &mut Writer) -> String {
        let visibility = match self.visibility {
            Visibility::Public => "public",
            Visibility::Protected => "protected",
            Visibility::Private => "private",
        };
        let parameters = self.parameters.iter().map(|parameter| {
            let mut written = String::new();
            if let Some(hint) = &parameter.hint {
                written = writer.code(hint) + " ";
            }
            if parameter.by_reference {
                written.push('&');
            }
            if parameter.variadic {
                written.push_str("...");
            }
            written.push('$');
            written.push_str(&parameter.name);
            if let Some(default) = &parameter.default {
                written.push_str(" = ");
                written.push_str(&writer.code(default));
            }
            written
        });
        let parameters = parameters.collect::<Vec<_>>().join(", ");
        let returned = self.returned.as_ref().map(|hint| writer.code(hint));
        format!(
            "{visibility} {}function {}{}({parameters}){}",
            if self.is_static { "static " } else { "" },
            if self.by_reference { "&" } else { "" },
            self.name,
            returned.map_or_else(String::new, |hint| format!(": {hint}")),
        )
    }
}

/// 宣言を読むファイルと、その中のクラス `owner`。
pub(super) struct Declared<'a> {
    pub program: &'a Program<'a>,
    pub index: &'a Index,
    pub owner: &'a Class,
}

impl Declared<'_> {
    /// `owner` の抽象メソッド `names` の宣言。1 つでも、同じ意味に書き直せなければ `None`。
    pub(super) fn signatures(&self, names: &[&str]) -> Option<Vec<Signature>> {
        let mut found = None;
        let root = Node::Program(self.program);
        self.visit(root, &NameScope::default(), names, &mut found);
        found.flatten()
    }

    fn visit(
        &self,
        node: Node,
        outer: &NameScope,
        names: &[&str],
        found: &mut Option<Option<Vec<Signature>>>,
    ) {
        // 同じ名前の宣言が複数あれば、索引と同じく、最初のものを使う。
        if found.is_some() {
            return;
        }
        let (name, members) = match node {
            Node::Namespace(namespace) => {
                let inner = NameScope::of(namespace);
                return Node::NamespaceBody(&namespace.body)
                    .visit_children(|child| self.visit(child, &inner, names, found));
            }
            Node::Class(class) => (&class.name, &class.members),
            Node::Interface(class) => (&class.name, &class.members),
            Node::Trait(class) => (&class.name, &class.members),
            // 索引は、式と関数の中の宣言を集めない。
            Node::Expression(_) | Node::Function(_) => return,
            _ => return node.visit_children(|child| self.visit(child, outer, names, found)),
        };
        let full = outer.qualify(&text(name.value));
        if !full.eq_ignore_ascii_case(&self.owner.name) {
            return;
        }
        let header = Header::at(self.program, TextRange::of(name).start as usize);
        let signatures = names.iter().map(|name| {
            let method = members.iter().find_map(|member| match member {
                ClassLikeMember::Method(method)
                    if text(method.name.value).eq_ignore_ascii_case(name) =>
                {
                    Some(method)
                }
                _ => None,
            })?;
            self.signature(method, &header.names)
        });
        *found = Some(signatures.collect());
    }

    fn signature(&self, method: &Method, names: &NameScope) -> Option<Signature> {
        let parameters = method.parameter_list.parameters.iter();
        let parameters = parameters.map(|parameter| self.parameter(parameter, names));
        let returned = match &method.return_type_hint {
            Some(hint) => Some(self.code(Node::Hint(&hint.hint), names)?),
            None => None,
        };
        Some(Signature {
            name: text(method.name.value),
            visibility: if method.modifiers.iter().any(Modifier::is_private) {
                Visibility::Private
            } else if method.modifiers.iter().any(Modifier::is_protected) {
                Visibility::Protected
            } else {
                Visibility::Public
            },
            is_static: method.is_static(),
            by_reference: method.ampersand.is_some(),
            parameters: parameters.collect::<Option<_>>()?,
            returned,
        })
    }

    fn parameter(&self, parameter: &FunctionLikeParameter, names: &NameScope) -> Option<Parameter> {
        let hint = match &parameter.hint {
            Some(hint) => Some(self.code(Node::Hint(hint), names)?),
            None => None,
        };
        let default = match &parameter.default_value {
            Some(default) => Some(self.code(Node::Expression(default.value), names)?),
            None => None,
        };
        Some(Parameter {
            hint,
            by_reference: parameter.is_reference(),
            variadic: parameter.is_variadic(),
            name: variable_name(&parameter.variable),
            default,
        })
    }

    fn code(&self, node: Node, names: &NameScope) -> Option<Code> {
        let mut found = Vec::new();
        self.names(node, names, &mut found)?;
        found.sort_by_key(|(range, ..)| *range);
        let range = match node {
            Node::Hint(hint) => TextRange::of(hint),
            _ => TextRange::of(&node),
        };
        let source = |start: u32, end: u32| {
            let bytes = &self.program.source_text[start as usize..end as usize];
            str::from_utf8(bytes).ok().map(str::to_owned)
        };
        let mut pieces = Vec::new();
        let mut at = range.start;
        for (name, kind, full) in found {
            pieces.push(Piece::Text(source(at, name.start)?));
            pieces.push(Piece::Name(kind, full));
            at = name.end;
        }
        pieces.push(Piece::Text(source(at, range.end)?));
        Some(Code(pieces))
    }

    /// 書く場所で指すものが変わる名前と、その指すもの。決まらないものがあれば `None`。
    fn names(
        &self,
        node: Node,
        names: &NameScope,
        found: &mut Vec<(TextRange, ImportKind, String)>,
    ) -> Option<()> {
        let class = ImportKind::Class;
        let is_trait = self.owner.kind == ClassKind::Trait;
        match node {
            Node::Identifier(name) => {
                found.push((TextRange::of(name), class, names.class(name)));
                return Some(());
            }
            Node::ConstantAccess(constant) => {
                let candidates = names.constant(&constant.name);
                let full = Self::existing(candidates, |name| {
                    self.index.constants(name).next().is_some()
                })?;
                found.push((TextRange::of(&constant.name), ImportKind::Constant, full));
                return Some(());
            }
            Node::FunctionCall(call) if let Expression::Identifier(name) = call.function => {
                let full = Self::existing(names.function(name), |name| {
                    self.index.function(name).is_some()
                })?;
                found.push((TextRange::of(name), ImportKind::Function, full));
                return self.names(Node::ArgumentList(&call.argument_list), names, found);
            }
            Node::FunctionPartialApplication(call)
                if let Expression::Identifier(name) = call.function =>
            {
                let full = Self::existing(names.function(name), |name| {
                    self.index.function(name).is_some()
                })?;
                found.push((TextRange::of(name), ImportKind::Function, full));
                return Some(());
            }
            // トレイトの `self` と `parent` は、使うクラスのもの。
            Node::Hint(Hint::Self_(keyword)) | Node::Expression(Expression::Self_(keyword)) => {
                if !is_trait {
                    found.push((TextRange::of(keyword), class, self.owner.name.to_string()));
                }
                return Some(());
            }
            Node::Hint(Hint::Parent(keyword)) | Node::Expression(Expression::Parent(keyword)) => {
                if !is_trait {
                    let parent = self.owner.parents.first()?.to_string();
                    found.push((TextRange::of(keyword), class, parent));
                }
                return Some(());
            }
            // 書いた場所で値が決まる。
            Node::MagicConstant(_) => return None,
            Node::Expression(Expression::Access(Access::ClassConstant(access)))
                if !is_trait
                    && matches!(access.class, Expression::Self_(_) | Expression::Static(_)) =>
            {
                let ClassLikeConstantSelector::Identifier(name) = &access.constant else {
                    return None;
                };
                let constant = self.index.constant(&self.owner.name, &text(name.value));
                // `private` の定数は、宣言したクラスの外では読めない。
                if constant.is_some_and(|constant| constant.member.private) {
                    return None;
                }
            }
            _ => {}
        }
        let mut is_certain = true;
        node.visit_children(|child| {
            is_certain = is_certain && self.names(child, names, found).is_some();
        });
        is_certain.then_some(())
    }

    /// 関数か定数の候補のうち、実際に指すもの。
    fn existing(mut candidates: Vec<String>, exists: impl Fn(&str) -> bool) -> Option<String> {
        if candidates.len() == 1 {
            return candidates.pop();
        }
        candidates.into_iter().find(|name| exists(name))
    }
}

/// `use` で取り込むと、組み込みの型として読まれるか、取り込めない名前。
const RESERVED: [&str; 17] = [
    "array", "bool", "callable", "false", "float", "int", "iterable", "mixed", "never", "null",
    "object", "parent", "self", "static", "string", "true", "void",
];

/// 名前を、書く場所に合わせて書く。
pub(super) struct Writer<'a> {
    index: &'a Index,
    source: &'a str,
    header: Header,
    /// 足す `use`。
    added: Vec<(ImportKind, String, String)>,
}

impl<'a> Writer<'a> {
    pub(super) fn new(index: &'a Index, source: &'a str, header: Header) -> Self {
        Self {
            index,
            source,
            header,
            added: Vec::new(),
        }
    }

    fn code(&mut self, code: &Code) -> String {
        let pieces = code.0.iter().map(|piece| match piece {
            Piece::Text(text) => text.clone(),
            Piece::Name(kind, name) => self.name(*kind, name),
        });
        pieces.collect()
    }

    fn name(&mut self, kind: ImportKind, name: &str) -> String {
        if let Some(alias) = self.header.alias(kind, name) {
            return alias.to_owned();
        }
        let absolute = format!("\\{name}");
        let (_, short) = name.rsplit_once('\\').unwrap_or(("", name));
        if kind != ImportKind::Class {
            let is_global = short == name;
            return if is_global {
                refer(self.index, self.source, &self.header, kind, name).0
            } else {
                absolute
            };
        }
        let here = self.header.names.qualify(short);
        let is_here = here.eq_ignore_ascii_case(name);
        // 取り込むと、同じ名前空間のクラスを短く書いた所の指すものが変わる。
        let hides = !is_here && self.index.class(&here).is_some();
        if hides || RESERVED.contains(&&*short.to_ascii_lowercase()) {
            return absolute;
        }
        let (alias, edit) = self.header.refer(self.source, kind, name);
        if edit.is_some() {
            self.header.assume(kind, name, &alias);
            self.added.push((kind, name.to_owned(), alias.clone()));
        }
        alias
    }

    /// 書いた名前に要る `use` を足す編集。
    pub(super) fn imports(self) -> Vec<Edit> {
        self.header.import_all(self.source, self.added)
    }
}
