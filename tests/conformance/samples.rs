//! 仕様の型から、クライアントが送れる値の例を作る。
//!
//! 必須の項目だけのもの、すべての項目を書いたもの、列挙と合併の選択肢のそれぞれを含める。

use serde_json::{Map, Value, json};

use crate::client::spec::{named, properties};

/// 名前 `name` の型の例。最初のものはすべての項目を書き、最後のものは必須の項目だけを書く。
///
/// URI はどれも `uri` にする。
pub fn of(name: &str, uri: &str) -> Vec<Value> {
    of_type(
        &json!({"kind": "reference", "name": name}),
        uri,
        &mut Vec::new(),
    )
}

/// `outer` は、いま例を作っている構造体の名前。自分を含む型を、際限なくたどらない。
fn of_type(r#type: &Value, uri: &str, outer: &mut Vec<String>) -> Vec<Value> {
    let items = || r#type["items"].as_array().unwrap().iter();
    match r#type["kind"].as_str().unwrap() {
        "base" => match r#type["name"].as_str().unwrap() {
            "string" => vec![json!("a")],
            "URI" | "DocumentUri" => vec![json!(uri)],
            "boolean" => vec![json!(true), json!(false)],
            "null" => vec![Value::Null],
            "decimal" => vec![json!(0.5)],
            "integer" => vec![json!(1), json!(-1), json!(i32::MAX)],
            "uinteger" => vec![json!(1), json!(0), json!(i32::MAX)],
            name => panic!("知らない基本の型: {name}"),
        },
        "reference" => of_reference(r#type["name"].as_str().unwrap(), uri, outer),
        "array" => {
            let all = of_type(&r#type["element"], uri, outer);
            vec![Value::Array(all), json!([])]
        }
        "map" => {
            let keys = of_type(&r#type["key"], uri, outer);
            let values = of_type(&r#type["value"], uri, outer);
            let pairs = keys.iter().filter_map(Value::as_str).map(str::to_owned);
            vec![Value::Object(pairs.zip(values).collect())]
        }
        "tuple" => {
            let first = items().map(|item| of_type(item, uri, outer).swap_remove(0));
            vec![Value::Array(first.collect())]
        }
        "or" => items().flat_map(|item| of_type(item, uri, outer)).collect(),
        "stringLiteral" => vec![r#type["value"].clone()],
        "literal" => {
            let own = r#type["value"]["properties"].as_array().unwrap();
            of_properties(&own.iter().collect::<Vec<_>>(), uri, outer)
        }
        kind => panic!("知らない種類の型: {kind}"),
    }
}

fn of_reference(name: &str, uri: &str, outer: &mut Vec<String>) -> Vec<Value> {
    match name {
        "LSPAny" => return vec![json!({"a": [1, "b", true, null]}), json!("a"), Value::Null],
        "LSPObject" => return vec![json!({"a": 1})],
        "LSPArray" => return vec![json!([1, "b"])],
        // 終わりが始まりより前にならないようにする。
        "Range" => {
            let at = |line, character| json!({"line": line, "character": character});
            return vec![
                json!({"start": at(0, 0), "end": at(0, 1)}),
                json!({"start": at(1, 0), "end": at(i32::MAX, i32::MAX)}),
            ];
        }
        _ => {}
    }
    if let Some(alias) = named("typeAliases", "name", name) {
        return of_type(&alias["type"], uri, outer);
    }
    if let Some(enumeration) = named("enumerations", "name", name) {
        let values = enumeration["values"].as_array().unwrap().iter();
        let mut values: Vec<Value> = values.map(|value| value["value"].clone()).collect();
        // 仕様にない値も使える。
        if enumeration["supportsCustomValues"] == true {
            let is_text = enumeration["type"]["name"] == "string";
            values.push(if is_text { json!("custom") } else { json!(7) });
        }
        return values;
    }
    if outer.iter().any(|outer| outer == name) {
        return Vec::new();
    }
    outer.push(name.to_owned());
    let structure = named("structures", "name", name).unwrap_or_else(|| panic!("{name}"));
    let found = of_properties(&properties(structure), uri, outer);
    outer.pop();
    found
}

fn of_properties(properties: &[&Value], uri: &str, outer: &mut Vec<String>) -> Vec<Value> {
    let mut choices = Vec::new();
    for property in properties {
        let values = of_type(&property["type"], uri, outer);
        let is_optional = property["optional"] == true;
        if values.is_empty() {
            if is_optional {
                continue;
            }
            return Vec::new();
        }
        choices.push((property["name"].as_str().unwrap(), is_optional, values));
    }
    let least = choices.iter().filter(|(_, is_optional, _)| !is_optional);
    let least = least.map(|(name, _, values)| ((*name).to_owned(), values[0].clone()));
    let least = Value::Object(least.collect());
    let mut found = Vec::new();
    let most = choices.iter().map(|(.., values)| values.len()).max();
    for turn in 0..most.unwrap_or(0) {
        let all = choices.iter().map(|(name, _, values)| {
            let value = values[turn % values.len()].clone();
            ((*name).to_owned(), value)
        });
        found.push(Value::Object(all.collect::<Map<_, _>>()));
    }
    found.push(least);
    found
}
