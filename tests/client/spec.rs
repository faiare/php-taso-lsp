//! LSP 3.18 の仕様との照合。公式の metaModel（`metaModel.json`）を読み、値の形と、相手の宣言した
//! 機能だけを使っていることを確かめる。
//!
//! 仕様の型を手で書き写さない。`lsp-types` は 3.17 までなので、照合に使わない。

use std::collections::HashSet;
use std::sync::LazyLock;

use serde_json::{Map, Value, json};

static MODEL: LazyLock<Value> = LazyLock::new(|| {
    let model: Value = serde_json::from_str(include_str!("metaModel.json")).unwrap();
    assert_eq!(model["metaData"]["version"], "3.18.0");
    model
});

type Checked = Result<(), String>;

/// 配列の中の、名前が `name` のもの。
pub fn named(list: &'static str, key: &str, name: &str) -> Option<&'static Value> {
    MODEL[list]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item[key] == name)
}

pub fn request(method: &str) -> Option<&'static Value> {
    named("requests", "method", method)
}

pub fn notification(method: &str) -> Option<&'static Value> {
    named("notifications", "method", method)
}

/// クライアントから送る要求か知らせ（`list` は `requests` か `notifications`）。
pub fn sent_by_clients(list: &str) -> impl Iterator<Item = &'static Value> {
    let all = MODEL[list].as_array().unwrap().iter();
    all.filter(|message| message["messageDirection"] != "serverToClient")
}

/// `a.b.c` の値。途中がなければ `null`。
pub fn at_path<'a>(value: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(value, |value, name| &value[name])
}

/// 機能の宣言が、使えることを表すか。`true` か、設定の書かれたもの。
pub fn is_supported(capabilities: &Value, path: &str) -> bool {
    !matches!(
        at_path(capabilities, path),
        Value::Null | Value::Bool(false)
    )
}

fn reference(name: &str) -> Value {
    json!({"kind": "reference", "name": name})
}

/// 継承したものも含むプロパティ。同じ名前なら、自分のものが優先する。
pub fn properties(structure: &'static Value) -> Vec<&'static Value> {
    let mut found: Vec<&Value> = structure["properties"].as_array().unwrap().iter().collect();
    for key in ["extends", "mixins"] {
        for parent in structure[key].as_array().into_iter().flatten() {
            let parent = named("structures", "name", parent["name"].as_str().unwrap()).unwrap();
            for property in properties(parent) {
                if found.iter().all(|own| own["name"] != property["name"]) {
                    found.push(property);
                }
            }
        }
    }
    found
}

/// 値 `value` が、名前 `name` の型か。
pub fn check(name: &str, value: &Value) -> Checked {
    check_type(&reference(name), value, name)
}

/// `at` は、誤りを知らせるときの場所。
fn check_type(r#type: &Value, value: &Value, at: &str) -> Checked {
    let expect = |holds: bool, expected: &str| {
        if holds {
            Ok(())
        } else {
            Err(format!("{at}: {expected} でない: {value}"))
        }
    };
    let items = || r#type["items"].as_array().unwrap();
    match r#type["kind"].as_str().unwrap() {
        "base" => {
            let name = r#type["name"].as_str().unwrap();
            let holds = match name {
                "string" => value.is_string(),
                "URI" | "DocumentUri" => value.as_str().is_some_and(is_uri),
                "boolean" => value.is_boolean(),
                "null" => value.is_null(),
                "decimal" => value.is_number(),
                "integer" => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
                // 仕様の上限は 2^31 - 1。
                "uinteger" => value.as_u64().is_some_and(|n| i32::try_from(n).is_ok()),
                _ => panic!("知らない基本の型: {name}"),
            };
            expect(holds, name)
        }
        "reference" => check_reference(r#type["name"].as_str().unwrap(), value, at),
        "array" => {
            expect(value.is_array(), "配列")?;
            let mut elements = value.as_array().unwrap().iter().enumerate();
            elements.try_for_each(|(n, value)| {
                check_type(&r#type["element"], value, &format!("{at}[{n}]"))
            })
        }
        "map" => {
            expect(value.is_object(), "表")?;
            value
                .as_object()
                .unwrap()
                .iter()
                .try_for_each(|(key, value)| {
                    let at = format!("{at}[{key:?}]");
                    check_type(&r#type["key"], &json!(key), &at)?;
                    check_type(&r#type["value"], value, &at)
                })
        }
        "tuple" => {
            let values = value
                .as_array()
                .filter(|values| values.len() == items().len());
            expect(values.is_some(), "組")?;
            let mut pairs = items().iter().zip(values.unwrap());
            pairs.try_for_each(|(r#type, value)| check_type(r#type, value, at))
        }
        "or" => {
            let mut errors = Vec::new();
            for item in items() {
                match check_type(item, value, at) {
                    Ok(()) => return Ok(()),
                    Err(error) => errors.push(error),
                }
            }
            Err(format!("{at}: どの型でもない（{}）", errors.join(" / ")))
        }
        "stringLiteral" => expect(*value == r#type["value"], "決まった文字列"),
        "literal" => {
            let properties = r#type["value"]["properties"].as_array().unwrap();
            check_properties(&properties.iter().collect::<Vec<_>>(), value, at)
        }
        kind => panic!("知らない種類の型: {kind}"),
    }
}

fn check_reference(name: &str, value: &Value, at: &str) -> Checked {
    match name {
        "LSPAny" => return Ok(()),
        "LSPObject" if value.is_object() => return Ok(()),
        "LSPArray" if value.is_array() => return Ok(()),
        "LSPObject" | "LSPArray" => return Err(format!("{at}: {name} でない: {value}")),
        _ => {}
    }
    if let Some(alias) = named("typeAliases", "name", name) {
        return check_type(&alias["type"], value, at);
    }
    if let Some(enumeration) = named("enumerations", "name", name) {
        check_type(&enumeration["type"], value, at)?;
        let mut values = enumeration["values"].as_array().unwrap().iter();
        let is_custom = enumeration["supportsCustomValues"] == true;
        return if is_custom || values.any(|known| known["value"] == *value) {
            Ok(())
        } else {
            Err(format!("{at}: {name} にない値: {value}"))
        };
    }
    let structure = named("structures", "name", name).unwrap_or_else(|| panic!("{name}"));
    check_properties(&properties(structure), value, at)?;
    if name == "Range" && position(&value["start"]) > position(&value["end"]) {
        return Err(format!("{at}: 始まりが終わりより後: {value}"));
    }
    Ok(())
}

fn check_properties(properties: &[&Value], value: &Value, at: &str) -> Checked {
    let Some(object) = value.as_object() else {
        return Err(format!("{at}: オブジェクトでない: {value}"));
    };
    for property in properties {
        let name = property["name"].as_str().unwrap();
        match object.get(name) {
            Some(value) => check_type(&property["type"], value, &format!("{at}.{name}"))?,
            None if property["optional"] == true => {}
            None => return Err(format!("{at}: {name} がない: {value}")),
        }
    }
    // 綴りの誤りを見逃さないよう、仕様にない名前も誤りとする。
    let mut names = object.keys();
    match names.find(|name| properties.iter().all(|property| property["name"] != **name)) {
        Some(unknown) => Err(format!("{at}: 仕様にない {unknown}: {value}")),
        None => Ok(()),
    }
}

/// スキームがあり、URI に使えない文字がないか（RFC 3986）。
fn is_uri(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let is_scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    let bytes = rest.as_bytes();
    let is_escape = |at: usize| {
        let digits = bytes.get(at + 1..at + 3);
        digits.is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
    };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(is_scheme)
        && bytes.iter().enumerate().all(|(at, byte)| match byte {
            b'%' => is_escape(at),
            byte => byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=".contains(byte),
        })
}

fn position(position: &Value) -> (Option<u64>, Option<u64>) {
    (position["line"].as_u64(), position["character"].as_u64())
}

// サーバーの送ったもの。

/// JSON-RPC の、応答でないメッセージ `message` を確かめる。
pub fn check_sent(message: &Value, capabilities: &Value) -> Checked {
    let method = message["method"].as_str().ok_or("method が文字列でない")?;
    let is_request = message.get("id").is_some();
    let definition = if is_request {
        request(method)
    } else {
        notification(method)
    };
    let definition = definition.ok_or_else(|| format!("仕様にない: {message}"))?;
    if definition["messageDirection"] == "clientToServer" {
        return Err(format!("サーバーからは送れない: {method}"));
    }
    match (definition.get("params"), message.get("params")) {
        (Some(r#type), Some(params)) => check_type(r#type, params, method)?,
        (None, None) => {}
        (expected, _) => return Err(format!("{method}: params は {expected:?}: {message}")),
    }
    // 知らせの `clientCapability` は、送ってよいかでなく、使える項目を表す。
    if is_request
        && let Some(needed) = definition["clientCapability"].as_str()
        && !is_supported(capabilities, needed)
    {
        return Err(format!("相手が {needed} を宣言していない: {method}"));
    }
    match method {
        "client/registerCapability" => {
            let registrations = message["params"]["registrations"].as_array().unwrap();
            registrations
                .iter()
                .try_for_each(|registration| check_registration(registration, capabilities))
        }
        "$/progress" => {
            let value = &message["params"]["value"];
            check(
                match value["kind"].as_str() {
                    Some("begin") => "WorkDoneProgressBegin",
                    Some("report") => "WorkDoneProgressReport",
                    Some("end") => "WorkDoneProgressEnd",
                    kind => return Err(format!("$/progress: 知らない種類 {kind:?}")),
                },
                value,
            )
        }
        _ => Ok(()),
    }
}

fn check_registration(registration: &Value, capabilities: &Value) -> Checked {
    let method = registration["method"].as_str().unwrap();
    let definition = request(method).or_else(|| notification(method));
    let definition = definition.ok_or_else(|| format!("仕様にない登録: {method}"))?;
    let feature = definition["clientCapability"].as_str().unwrap_or_default();
    if at_path(capabilities, feature)["dynamicRegistration"] != true {
        return Err(format!("相手が {method} の登録を受け付けない"));
    }
    match definition.get("registrationOptions") {
        Some(r#type) => check_type(r#type, &registration["registerOptions"], method),
        None => Ok(()),
    }
}

/// 要求 `method` への応答 `message`。
pub fn check_response(
    method: &str,
    params: &Value,
    message: &Value,
    capabilities: &Value,
) -> Checked {
    match (message.get("result"), message.get("error")) {
        (None, Some(error)) => check_error(error),
        (Some(result), None) => {
            let Some(definition) = request(method) else {
                return Err(format!("仕様にない要求に、結果を返した: {message}"));
            };
            check_type(&definition["result"], result, method)?;
            check_use(method, params, result, capabilities)
                .map_err(|error| format!("{method}: {error}: {result}"))
        }
        _ => Err(format!("result と error のちょうど 1 つでない: {message}")),
    }
}

/// `ResponseError` は metaModel になく、仕様の本文だけにある。
fn check_error(error: &Value) -> Checked {
    let property = |name: &str, r#type: &Value, optional: bool| json!({"name": name, "type": r#type, "optional": optional});
    let base = |name: &str| json!({"kind": "base", "name": name});
    let properties = [
        property("code", &base("integer"), false),
        property("message", &base("string"), false),
        property("data", &reference("LSPAny"), true),
    ];
    check_properties(&properties.iter().collect::<Vec<_>>(), error, "error")
}

fn ensure(holds: bool, message: &str) -> Checked {
    if holds { Ok(()) } else { Err(message.into()) }
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn includes(accepted: &Value, value: &Value) -> bool {
    list(accepted).any(|accepted| accepted == value)
}

/// 相手の宣言した機能だけを使い、型では表せない決まりを守っているか。
fn check_use(method: &str, params: &Value, result: &Value, capabilities: &Value) -> Checked {
    let document = &capabilities["textDocument"];
    match method {
        "initialize" => check_announced(&result["capabilities"], capabilities),
        "textDocument/definition" | "textDocument/implementation" => {
            let feature = method.trim_start_matches("textDocument/");
            let has_links = list(result).any(|link| link.get("targetUri").is_some());
            ensure(
                !has_links || document[feature]["linkSupport"] == true,
                "LocationLink を受け取れない",
            )
        }
        "textDocument/hover" => {
            check_markup(&result["contents"], &document["hover"]["contentFormat"])
        }
        "textDocument/completion" => {
            let items = result.get("items").unwrap_or(result);
            let defaults = &document["completion"]["completionList"];
            for name in list(&json!(["itemDefaults", "applyKind"])) {
                let name = name.as_str().unwrap();
                let support = if name == "applyKind" {
                    "applyKindSupport"
                } else {
                    name
                };
                ensure(
                    result.get(name).is_none() || is_supported(defaults, support),
                    name,
                )?;
            }
            list(items).try_for_each(|item| {
                check_item(item, &document["completion"])?;
                check_replaced(item, &params["position"])
            })
        }
        "completionItem/resolve" => {
            // 相手が前から付けていたものは、サーバーのせいではない。
            if check_item(params, &document["completion"]).is_ok() {
                check_item(result, &document["completion"])?;
            }
            // 宣言がなければ、後から足せるのは `detail` と `documentation` だけ。
            let resolves = at_path(
                document,
                "completion.completionItem.resolveSupport.properties",
            );
            let resolves = if resolves.is_null() {
                &json!(["detail", "documentation"])
            } else {
                resolves
            };
            let (before, after) = (object(params), object(result));
            let mut names = before.keys().chain(after.keys());
            names.try_for_each(|name| {
                ensure(
                    before.get(name) == after.get(name) || includes(resolves, &json!(name)),
                    &format!("{name} は後から変えられない"),
                )
            })
        }
        "textDocument/signatureHelp" => check_signatures(result, &document["signatureHelp"]),
        "textDocument/diagnostic" => {
            ensure(
                result.get("relatedDocuments").is_none()
                    || document["diagnostic"]["relatedDocumentSupport"] == true,
                "relatedDocuments を受け取れない",
            )?;
            list(&result["items"]).try_for_each(|item| check_diagnostic(item, document))
        }
        "textDocument/codeAction" => {
            let edit = at_path(capabilities, "workspace.workspaceEdit");
            list(result).try_for_each(|action| check_action(action, params, document, edit))
        }
        "textDocument/semanticTokens/full" | "textDocument/semanticTokens/range" => {
            check_tokens(result, &document["semanticTokens"])
        }
        "textDocument/inlayHint" => {
            let asked = &params["range"];
            let mut hints = list(result);
            hints.try_for_each(|hint| check_hint(hint, asked))
        }
        "textDocument/documentSymbol" => check_symbols(result, &document["documentSymbol"]),
        "workspace/symbol" => {
            let support = at_path(capabilities, "workspace.symbol");
            let resolves = at_path(support, "resolveSupport.properties");
            list(result).try_for_each(|symbol| {
                ensure(
                    symbol["location"].get("range").is_some()
                        || includes(resolves, &json!("location.range")),
                    "範囲のない location を受け取れない",
                )?;
                check_symbol(symbol, support)
            })
        }
        "textDocument/formatting" | "textDocument/rangeFormatting" => {
            check_apart(&list(result).collect::<Vec<_>>())?;
            // 仕様は範囲の外の編集を禁じないが、頼まれていない所は変えない。
            let within = |edit: &Value| match params.get("range") {
                Some(asked) => {
                    position(&asked["start"]) <= position(&edit["range"]["start"])
                        && position(&edit["range"]["end"]) <= position(&asked["end"])
                }
                None => true,
            };
            ensure(list(result).all(within), "頼まれた範囲の外を変えた")
        }
        "textDocument/rename" | "workspace/willRenameFiles" => {
            check_edit(result, at_path(capabilities, "workspace.workspaceEdit"))
        }
        _ => Ok(()),
    }
}

fn object(value: &Value) -> &Map<String, Value> {
    value.as_object().unwrap()
}

fn check_announced(announced: &Value, capabilities: &Value) -> Checked {
    let accepted = &capabilities["general"]["positionEncodings"];
    let encoding = &announced["positionEncoding"];
    ensure(
        encoding.is_null() || encoding == "utf-16" || includes(accepted, encoding),
        "相手の受け付けない positionEncoding",
    )?;
    ensure(
        !announced["renameProvider"].is_object()
            || at_path(capabilities, "textDocument.rename.prepareSupport") == true,
        "RenameOptions は prepareSupport のある相手だけ",
    )?;
    ensure(
        !announced["codeActionProvider"].is_object()
            || at_path(
                capabilities,
                "textDocument.codeAction.codeActionLiteralSupport",
            )
            .is_object(),
        "CodeActionOptions は codeActionLiteralSupport のある相手だけ",
    )?;
    ensure(
        announced["workspace"].get("workspaceFolders").is_none()
            || at_path(capabilities, "workspace.workspaceFolders") == true,
        "作業フォルダーを扱わない相手に、足し引きを知らせるように頼んだ",
    )?;
    check_legend(
        &announced["semanticTokensProvider"],
        &capabilities["textDocument"]["semanticTokens"],
    )
}

/// 凡例と要求は、相手の宣言したものだけ。
fn check_legend(provider: &Value, declared: &Value) -> Checked {
    if provider.is_null() {
        return Ok(());
    }
    for name in ["tokenTypes", "tokenModifiers"] {
        ensure(
            list(&provider["legend"][name]).all(|used| includes(&declared[name], used)),
            &format!("相手の知らない {name}"),
        )?;
    }
    ensure(
        includes(&declared["formats"], &json!("relative")),
        "relative を受け取れない",
    )?;
    for name in ["full", "range"] {
        ensure(
            !is_supported(provider, name) || is_supported(&declared["requests"], name),
            &format!("相手は {name} を尋ねない"),
        )?;
    }
    Ok(())
}

/// 番号は凡例の中に収まり（凡例は、相手の宣言より多くならない）、名前は重ならない。
fn check_tokens(result: &Value, declared: &Value) -> Checked {
    let data: Vec<u64> = list(&result["data"]).filter_map(Value::as_u64).collect();
    ensure(data.len().is_multiple_of(5), "5 つずつでない")?;
    let kinds = list(&declared["tokenTypes"]).count() as u64;
    let modifiers = list(&declared["tokenModifiers"]).count();
    let mut before = None;
    for token in data.chunks(5) {
        let [line, start, length, kind, bits] = *token else {
            unreachable!();
        };
        ensure(length > 0, "長さのない名前")?;
        ensure(kind < kinds, "凡例にない種類")?;
        ensure(modifiers >= 64 || bits >> modifiers == 0, "凡例にない修飾")?;
        ensure(
            line > 0
                || declared["overlappingTokenSupport"] == true
                || before.is_none_or(|length| length <= start),
            "名前が重なっている",
        )?;
        before = Some(length);
    }
    Ok(())
}

fn check_hint(hint: &Value, asked: &Value) -> Checked {
    let at = position(&hint["position"]);
    ensure(
        position(&asked["start"]) <= at && at <= position(&asked["end"]),
        "尋ねた範囲の外",
    )?;
    let is_empty = match &hint["label"] {
        Value::String(label) => label.is_empty(),
        parts => list(parts).any(|part| part["value"] == ""),
    };
    ensure(!is_empty, "label が空")
}

/// `file:` でない文書は、相手の開いたもの（`opened`）を、書かれたままの URI でだけ指せる。ファイルの操作は、
/// ディスクにあるものだけにできる。
pub fn check_uris(result: &Value, opened: &HashSet<String>) -> Checked {
    let is_file = |uri: &str| uri.starts_with("file:");
    let check = |uri: &str| {
        ensure(
            is_file(uri) || opened.contains(uri),
            &format!("開いていない文書を指した: {uri}"),
        )
    };
    match result {
        Value::Array(items) => items.iter().try_for_each(|item| check_uris(item, opened)),
        Value::Object(items) => items.iter().try_for_each(|(name, value)| {
            match (name.as_str(), value) {
                ("uri" | "targetUri", Value::String(uri)) => check(uri)?,
                ("oldUri" | "newUri", Value::String(uri)) => {
                    ensure(is_file(uri), &format!("ファイルでないものの操作: {uri}"))?;
                }
                ("changes", Value::Object(changes)) => changes.keys().try_for_each(|k| check(k))?,
                _ => {}
            }
            check_uris(value, opened)
        }),
        _ => Ok(()),
    }
}

/// `accepted` は、相手の受け取れる形式。書いていないときの決まりは仕様にないので、装飾のない
/// `plaintext` だけを使うものとする。
fn check_markup(markup: &Value, accepted: &Value) -> Checked {
    match markup.get("kind") {
        Some(kind) => ensure(
            kind == "plaintext" || includes(accepted, kind),
            "受け取れない形式の説明",
        ),
        None => Ok(()),
    }
}

fn check_item(item: &Value, completion: &Value) -> Checked {
    let support = &completion["completionItem"];
    let kinds = &completion["completionItemKind"]["valueSet"];
    // `valueSet` のない相手は、`Text` から `Reference` までしか知らない。
    ensure(
        kinds.is_array() || item["kind"].as_u64().is_none_or(|kind| kind <= 18),
        "相手の知らない kind",
    )?;
    ensure(
        item["insertTextFormat"] != 2 || support["snippetSupport"] == true,
        "スニペットを受け取れない",
    )?;
    ensure(
        item["textEdit"].get("insert").is_none() || support["insertReplaceSupport"] == true,
        "InsertReplaceEdit を受け取れない",
    )?;
    for (name, needed) in [
        ("commitCharacters", "commitCharactersSupport"),
        ("deprecated", "deprecatedSupport"),
        ("preselect", "preselectSupport"),
        ("tags", "tagSupport"),
        ("insertTextMode", "insertTextModeSupport"),
        ("labelDetails", "labelDetailsSupport"),
    ] {
        ensure(
            item.get(name).is_none() || is_supported(support, needed),
            &format!("相手が {needed} を宣言していない"),
        )?;
    }
    check_markup(&item["documentation"], &support["documentationFormat"])?;
    // 主な編集とも、互いにも重ならない。
    let mut edits: Vec<&Value> = list(&item["additionalTextEdits"]).collect();
    edits.extend(
        item.get("textEdit")
            .filter(|edit| edit.get("range").is_some()),
    );
    check_apart(&edits)?;
    let mut starts: Vec<_> = edits
        .iter()
        .map(|edit| position(&edit["range"]["start"]))
        .collect();
    starts.sort_unstable();
    ensure(
        starts.windows(2).all(|pair| pair[0] != pair[1]),
        "候補の編集が同じ位置から始まる",
    )
}

/// 置き換える範囲は 1 行で、尋ねた位置を含む。
fn check_replaced(item: &Value, asked: &Value) -> Checked {
    let edit = &item["textEdit"];
    for range in ["range", "insert", "replace"].map(|name| &edit[name]) {
        let (start, end, asked) = (
            position(&range["start"]),
            position(&range["end"]),
            position(asked),
        );
        ensure(
            range.is_null() || (start.0 == end.0 && start <= asked && asked <= end),
            "textEdit が 1 行でないか、尋ねた位置を含まない",
        )?;
    }
    Ok(())
}

fn check_signatures(help: &Value, support: &Value) -> Checked {
    let support = &support["signatureInformation"];
    let has_null = |value: &Value| value.get("activeParameter").is_some_and(Value::is_null);
    let accepts_null = support["noActiveParameterSupport"] == true;
    ensure(
        accepts_null || !has_null(help),
        "activeParameter の null を受け取れない",
    )?;
    let mut signatures = list(&help["signatures"]);
    signatures.try_for_each(|signature| {
        ensure(
            signature.get("activeParameter").is_none() || support["activeParameterSupport"] == true,
            "署名ごとの activeParameter を受け取れない",
        )?;
        ensure(
            accepts_null || !has_null(signature),
            "activeParameter の null を受け取れない",
        )?;
        check_markup(&signature["documentation"], &support["documentationFormat"])?;
        let label = signature["label"].as_str().unwrap();
        list(&signature["parameters"]).try_for_each(|parameter| {
            match parameter["label"].as_str() {
                Some(text) => ensure(label.contains(text), "引数の label が署名の中にない"),
                None => ensure(
                    at_path(support, "parameterInformation.labelOffsetSupport") == true,
                    "引数の位置の label を受け取れない",
                ),
            }?;
            check_markup(&parameter["documentation"], &support["documentationFormat"])
        })
    })
}

fn check_symbols(symbols: &Value, support: &Value) -> Checked {
    // `DocumentSymbol` だけが持つ項目。
    let is_nested = |symbol: &Value| symbol.get("selectionRange").is_some();
    ensure(
        support["hierarchicalDocumentSymbolSupport"] == true || !list(symbols).any(is_nested),
        "DocumentSymbol を受け取れない",
    )?;
    list(symbols).try_for_each(|symbol| {
        check_symbol(symbol, support)?;
        if is_nested(symbol) {
            let (whole, name) = (&symbol["range"], &symbol["selectionRange"]);
            ensure(
                position(&whole["start"]) <= position(&name["start"])
                    && position(&name["end"]) <= position(&whole["end"]),
                "selectionRange が range の外にある",
            )?;
        }
        check_symbols(&symbol["children"], support)
    })
}

fn check_symbol(symbol: &Value, support: &Value) -> Checked {
    let kinds = &support["symbolKind"]["valueSet"];
    // `valueSet` のない相手は、`File` から `Array` までしか知らない。
    ensure(
        kinds.is_array() || symbol["kind"].as_u64().is_some_and(|kind| kind <= 18),
        "相手の知らない kind",
    )?;
    ensure(
        symbol.get("tags").is_none() || is_supported(support, "tagSupport"),
        "tags を受け取れない",
    )?;
    ensure(
        !symbol["name"].as_str().unwrap().trim().is_empty(),
        "名前が空",
    )
}

fn check_diagnostic(diagnostic: &Value, document: &Value) -> Checked {
    // 3.17 には `diagnostic` の下の宣言がなく、`publishDiagnostics` の下だけにある。
    let is_declared = |name: &str| {
        ["diagnostic", "publishDiagnostics"]
            .iter()
            .any(|feature| is_supported(&document[*feature], name))
    };
    for (name, needed) in [
        ("tags", "tagSupport"),
        ("relatedInformation", "relatedInformation"),
        ("codeDescription", "codeDescriptionSupport"),
        ("data", "dataSupport"),
    ] {
        ensure(
            diagnostic.get(name).is_none() || is_declared(needed),
            &format!("相手が {needed} を宣言していない"),
        )?;
    }
    ensure(
        diagnostic["message"].is_string() || document["diagnostic"]["markupMessageSupport"] == true,
        "文字列でない message を受け取れない",
    )
}

/// `edit` は、相手の受け取れる編集。
fn check_action(action: &Value, params: &Value, document: &Value, edit: &Value) -> Checked {
    let support = &document["codeAction"];
    let context = &params["context"];
    let is_command = action["command"].is_string();
    ensure(
        is_command || support["codeActionLiteralSupport"].is_object(),
        "Command のほかを受け取れない",
    )?;
    for (name, declared) in [
        ("isPreferred", "isPreferredSupport"),
        ("disabled", "disabledSupport"),
        ("data", "dataSupport"),
        ("tags", "tagSupport"),
    ] {
        ensure(
            action.get(name).is_none() || is_supported(support, declared),
            &format!("{name} を受け取れない"),
        )?;
    }
    // 種類は `.` で区切った階層で、上のものは下のものを含む。
    let kind = action["kind"].as_str().unwrap_or_default();
    let is_wanted = |only: &Value| {
        let only = only.as_str().unwrap_or_default();
        only.is_empty() || kind == only || kind.starts_with(&format!("{only}."))
    };
    ensure(
        context["only"].is_null() || list(&context["only"]).any(is_wanted),
        "求められていない種類",
    )?;
    ensure(
        list(&action["diagnostics"]).all(|fixed| includes(&context["diagnostics"], fixed)),
        "相手の知らない誤りを直すとした",
    )?;
    check_edit(&action["edit"], edit)
}

fn check_edit(edit: &Value, support: &Value) -> Checked {
    ensure(
        edit.get("changes").is_none() || edit.get("documentChanges").is_none(),
        "changes と documentChanges の両方がある",
    )?;
    ensure(
        edit.get("documentChanges").is_none() || support["documentChanges"] == true,
        "documentChanges を受け取れない",
    )?;
    ensure(
        edit.get("changeAnnotations").is_none() || is_supported(support, "changeAnnotationSupport"),
        "changeAnnotations を受け取れない",
    )?;
    let changes = edit["changes"].as_object().into_iter().flatten();
    for (_, edits) in changes {
        check_apart(&list(edits).collect::<Vec<_>>())?;
    }
    for change in list(&edit["documentChanges"]) {
        if let Some(kind) = change.get("kind") {
            ensure(
                includes(&support["resourceOperations"], kind),
                "ファイルの操作を受け取れない",
            )?;
        }
        let edits: Vec<&Value> = list(&change["edits"]).collect();
        ensure(
            support["snippetEditSupport"] == true
                || edits.iter().all(|edit| edit.get("snippet").is_none()),
            "SnippetTextEdit を受け取れない",
        )?;
        check_apart(&edits)?;
    }
    Ok(())
}

/// 編集の範囲が重ならないか。同じ位置への挿入は重なりではない。
fn check_apart(edits: &[&Value]) -> Checked {
    let ends = |edit: &&Value| {
        let range = &edit["range"];
        (position(&range["start"]), position(&range["end"]))
    };
    let mut ranges: Vec<_> = edits.iter().map(ends).collect();
    ranges.sort_unstable();
    ensure(
        ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "編集の範囲が重なっている",
    )
}
