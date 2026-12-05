#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use oxblade::{
    engine::{Environment, Limits, Options, RequestContext},
    error::{ErrorKind, Result},
    loader::{Loader, Source, missing_view},
    value::{Value, ValueMap},
};

struct Views(&'static [(&'static str, &'static str)]);

impl Loader for Views {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .iter()
            .find(|(view, _)| *view == name)
            .map(|(_, text)| Source::new(format!("{name}.blade.html"), *text))
            .ok_or_else(|| missing_view(name))
    }
}

#[test]
fn fragments_preserve_selection_order_and_use_one_render() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let env = Environment::builder(Views(&[(
        "page",
        "prefix @fragment('a'){{ hit() }}@endfragment/@fragment('b'){{ status }}@endfragment suffix",
    )]))
    .helper("hit", Arc::new(move |_| Ok(Value::Int(count.fetch_add(1, Ordering::SeqCst) as i64))))
    .build();
    let data = || [("status".into(), Value::string("ready"))].into();
    assert_eq!(
        env.render_fragment_layers(
            "page",
            [data()],
            &RequestContext::default(),
            Some(&["b", "a", "missing", "a"])
        )
        .unwrap(),
        "ready0prefix 0/ready suffix0"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        env.render_fragments("not-found", data(), Some(&[]))
            .unwrap(),
        ""
    );
    assert_eq!(
        env.render_fragments_if(false, "page", data(), Some(&["b"]))
            .unwrap(),
        "prefix 1/ready suffix"
    );
}

#[test]
fn selecting_repeated_fragments_checks_the_combined_output_limit() {
    let env = Environment::builder(Views(&[("page", "@fragment('a')test @endfragment")]))
        .options(Options {
            limits: Limits {
                output: 20,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let error = env
        .render_fragments("page", ValueMap::new(), Some(&["a", "a", "a"]))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
}

#[test]
fn fragment_parent_is_substituted_in_the_page_but_cannot_be_selected() {
    let env = Environment::builder(Views(&[
        ("layout", "@section('content')<b>base</b>@show"),
        (
            "page",
            concat!(
                "@extends('layout')\n",
                "@section('content')<p>@fragment('item')@parent()@endfragment</p>@endsection",
            ),
        ),
    ]))
    .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "<p><b>base</b></p>",
    );
    for error in [
        env.render_fragment_layers(
            "page",
            [ValueMap::new()],
            &RequestContext::default(),
            Some(&["item"]),
        )
        .unwrap_err(),
        env.render_layers(
            "page",
            [ValueMap::new()],
            &RequestContext::default(),
            Some("item"),
        )
        .unwrap_err(),
    ] {
        assert_eq!(error.kind, ErrorKind::Render);
        assert!(
            error
                .message
                .contains("a selected fragment cannot resolve `@parent`")
        );
        assert!(error.message.contains("page.blade.html:2:23"), "{error}");
    }
}

#[test]
fn debug_output_is_escaped_without_using_template_html_trust_and_dd_stops_nested_views() {
    let views = || {
        Views(&[
            (
                "nested",
                "line\n@dd('stop', {name: 42})\n{{ todo('not reached') }}",
            ),
            ("outer", "@include('nested')"),
        ])
    };
    let env = Environment::builder(views()).debug_directives(true).build();
    assert_eq!(
        env.render_str(
            "@dump(html)tail",
            [("html".into(), Value::html("<script>"))].into()
        )
        .unwrap(),
        "<pre class=\"oxblade-dump\">&quot;&lt;script&gt;&quot;</pre>tail"
    );
    let error = env.render("outer", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::DebugAbort);
    assert!(error.message.contains("nested.blade.html:2:1"), "{error}");
    assert!(
        error.message.contains("\"stop\"\n{\"name\": 42}"),
        "{error}"
    );
    assert_eq!(error.chain.len(), 2);

    let env = Environment::builder(views()).build();
    assert_eq!(
        env.render_str(
            "start @dump(todo('skip'))@dd(todo('skip'))end",
            ValueMap::new()
        )
        .unwrap(),
        "start end"
    );
}

#[test]
fn debug_dump_checks_resource_limits_and_fonts_use_the_registered_helper() {
    let env = Environment::builder(Views(&[]))
        .debug_directives(true)
        .options(Options {
            limits: Limits {
                expansion: 1,
                ..Limits::default()
            },
            ..Options::default()
        })
        .helper(
            "fonts",
            Arc::new(|args| {
                assert_eq!(args[0].as_str(), Some("body"));
                Ok(Value::html("<style></style>"))
            }),
        )
        .build();
    assert_eq!(
        env.render_str("@dd([1, 2])", ValueMap::new())
            .unwrap_err()
            .kind,
        ErrorKind::Limit
    );
    assert_eq!(
        env.render_str("@fonts('body')\n!", ValueMap::new())
            .unwrap(),
        "<style></style>!"
    );
}

#[test]
fn functional_attribute_mutation_rejects_malformed_names_and_escapes_text() {
    let env = Environment::builder(Views(&[(
        "components.test",
        "{{ attributes.offset_set(attributes.get('field'), '<x>') }}",
    )]))
    .build();
    let render = |field: &'static str| {
        env.render_str(
            "<x-test :field=\"field\" />",
            [("field".into(), Value::string(field))].into(),
        )
    };
    assert_eq!(
        render("value").unwrap(),
        "field=\"value\" value=\"&lt;x&gt;\""
    );
    assert!(
        render("value onload")
            .unwrap_err()
            .message
            .contains("invalid attribute name")
    );
}
