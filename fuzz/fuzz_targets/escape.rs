//! `e()` agrees with a reference implementation and decodes back to its input; escaped echoes use it.

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxblade::{
    encode::{e, e_with_double_encode},
    engine::Environment,
    error::Result,
    loader::{Loader, Source},
    value::{Value, ValueMap},
};

struct Views;

impl Loader for Views {
    fn load(&self, name: &str) -> Result<Source> {
        Ok(Source::new(
            name,
            r#"<p>{{ v }}</p><a title="{{ v }}" data-x='{{ v }}'>{{ v }}</a>"#,
        ))
    }
}

fn reference(input: &str) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            other => out.push(other),
        }
    }
    out
}

fn decode(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&amp;", "&")
}

fuzz_target!(|data: &[u8]| {
    let Ok(input) = std::str::from_utf8(data) else {
        return;
    };
    let escaped = e(input);
    assert_eq!(escaped, reference(input));
    assert_eq!(decode(&escaped), input);
    assert!(!escaped.contains(['<', '>', '"', '\'']));
    assert_eq!(
        e_with_double_encode(&escaped, false),
        escaped,
        "escaping must be stable without double encoding"
    );
    let twice = e_with_double_encode(input, false);
    assert!(!twice.contains(['<', '>', '"', '\'']));

    let mut values = ValueMap::new();
    values.insert("v".into(), Value::string(input));
    let engine = Environment::builder(Views).build();
    let output = engine
        .render("main", values)
        .expect("a plain string always renders");
    let expected =
        format!(r#"<p>{escaped}</p><a title="{escaped}" data-x='{escaped}'>{escaped}</a>"#);
    assert_eq!(output, expected);
});
