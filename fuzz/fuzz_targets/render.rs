//! Rendering arbitrary templates over arbitrary data never panics, and the configured limits hold.
//!
//! Input layout: the template, a NUL byte, then the JSON data. A form feed in the template starts another
//! view; `include`s, layouts and components resolve to those views by name, so self-recursion is common.

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxblade::{
    engine::{Environment, Limits, Options},
    error::Result,
    loader::{Loader, Source},
    value::{Value, ValueMap},
};

struct Views(Vec<String>);

impl Loader for Views {
    fn load(&self, name: &str) -> Result<Source> {
        let index = if name == "main" {
            0
        } else {
            name.bytes().fold(7usize, |hash, byte| {
                hash.wrapping_mul(31).wrapping_add(usize::from(byte))
            }) % self.0.len()
        };
        Ok(Source::new(name, self.0[index].as_str()))
    }
}

const LIMITS: Limits = Limits::new()
    .with_depth(12)
    .with_output(64 * 1024)
    .with_iterations(2_000)
    .with_expansion(2_000);

fuzz_target!(|data: &[u8]| {
    let (template, json) = match data.iter().position(|byte| *byte == 0) {
        Some(index) => (&data[..index], &data[index + 1..]),
        None => (data, &b"{}"[..]),
    };
    let Ok(template) = std::str::from_utf8(template) else {
        return;
    };
    let json: serde_json::Value = serde_json::from_slice(json).unwrap_or_default();
    let mut values = ValueMap::new();
    match &json {
        serde_json::Value::Object(object) => {
            for (key, value) in object {
                values.insert(key.clone(), Value::Json(value));
            }
        }
        other => {
            values.insert("v".into(), Value::Json(other));
        }
    }
    let views = template.split('\u{c}').map(str::to_owned).collect();
    for double_encode in [true, false] {
        let engine = Environment::builder(Views(Vec::clone(&views)))
            .options(
                Options::new()
                    .with_double_encode(double_encode)
                    .with_limits(LIMITS),
            )
            .build();
        if let Ok(output) = engine.render("main", values.clone()) {
            assert!(
                output.len() <= LIMITS.output,
                "output limit exceeded: {}",
                output.len()
            );
        }
    }
});
