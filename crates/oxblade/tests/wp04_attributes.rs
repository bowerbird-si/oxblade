#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    attributes::{AttributeBag, AttributeError, AttributeValue, Attributes, CssEntry},
    encode::{e, e_with_double_encode, json as encode_json},
};
use serde_json::{Value, json};

fn attribute(value: &Value) -> AttributeValue {
    match value {
        Value::Null => AttributeValue::Null,
        Value::Bool(value) => AttributeValue::Bool(*value),
        Value::Number(value) => AttributeValue::Integer(value.as_i64().unwrap()),
        Value::String(value) => AttributeValue::Text(value.clone()),
        Value::Object(object) => {
            let (kind, raw) = object.iter().next().unwrap();
            match kind.as_str() {
                "float" => AttributeValue::Float(f64::from_bits(
                    u64::from_str_radix(raw.as_str().unwrap(), 16).unwrap(),
                )),
                "html" => AttributeValue::Html(text(raw).to_owned()),
                "stringable" => AttributeValue::Stringable(text(raw).to_owned()),
                "escapable" => AttributeValue::Escapable {
                    text: text(&raw[0]).to_owned(),
                    escape: boolean(&raw[1]),
                },
                "prepended" => AttributeValue::Prepended(Box::new(attribute(raw))),
                "array" => AttributeValue::Array(attributes(raw)),
                _ => panic!("unknown oracle fixture: {value}"),
            }
        }
        _ => panic!("unknown oracle fixture: {value}"),
    }
}

fn attributes(entries: &Value) -> Attributes {
    list(entries)
        .iter()
        .map(|pair| {
            let key = match &pair[0] {
                Value::Number(key) => key.to_string(),
                value => text(value).to_owned(),
            };
            (key, attribute(&pair[1]))
        })
        .collect()
}

fn tag(value: &AttributeValue) -> Value {
    match value {
        AttributeValue::Null => Value::Null,
        AttributeValue::Bool(value) => json!(value),
        AttributeValue::Integer(value) => json!(value),
        AttributeValue::Float(value) => json!({"float": format!("{:016x}", value.to_bits())}),
        AttributeValue::Text(value) => json!(value),
        AttributeValue::Html(value) => json!({"html": value}),
        AttributeValue::Stringable(value) => json!({"stringable": value}),
        AttributeValue::Escapable { text, escape } => json!({"escapable": [text, escape]}),
        AttributeValue::Prepended(value) => json!({"prepended": tag(value)}),
        AttributeValue::Array(values) => tag_attributes(values),
        value => panic!("missing oracle input representation for {value:?}"),
    }
}

fn tag_attributes(values: &Attributes) -> Value {
    json!({"array": entries(values)})
}

fn entries(values: &Attributes) -> Vec<Value> {
    values
        .iter()
        .map(|(key, value)| {
            let key = match key.parse::<i64>() {
                Ok(integer) if integer.to_string() == *key => json!(integer),
                _ => json!(key),
            };
            json!([key, tag(value)])
        })
        .collect()
}

fn html_result(result: Result<String, AttributeError>) -> Value {
    match result {
        Ok(html) => json!({"output": html}),
        Err(AttributeError::ArrayAsText) => error(),
        Err(error) => panic!("unexpected attribute error: {error}"),
    }
}

fn error() -> Value {
    json!({"error": "array"})
}

fn bag_result(result: Result<AttributeBag, AttributeError>) -> Value {
    result.map_or_else(|_| error(), |bag| snapshot(&bag))
}

fn snapshot(bag: &AttributeBag) -> Value {
    json!({"raw": entries(bag.all()), "html": html_result(bag.to_html())})
}

fn boolean(value: &Value) -> bool {
    value.as_bool().unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

fn keys(value: &Value) -> Vec<&str> {
    list(value).iter().map(text).collect()
}

fn filter_operation(op: &str, bag: &AttributeBag, keys: &[&str]) -> Value {
    match op {
        "only" => snapshot(&bag.only(keys)),
        "except" => snapshot(&bag.except(keys)),
        "all_for" => tag_attributes(&bag.all_for(keys)),
        "where_starts_with" => snapshot(&bag.where_starts_with(keys)),
        "where_doesnt_start_with" => snapshot(&bag.where_doesnt_start_with(keys)),
        "that_start_with" => snapshot(&bag.that_start_with(keys)),
        "only_props" => snapshot(&bag.only_props(keys)),
        "except_props" => snapshot(&bag.except_props(keys)),
        "has" => json!(bag.has(keys)),
        "has_any" => json!(bag.has_any(keys)),
        "missing" => json!(bag.missing(keys)),
        _ => unreachable!("unknown filter operation: {op}"),
    }
}

enum ConditionalOutput {
    Bag(AttributeBag),
    Text(&'static str),
}

impl From<AttributeBag> for ConditionalOutput {
    fn from(bag: AttributeBag) -> Self {
        Self::Bag(bag)
    }
}

fn run_case(op: &str, mut bag: AttributeBag, args: &Value) -> Value {
    match op {
        "bag" => snapshot(&bag),
        "merge" => bag_result(bag.merge(&attributes(&args[1]), boolean(&args[0]))),
        "class" | "style" => {
            let entries: Vec<_> = list(args)
                .iter()
                .map(|item| match &item[1] {
                    Value::Bool(condition) => CssEntry::If(text(&item[0]), *condition),
                    _ => CssEntry::Always(text(&item[0])),
                })
                .collect();
            bag_result(if op == "class" {
                bag.class(&entries)
            } else {
                bag.style(&entries)
            })
        }
        "get" => tag(&bag.get_or_else(text(args), || "fallback".into())),
        "first" => tag(&bag.first_or_else(|| "fallback".into())),
        "offset_exists" => json!(bag.offset_exists(text(args))),
        "offset_get" => {
            assert_eq!(
                bag.offset_get(text(args)).unwrap_or(&AttributeValue::Null),
                &bag[text(args)]
            );
            tag(&bag[text(args)])
        }
        "index_mutation" => {
            bag.offset_set(text(args), "&NEW");
            bag.offset_unset("disabled");
            snapshot(&bag)
        }
        "is_empty" => bag
            .is_empty()
            .map_or_else(|_| error(), |empty| json!(empty)),
        "is_not_empty" => bag
            .is_not_empty()
            .map_or_else(|_| error(), |empty| json!(empty)),
        "all" => tag_attributes(bag.all()),
        "get_attributes" => tag_attributes(bag.get_attributes()),
        "iterator" => tag_attributes(
            &(&bag)
                .into_iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        "json_bytes" => json!(encode_json(&bag, None, None).unwrap()),
        "json_serialize" => tag_attributes(bag.json_serialize()),
        "to_array" => tag_attributes(&bag.to_array()),
        "invoke" => bag
            .invoke(&attributes(args))
            .map_or_else(|_| error(), |html| json!(html)),
        "filter" => snapshot(
            &bag.filter(|value, key| matches!(value, AttributeValue::Text(_)) && key.contains('-')),
        ),
        "extract_prop_names" => tag_attributes(
            &AttributeBag::extract_prop_names(&keys(args))
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v.into()))
                .collect(),
        ),
        "prepends" => tag(&bag.prepends(text(args))),
        "when" | "unless" | "when_null" | "unless_null" => {
            let callback = |bag: &AttributeBag, condition| {
                Some(bag.only(&[if condition { "id" } else { "class" }]))
            };
            let otherwise = |bag: &AttributeBag, _| Some(bag.only(&["style"]));
            snapshot(&match op {
                "when_null" => bag.when(boolean(args), |_, _| None),
                "unless_null" => bag.unless(boolean(args), |_, _| None),
                "when" if boolean(&args[1]) => {
                    bag.when_else(boolean(&args[0]), callback, otherwise)
                }
                "when" => bag.when(boolean(&args[0]), callback),
                "unless" if boolean(&args[1]) => {
                    bag.unless_else(boolean(&args[0]), callback, otherwise)
                }
                _ => bag.unless(boolean(&args[0]), callback),
            })
        }
        "when_scalar" | "unless_scalar" => {
            let callback = |_: &AttributeBag, _| Some(ConditionalOutput::Text("selected"));
            let output = if op == "when_scalar" {
                bag.when(boolean(args), callback)
            } else {
                bag.unless(boolean(args), callback)
            };
            match output {
                ConditionalOutput::Bag(bag) => snapshot(&bag),
                ConditionalOutput::Text(text) => json!(text),
            }
        }
        "bound" => {
            bag.insert_bound(text(&args[0]), attribute(&args[1]));
            snapshot(&bag)
        }
        "literal" => {
            bag.insert_literal("literal", text(args));
            snapshot(&bag)
        }
        "literal_echo" => {
            bag.insert_literal("title", format!("before {} after", e(text(args))));
            snapshot(&bag)
        }
        "bare" => {
            for name in ["required", "wire:model", "x-data"] {
                bag.insert_bound(name, AttributeValue::Bool(true));
            }
            snapshot(&bag)
        }
        "forward" => bag_result(AttributeBag::new(attributes(args)).forward(&bag)),
        "set_attributes" => {
            bag.set_attributes(attributes(args));
            snapshot(&bag)
        }
        _ => filter_operation(op, &bag, &keys(args)),
    }
}

// Keep the PHP oracle's key order and value content, adjusting its quoting for HTML.
fn secure_oracle_html(mut oracle: &str) -> String {
    let mut html = String::new();
    while let Some((name, mut rest)) = oracle.split_once("=\"") {
        html.push_str(name);
        html.push_str("=\"");
        let mut value = String::new();
        loop {
            let (before, after) = rest.split_once('"').expect("oracle quotes close");
            if let Some(before) = before.strip_suffix('\\') {
                value.push_str(before);
                value.push('"');
                rest = after;
            } else {
                value.push_str(before);
                oracle = after;
                break;
            }
        }
        html.push_str(
            &value
                .split('\'')
                .map(|part| e_with_double_encode(part, false))
                .collect::<Vec<_>>()
                .join("'"),
        );
        html.push('"');
    }
    assert!(
        oracle.is_empty(),
        "unexpected bytes in oracle attributes: {oracle}"
    );
    html
}

fn expected(case: &Value) -> Value {
    let mut expected = case["expected"].clone();
    if let Some(html) = expected
        .get("html")
        .and_then(|html| html.get("output"))
        .and_then(Value::as_str)
    {
        expected["html"]["output"] = json!(secure_oracle_html(html));
    } else if case["op"] == "invoke"
        && let Some(html) = expected.as_str()
    {
        expected = json!(secure_oracle_html(html));
    }
    if case["op"] == "merge"
        && case["args"][0] == true
        && let Some(raw) = expected.get_mut("raw").and_then(Value::as_array_mut)
    {
        for entry in raw {
            if let Some(value) = entry[1]["prepended"].as_str() {
                entry[1]["prepended"] = json!(e(value));
            }
        }
    }
    expected
}

#[test]
fn attribute_bag_matches_laravel_13() {
    let mut failures = Vec::new();
    for line in include_str!("../../../conformance/encode/attributes.jsonl").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let bag = AttributeBag::new(attributes(&case["input"]));
        let op = text(&case["op"]);
        let args = &case["args"];
        let actual = run_case(op, bag, args);
        let expected = expected(&case);
        if actual != expected {
            failures.push(format!(
                "{op} with {args}: expected {expected}, got {actual}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
