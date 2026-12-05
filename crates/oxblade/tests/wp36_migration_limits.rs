//! Bound intermediate results of PHP helpers used by migrated templates.
#![allow(clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::ErrorKind,
    loader::MemoryLoader,
};

#[test]
fn php_helpers_respect_render_limits() {
    for source in [
        "@let(a = php::array_fill(0, 1000000000, 'x'))",
        "@let(a = php::array_fill(0, 6, 'abcd'))",
        r#"@let(a = php::json_decode('[[[1]]]'))"#,
        r#"@let(a = php::json_decode('[0,0,0,0,0,0,0,0,0]'))"#,
        r#"@let(a = php::preg_match('/a/', 'abcdefghijklmnopqrstuvwxyz'))"#,
    ] {
        let mut views = MemoryLoader::new();
        views.insert("test", source);
        let env = Environment::builder(views)
            .options(Options {
                limits: Limits {
                    depth: 2,
                    output: 20,
                    expansion: 8,
                    ..Limits::default()
                },
                ..Options::default()
            })
            .build();
        let error = env.render("test", Default::default()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{source}: {error}");
    }
}

#[test]
fn array_fill_charges_borrowed_json_entries_and_text() {
    let views = MemoryLoader::new()
        .view("fill", "@let(filled = php::array_fill(0, count, input))ok")
        .view(
            "encode",
            "{{ php::json_encode(php::array_fill(0, count, input)) }}",
        );
    let env = Environment::builder(views)
        .options(Options {
            limits: Limits {
                output: 100,
                expansion: 8,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let input = serde_json::json!({"count": 2, "input": {"key": [1, 2]}});
    assert_eq!(env.render_json("fill", &input).unwrap(), "ok");
    assert_eq!(
        env.render_json("encode", &input).unwrap(),
        "[{&quot;key&quot;:[1,2]},{&quot;key&quot;:[1,2]}]"
    );
    for input in [
        serde_json::json!({"count": 3, "input": {"key": [1, 2]}}),
        serde_json::json!({"count": 2, "input": "a".repeat(51)}),
        serde_json::json!({"count": 2, "input": {"a".repeat(51): true}}),
    ] {
        let error = env.render_json("fill", &input).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    }
}

#[test]
fn php_values_share_an_entry_budget_across_subtrees_and_arguments() {
    let views = MemoryLoader::new()
        .view(
            "encode",
            r#"@let(result = php::json_encode([input, input]))"#,
        )
        .view("compare", r#"@let(result = php::loose_eq(input, input))"#);
    let env = Environment::builder(views)
        .options(Options {
            limits: Limits {
                expansion: 8,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    for (view, input) in [
        ("encode", serde_json::json!({"input": {"key": [1, 2, 3]}})),
        (
            "compare",
            serde_json::json!({"input": {"key": [1, 2, 3, 4]}}),
        ),
    ] {
        let error = env.render_json(view, &input).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    }
}

#[test]
fn php_echo_keeps_trusted_html_like_blade_e() {
    use oxblade::value::{Value, ValueMap};

    let views = MemoryLoader::new().view(
        "test",
        "[{{ php::echo(html ?? false) }}][{{ php::echo(text) }}][{{ php::echo(flag) }}]",
    );
    let env = Environment::builder(views).build();
    let mut data = ValueMap::new();
    data.insert("html".into(), Value::html("<b>bold</b>"));
    data.insert("text".into(), Value::string("<b>text</b>"));
    data.insert("flag".into(), Value::Bool(false));
    assert_eq!(
        env.render("test", data).unwrap(),
        "[<b>bold</b>][&lt;b&gt;text&lt;/b&gt;][]"
    );
}
