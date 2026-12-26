//! 文字列に書ける列と関係の名前。補完・ホバー・定義だけが使い、参照としては扱わない。

use std::sync::Arc;

use mago_syntax::cst::{ArrayElement, Call, Expression, Literal, LiteralString};

use super::strings::{At, arguments};
use super::{Kind, Laravel, content};
use crate::framework::{Names, Property};
use crate::infer::{Role, Symbol};
use crate::parse::TextRange;
use crate::types::Type;

use At::{All, Only};

/// 列の名前を受け取るメソッドと、その引数。関係と、値から読むものは `strings.rs` にある。
const TAKES_COLUMNS: [(&str, At); 95] = [
    ("where", Only(0)),
    ("orwhere", Only(0)),
    ("wherenot", Only(0)),
    ("orwherenot", Only(0)),
    ("wherein", Only(0)),
    ("orwherein", Only(0)),
    ("wherenotin", Only(0)),
    ("orwherenotin", Only(0)),
    ("wherenull", Only(0)),
    ("orwherenull", Only(0)),
    ("wherenotnull", Only(0)),
    ("orwherenotnull", Only(0)),
    ("wherebetween", Only(0)),
    ("orwherebetween", Only(0)),
    ("wherenotbetween", Only(0)),
    ("orwherenotbetween", Only(0)),
    ("wheredate", Only(0)),
    ("orwheredate", Only(0)),
    ("wheretime", Only(0)),
    ("orwheretime", Only(0)),
    ("whereday", Only(0)),
    ("orwhereday", Only(0)),
    ("wheremonth", Only(0)),
    ("orwheremonth", Only(0)),
    ("whereyear", Only(0)),
    ("orwhereyear", Only(0)),
    ("wherelike", Only(0)),
    ("orwherelike", Only(0)),
    ("wherenotlike", Only(0)),
    ("orwherenotlike", Only(0)),
    ("wherejsoncontains", Only(0)),
    ("orwherejsoncontains", Only(0)),
    ("wherejsonlength", Only(0)),
    ("wherefulltext", Only(0)),
    ("whereany", Only(0)),
    ("whereall", Only(0)),
    ("wherenone", Only(0)),
    ("wherecolumn", All),
    ("orwherecolumn", All),
    ("firstwhere", Only(0)),
    ("having", Only(0)),
    ("orhaving", Only(0)),
    ("orderby", Only(0)),
    ("orderbydesc", Only(0)),
    ("reorder", Only(0)),
    ("latest", Only(0)),
    ("oldest", Only(0)),
    ("groupby", All),
    ("select", All),
    ("addselect", All),
    ("distinct", All),
    ("get", Only(0)),
    ("all", All),
    ("first", Only(0)),
    ("firstorfail", Only(0)),
    ("sole", Only(0)),
    ("find", Only(1)),
    ("findorfail", Only(1)),
    ("findmany", Only(1)),
    ("paginate", Only(1)),
    ("simplepaginate", Only(1)),
    ("cursorpaginate", Only(1)),
    ("pluck", All),
    ("value", Only(0)),
    ("valueorfail", Only(0)),
    ("solevalue", Only(0)),
    ("count", Only(0)),
    ("min", Only(0)),
    ("max", Only(0)),
    ("sum", Only(0)),
    ("avg", Only(0)),
    ("increment", Only(0)),
    ("decrement", Only(0)),
    ("fill", Only(0)),
    ("forcefill", Only(0)),
    ("update", Only(0)),
    ("updatequietly", Only(0)),
    ("updateorfail", Only(0)),
    ("create", Only(0)),
    ("createquietly", Only(0)),
    ("forcecreate", Only(0)),
    ("forcecreatequietly", Only(0)),
    ("make", Only(0)),
    ("insert", Only(0)),
    ("upsert", All),
    ("firstornew", All),
    ("firstorcreate", All),
    ("createorfirst", All),
    ("updateorcreate", All),
    ("setattribute", Only(0)),
    ("isdirty", All),
    ("isclean", All),
    ("waschanged", All),
    ("getoriginal", Only(0)),
    ("getraworiginal", Only(0)),
];

impl Laravel<'_> {
    /// モデルかそのクエリのメソッドに渡す、列の名前。`name` は、小文字にしたメソッドの名前。
    pub(super) fn columns_in(
        &self,
        call: &Call,
        name: &str,
        called: Option<&Symbol>,
        receiver: &Type,
        written: &mut Names,
    ) {
        let Some((_, at)) = TAKES_COLUMNS.iter().find(|(known, _)| *known == name) else {
            return;
        };
        let is_built_in = matches!(
            called,
            Some(Symbol::Method { class, .. }) if class.starts_with("Illuminate\\Database\\")
        );
        let receiver = receiver.clone().strip_null();
        let kind = receiver.class_name().map(|class| self.kind(class));
        if !is_built_in || !matches!(kind, Some(Kind::Model | Kind::Builder | Kind::Relation)) {
            return;
        }
        if let Some(model) = self.receiving(&receiver) {
            for argument in arguments(call, *at) {
                self.offer_columns(argument, &model, written);
            }
        }
    }

    /// 文字列か、配列のキーと、キーのない値。
    pub(super) fn offer_columns(&self, value: &Expression, model: &Arc<str>, written: &mut Names) {
        if let Expression::Literal(Literal::String(string)) = value {
            self.offer_column(string, model, written);
        }
        for element in elements(value) {
            let ArrayElement::Value(element) = element else {
                self.offer_key(element, model, written);
                continue;
            };
            if let Expression::Literal(Literal::String(string)) = element.value {
                self.offer_column(string, model, written);
            }
            // `[['title', '=', 'a']]` の条件では、先頭だけが列。`[['title' => 'a']]` の行では、キー。
            let mut is_first = true;
            for inner in elements(element.value) {
                if let ArrayElement::Value(inner) = inner {
                    if let Expression::Literal(Literal::String(string)) = inner.value
                        && is_first
                    {
                        self.offer_column(string, model, written);
                    }
                    is_first = false;
                } else {
                    self.offer_key(inner, model, written);
                }
            }
        }
    }

    fn offer_key(&self, element: &ArrayElement, model: &Arc<str>, written: &mut Names) {
        if let ArrayElement::KeyValue(element) = element
            && let Expression::Literal(Literal::String(key)) = element.key
        {
            self.offer_column(key, model, written);
        }
    }

    /// `'title'` か、モデルの表を付けた `'posts.title'`。
    fn offer_column(&self, string: &LiteralString, model: &Arc<str>, written: &mut Names) {
        let Some((value, start)) = content(string) else {
            return;
        };
        let (table, column) = value.rsplit_once('.').unwrap_or(("", &value));
        if table.is_empty() || self.is_table_of(table, model) {
            let start = start + value.len() - column.len();
            written.offer(TextRange::at(start, column.len()), Role::Column, model);
        }
    }

    /// 文字列に書いた、モデル `class` の列 `name` を読んだもの。その名前の列がなければ `None`。
    pub(in crate::framework) fn written_column(&self, class: &str, name: &str) -> Option<Property> {
        if self.kind(class) != Kind::Model {
            return None;
        }
        self.column(class, name)?;
        self.property(class, name, &Type::class(class))
    }

    /// `role` として書ける、モデル `class` のメンバーの名前と型。
    pub(in crate::framework) fn offered(&self, role: Role, class: &str) -> Vec<(String, Type)> {
        let object = Type::class(class);
        let names = match role {
            Role::Column => {
                let columns = self.columns(class);
                let columns = columns.iter().flat_map(|columns| columns.iter());
                columns.map(|(name, _)| name.to_string()).collect()
            }
            _ => self.property_names(class),
        };
        let found = names.into_iter().filter_map(|name| {
            let property = self.property(class, &name, &object);
            if role == Role::Relation {
                let method = self.declared(class, &name)?;
                self.relation(&method, &object)?;
            }
            let Property { r#type, .. } = property?;
            Some((name, r#type))
        });
        found.collect()
    }
}

fn elements<'a>(value: &'a Expression<'a>) -> impl Iterator<Item = &'a ArrayElement<'a>> {
    let elements = match value {
        Expression::Array(array) => Some(&array.elements),
        Expression::LegacyArray(array) => Some(&array.elements),
        _ => None,
    };
    elements.into_iter().flat_map(|elements| elements.iter())
}
