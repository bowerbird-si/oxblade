//! Numeric-string range behavior and limits.
#![allow(clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::ErrorKind,
    loader::MemoryLoader,
};

#[test]
fn numeric_string_ranges_use_the_comparison_boundary() {
    let mut views = MemoryLoader::new();
    views.insert(
        "test",
        "@for(i in 0..rows){{ i }}@endfor|@for(i in ('-1.2'..='2.5').rev()){{ i }},@endfor",
    );
    let env = Environment::builder(views).build();
    assert_eq!(
        env.render_json("test", &serde_json::json!({"rows": " +2.5e0 "}))
            .unwrap(),
        "012|2,1,0,-1,"
    );
}

#[test]
fn numeric_string_ranges_still_respect_render_limits() {
    let mut views = MemoryLoader::new();
    views.insert("test", "@for(i in 0..rows){{ i }}@endfor");
    let env = Environment::builder(views)
        .options(Options {
            limits: Limits {
                iterations: 3,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let error = env
        .render_json("test", &serde_json::json!({"rows": "3.1"}))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    let error = env
        .render_json("test", &serde_json::json!({"rows": "2px"}))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    assert_eq!(
        error.message,
        "expected integer or numeric string range bound, got non-numeric string"
    );
}

#[test]
fn large_bounds_keep_integer_precision_and_use_php_float_comparison() {
    let mut views = MemoryLoader::new();
    views.insert(
        "test",
        "@for(i in 9007199254740991..='9007199254740992.0'){{ i }};@endfor|@for(i in 9007199254740991..='9007199254740992'){{ i }};@endfor",
    );
    assert_eq!(
        Environment::builder(views)
            .build()
            .render("test", Default::default())
            .unwrap(),
        "9007199254740991;9007199254740992;9007199254740993;|9007199254740991;9007199254740992;"
    );
}

#[test]
fn php_array_helpers_bound_nested_and_combined_entries() {
    for template in [
        "{{ php::json_encode(php::array_merge(a, b)) }}",
        "{{ php::json_encode(php::array_unique(a)) }}",
        "{{ php::array_search(0, a) }}",
    ] {
        let mut views = MemoryLoader::new();
        views.insert("test", template);
        let env = Environment::builder(views)
            .options(Options {
                limits: Limits {
                    expansion: 4,
                    ..Limits::default()
                },
                ..Options::default()
            })
            .build();
        let data = serde_json::json!({"a": [[0, 1, 2, 3]], "b": [0]});
        let err = env.render_json("test", &data).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    }
    let mut views = MemoryLoader::new();
    views.insert("test", "{{ php::json_encode(php::array_merge(a, b)) }}");
    let env = Environment::builder(views)
        .options(Options {
            limits: Limits {
                expansion: 3,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let data = serde_json::json!({"a": [1, 2], "b": [3, 4]});
    assert_eq!(
        env.render_json("test", &data).unwrap_err().kind,
        ErrorKind::Limit
    );
}
