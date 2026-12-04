//! Checks integer precision, float round trips, and script and attribute delimiters in default
//! `@json` and `@js` output.

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxblade::encode::{JsonFlags, js, json};
use serde_json::Value;

fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) if a.is_i64() || a.is_u64() => a == b,
        // A float can serialize as an integer, and serde_json's default float parser can round.
        (Value::Number(a), Value::Number(b)) => {
            a == b || {
                let (a, b) = (
                    a.as_f64().unwrap_or(f64::NAN),
                    b.as_f64().unwrap_or(f64::NAN),
                );
                a == b || (a - b).abs() <= a.abs().max(b.abs()) * 1e-14
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
        }
        (a, b) => a == b,
    }
}

/// Decodes the body of a JavaScript string literal written with JSON's escapes.
fn unescape(body: &str) -> String {
    let mut out = String::new();
    let mut chars = body.chars();
    let mut units: Vec<u16> = Vec::new();
    let flush = |units: &mut Vec<u16>, out: &mut String| {
        out.push_str(&String::from_utf16(units).expect("escapes form valid UTF-16"));
        units.clear();
    };
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            flush(&mut units, &mut out);
            out.push(ch);
            continue;
        }
        let escape = chars.next().expect("a backslash is never last");
        if escape == 'u' {
            let hex: String = chars.by_ref().take(4).collect();
            units.push(u16::from_str_radix(&hex, 16).expect("four hex digits"));
            continue;
        }
        flush(&mut units, &mut out);
        out.push(match escape {
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '\\' | '/' | '"' | '\'' => escape,
            other => panic!("unexpected escape \\{other}"),
        });
    }
    flush(&mut units, &mut out);
    out
}

fuzz_target!(|data: &[u8]| {
    let Ok(value) = serde_json::from_slice::<Value>(data) else {
        return;
    };

    let text = json(&value, None, None).expect("any parsed JSON value encodes");
    assert!(text.is_ascii(), "@json output is ASCII: {text}");
    assert!(
        !text.contains(['<', '>', '&', '\'']),
        "@json output has no markup characters: {text}"
    );
    let decoded: Value = serde_json::from_str(&text).expect("@json output is JSON");
    assert!(same(&value, &decoded), "{value} != {decoded}");

    let script = js(&value, JsonFlags::default(), None).expect("any parsed JSON value encodes");
    assert!(
        !script.contains(['<', '>', '&', '\u{2028}', '\u{2029}']),
        "@js output: {script}"
    );
    let decoded: Value = if let Some(body) = script
        .strip_prefix("JSON.parse('")
        .and_then(|rest| rest.strip_suffix("')"))
    {
        assert!(
            !body.contains('\''),
            "unescaped quote inside the literal: {script}"
        );
        serde_json::from_str(&unescape(body)).expect("JSON.parse argument is JSON")
    } else if let Some(body) = script
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        assert!(
            !body.contains('\''),
            "unescaped quote inside the literal: {script}"
        );
        Value::String(unescape(body))
    } else {
        assert!(!script.contains('\''), "{script}");
        serde_json::from_str(&script).expect("bare @js output is JSON")
    };
    assert!(same(&value, &decoded), "{value} != {decoded} via {script}");
});
