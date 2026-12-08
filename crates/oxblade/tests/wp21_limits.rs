#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    engine::{Environment, Limits, Options},
    error::{ErrorKind, Result},
    loader::{Loader, Source},
    value::{Value, ValueMap},
};
use serde_json::json;

struct Template<'a>(&'a str);

impl Loader for Template<'_> {
    fn load(&self, name: &str) -> Result<Source> {
        Ok(Source::new(name, self.0))
    }
}

fn render(template: &str, limits: Limits, values: ValueMap<'_>) -> Result<String> {
    Environment::builder(Template(template))
        .options(Options::default().with_limits(limits))
        .build()
        .render("main", values)
}

#[test]
fn formatting_checks_the_byte_limit_at_the_call() {
    for (call, expected) in [
        ("'x'.pad_both(4, '猫犬')", "猫x猫犬"),
        ("php::sprintf('%2$0*1$s', 10, 'a')", "000000000a"),
        ("sprintf('%.*f', 8, 1.5)", "1.50000000"),
        ("number_format(1234.5, 2, '·', ' ')", "1 234·50"),
    ] {
        let template = format!("{{{{ {call} }}}}");
        let limits = Limits::default().with_output(expected.len());
        assert_eq!(
            render(&template, limits, ValueMap::new()).unwrap(),
            expected
        );

        let limits = Limits::default().with_output(expected.len() - 1);
        let error = render(&template, limits, ValueMap::new()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{call}: {error}");
        assert_eq!(error.span.unwrap().slice(&template), Some(call));
    }

    let template = "{{ php::sprintf('%.*f', 1000, 1.5) }}";
    let limits = Limits::default().with_output(100);
    let error = render(template, limits, ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(
        error.span.unwrap().slice(template),
        Some("php::sprintf('%.*f', 1000, 1.5)")
    );
}

#[test]
fn flat_map_and_flatten_respect_the_configured_expansion() {
    let data = json!([1, 2]);
    for expression in ["data.flat_map(|_| data)", "data.map(|_| data).flatten()"] {
        let template = format!("{{{{ {expression}.len() }}}}");
        let values = || ValueMap::from([("data".into(), Value::Json(&data))]);
        let limits = Limits::default().with_expansion(4);
        assert_eq!(render(&template, limits, values()).unwrap(), "4");
        let limits = Limits::default().with_expansion(3);
        let error = render(&template, limits, values()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert_eq!(error.span.unwrap().slice(&template), Some(expression));
    }
}

#[test]
fn collection_and_php_traversals_use_configured_depth() {
    let data = json!([[[1]]]);
    let values = || ValueMap::from([("data".into(), Value::Json(&data))]);
    for call in [
        "data.flatten().len()",
        "data.to_json()",
        "php::json_encode(data)",
    ] {
        let template = format!("{{{{ {call} }}}}");
        let limits = Limits::default().with_depth(1);
        let error = render(&template, limits, values()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{call}: {error}");
        let limits = Limits::default().with_depth(4);
        assert!(render(&template, limits, values()).is_ok(), "{call}");
    }
}
