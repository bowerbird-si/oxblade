//! The expression and statement parsers never panic, and what parses evaluates without panicking.

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxblade::{
    engine::{Environment, Limits, Options},
    error::{Error, Result},
    loader::{Loader, Source, missing_view},
    span::{FileId, Span},
    syntax,
    value::{Value, ValueMap},
};

struct One(String);

impl Loader for One {
    fn load(&self, name: &str) -> Result<Source> {
        if name == "main" {
            Ok(Source::new(name, self.0.as_str()))
        } else {
            Err(missing_view(name))
        }
    }
}

fn sample() -> serde_json::Value {
    serde_json::json!({
        "n": 7, "f": 2.5, "s": "O'Reilly <b>&amp;</b>", "t": true, "none": null,
        "list": [3, 1, 2, "x"], "rows": [{"id": 1, "name": "a"}, {"id": 2, "name": "b"}],
        "map": {"a": 1, "b": [1, 2], "c": {"d": "e"}},
    })
}

fuzz_target!(|data: &[u8]| {
    let Ok(source) = std::str::from_utf8(data) else {
        return;
    };
    let span = Span::new(
        FileId(0),
        0,
        u32::try_from(source.len()).unwrap_or(u32::MAX),
    );
    let _: Result<_> = syntax::parse_arguments(source, span);
    let _: Result<_> = syntax::parse_pattern(source, span);
    let _: Result<_> = syntax::parse_iteration(source, span);
    let _: Result<_> = syntax::parse_binding(source, span);
    let _: Result<_> = syntax::parse_statements(source, span);
    let _: Result<_> = syntax::parse_statement(source, span);
    let _: Result<_> = syntax::parse_fields(source, span);
    let _: Result<_> = syntax::parse_injection(source, span);
    let _: Result<String> = syntax::parse_import(source, span);
    let (_, errors): (_, Vec<Error>) = syntax::parse_code(source, span);
    drop(errors);
    if syntax::parse_expression(source, span).is_ok()
        && !source.contains("}}")
        && !source.contains("!!}")
    {
        let data = sample();
        let mut values = ValueMap::new();
        if let Some(object) = data.as_object() {
            for (key, value) in object {
                values.insert(key.clone(), Value::Json(value));
            }
        }
        let limits = Limits {
            depth: 8,
            output: 64 * 1024,
            iterations: 2_000,
            expansion: 2_000,
        };
        let engine = Environment::builder(One(format!("{{{{ {source} }}}}")))
            .options(Options {
                limits,
                ..Options::default()
            })
            .build();
        if let Ok(output) = engine.render("main", values) {
            assert!(output.len() <= limits.output);
        }
    }
});
