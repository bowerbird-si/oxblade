#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    engine::{Environment, Limits, Options, RequestContext},
    error::{ErrorKind, Result},
    loader::{Loader, Source, missing_view},
    value::{Value, ValueMap},
};
use serde_json::json;

struct Views<'a>(&'a [(&'a str, &'a str)]);

impl Loader for Views<'_> {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .iter()
            .find(|(view, _)| *view == name)
            .map(|(_, text)| Source::new(format!("{name}.blade.html"), *text))
            .ok_or_else(|| missing_view(name))
    }
}

#[test]
fn legacy_attribute_maps_escape_text_once() {
    let env = Environment::builder(Views(&[(
        "panel",
        "{{ attributes }}|{{ header.attributes }}",
    )]))
    .build();
    let data = ValueMap::from([("text".into(), Value::string("\"<&"))]);
    let template = "@component('panel', {attributes: {title: text}})@slot('header', None, {title: text})header @endslot @endcomponent";
    assert_eq!(
        env.render_str(template, data).unwrap(),
        "title=\"&quot;&lt;&amp;\"|title=\"&quot;&lt;&amp;\""
    );
}

#[test]
fn names_are_validated_in_every_dynamic_bag_path() {
    let env = Environment::builder(Views(&[("components.panel", "{{ attributes }}")])).build();
    let map = json!({"title onload": "x"});
    for template in [
        "@component('components.panel', {attributes: values}) @endcomponent",
        "@component('components.panel')@slot('header', None, values)header @endslot @endcomponent",
        "{{ attributes.merge(values) }}",
        "{{ attributes(values) }}",
        "{{ attributes.set_attributes(values) }}",
    ] {
        let data = ValueMap::from([
            ("attributes".into(), Value::Null),
            ("values".into(), Value::Json(&map)),
        ]);
        let rendered = if template.starts_with("@component") {
            env.render_str(template, data)
        } else {
            Environment::builder(Views(&[("components.panel", template)]))
                .build()
                .render_str("<x-panel :values=\"values\"/>", data)
        };
        assert!(
            rendered
                .unwrap_err()
                .message
                .contains("invalid attribute name"),
            "{template}"
        );
    }
    assert!(
        env.render_component(
            "panel",
            ValueMap::from([("title onload".into(), Value::string("x"))])
        )
        .unwrap_err()
        .message
        .contains("invalid attribute name")
    );
}

#[test]
fn absent_prepend_default_is_escaped() {
    let env = Environment::builder(Views(&[(
        "components.panel",
        "{{ attributes.merge({title: attributes.prepends(text)}) }}",
    )]))
    .build();
    assert_eq!(
        env.render_str(
            "<x-panel :text=\"text\"/>",
            ValueMap::from([("text".into(), Value::string("<&\""))])
        )
        .unwrap(),
        "title=\"&lt;&amp;&quot;\" text=\"&lt;&amp;&quot;\""
    );
}

#[test]
fn directives_encode_plain_fallbacks_and_fields() {
    let env = Environment::builder(Views(&[(
        "panel",
        "@stack('missing', data)|@method(data)|@csrf|{{ csrf_field() }}",
    )]))
    .build();
    let request = RequestContext::default()
        .with_session(ValueMap::from([("_token".into(), Value::string("<&\""))]));
    let token =
        "<input type=\"hidden\" name=\"_token\" value=\"&lt;&amp;&quot;\" autocomplete=\"off\">";
    assert_eq!(
        env.render_layers(
            "panel",
            [ValueMap::from([("data".into(), Value::string("<&\""))])],
            &request,
            None
        )
        .unwrap(),
        format!(
            "&lt;&amp;&quot;|<input type=\"hidden\" name=\"_method\" value=\"&lt;&amp;&quot;\">|{token}|{token}"
        )
    );
}

#[test]
fn attribute_conversion_is_bounded_by_depth_and_total_entries() {
    let env = Environment::builder(Views(&[("panel", "ok")]))
        .options(Options::default().with_limits(Limits::default().with_depth(4).with_expansion(4)))
        .build();
    for data in [
        json!({"value": [[[[[0]]]]]}),
        json!({"value": [[1,2], [3,4]]}),
    ] {
        let error = env
            .render_str(
                "@component('panel', {attributes: data}) @endcomponent",
                ValueMap::from([("data".into(), Value::Json(&data))]),
            )
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
    }
}

#[test]
fn encoding_and_css_observe_the_configured_expansion_budget() {
    let env = Environment::builder(Views(&[]))
        .options(Options::default().with_limits(Limits::default().with_expansion(2)))
        .build();
    let data = json!(["one", "two", "three"]);
    for source in [
        "@json(data)",
        "@js(data)",
        "@class(data)",
        "@style(data)",
        "{{ json(data) }}",
    ] {
        let error = env
            .render_str(
                source,
                ValueMap::from([("data".into(), Value::Json(&data))]),
            )
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{source}");
    }
}

#[test]
fn diagnostics_redact_lookup_data() {
    let env = Environment::builder(Views(&[])).build();
    let data = || {
        ValueMap::from([(
            "name".into(),
            Value::string("private-request-value".repeat(200)),
        )])
    };
    for source in ["@include(name)", "@includeFirst([name])"] {
        let error = env.render_str(source, data()).unwrap_err();
        assert!(
            !error.to_string().contains("private-request-value"),
            "{error}"
        );
        assert!(error.message.len() < 200);
    }
}

#[test]
fn json_encodes_large_unsigned_integers_exactly() {
    let data = json!([u64::MAX]);
    let env = Environment::builder(Views(&[])).build();
    let values = ValueMap::from([("data".into(), Value::Json(&data))]);
    assert_eq!(
        env.render_str("@json(data)|@js(data)", values).unwrap(),
        "[18446744073709551615]|JSON.parse('[18446744073709551615]')"
    );
}

#[test]
fn echo_and_display_preserve_large_unsigned_json_integers() {
    let loader = Views(&[
        (
            "v",
            "{{ n }}|{{{ n }}}|<i data-id=\"{{ n }}\">{{ nested.n }}|{{ list[0] }}</i>|<x-id id=\"{{ n }}\" />",
        ),
        ("plain", "{{ n }}"),
        ("components.id", "<b {{ attributes }}></b>"),
    ]);
    let env = Environment::builder(loader).build();
    let plain_env = Environment::builder(Views(&[("plain", "{{ n }}")]))
        .plain_text(true)
        .build();

    for (raw, expected) in [
        ("18446744073709551615", "18446744073709551615"),
        ("9223372036854775808", "9223372036854775808"),
        ("9223372036854775807", "9223372036854775807"),
        ("-9223372036854775808", "-9223372036854775808"),
        ("0", "0"),
        ("1.5", "1.5"),
        ("1e20", "100000000000000000000"),
    ] {
        let data: serde_json::Value = serde_json::from_str(&format!(
            r#"{{"n":{raw},"nested":{{"n":{raw}}},"list":[{raw}]}}"#
        ))
        .unwrap();
        assert_eq!(
            env.render_json("v", &data).unwrap(),
            format!(
                r#"{expected}|{expected}|<i data-id="{expected}">{expected}|{expected}</i>|<b id="{expected}"></b>"#
            ),
            "{raw}"
        );
        assert_eq!(
            plain_env.render_json("plain", &data).unwrap(),
            expected,
            "{raw}"
        );
        assert_eq!(
            Value::Json(&data["n"]).display().unwrap(),
            expected,
            "{raw}"
        );
    }
}

#[test]
fn blade_empty_uses_php_empty_semantics() {
    let env = Environment::builder(Views(&[])).build();
    for input in [
        json!(false),
        json!(0),
        json!(0.0),
        json!("0"),
        json!(""),
        json!([]),
        json!({}),
        json!(null),
    ] {
        assert_eq!(
            env.render_str(
                "@empty(value)T @else F @endempty",
                ValueMap::from([("value".into(), Value::Json(&input))])
            )
            .unwrap(),
            "T "
        );
    }
    assert_eq!(
        env.render_str("@empty(' ')T @else F @endempty", ValueMap::new())
            .unwrap(),
        "F "
    );
}

#[test]
fn legacy_echo_double_encodes_independently_of_regular_echo() {
    let env = Environment::builder(Views(&[]))
        .options(Options::default().with_double_encode(false))
        .build();
    let data = ValueMap::from([("text".into(), Value::string("&copy; &#42; &#xa0;"))]);
    assert_eq!(
        env.render_str("{{ text }}|{{{ text }}}", data).unwrap(),
        "&copy; &#42; &#xa0;|&amp;copy; &amp;#42; &amp;#xa0;"
    );
}

#[test]
fn numeric_continue_restores_loop_metadata() {
    let env = Environment::builder(Views(&[])).build();
    let template = "@foreach(i in [1, 2])@foreach(j in [1, 2]){{ loop.depth }}@continue(2)@endforeach @endforeach";
    assert_eq!(env.render_str(template, ValueMap::new()).unwrap(), "22");
}

#[test]
fn blade_comments_inside_quoted_echo_source_are_removed() {
    let env = Environment::builder(Views(&[])).build();
    assert_eq!(
        env.render_str(
            r#"{{ "A{{-- B --}}C" }}{{ "{{-- mo --}}" }}"#,
            ValueMap::new()
        )
        .unwrap(),
        "AC"
    );
}

#[test]
fn echo_comment_removal_preserves_cast_text_and_source_positions() {
    let env = Environment::builder(Views(&[])).build();
    let source = r#"{{ (1.0 {{-- quoted `" } } --}}) as i64 }}:{{ "é{{-- 漢 --}}x" }}"#;
    assert_eq!(env.render_str(source, ValueMap::new()).unwrap(), "1:éx");
    let source = r#"begin {{ "a{{-- 漢 --}}b" + missing }}"#;
    let expected_column = source[..source.find("missing").unwrap()].chars().count() + 1;
    let error = env.render_str(source, ValueMap::new()).unwrap_err();
    assert!(
        error.message.ends_with(&format!(":1:{expected_column}")),
        "{error}"
    );
}

#[test]
fn float_arithmetic_overflow_is_a_render_error() {
    let env = Environment::builder(Views(&[])).build();
    let error = env
        .render_str("{{ 1.0e308 * 2.0 }}", ValueMap::new())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    assert!(error.message.contains("float overflow"));
}

#[test]
fn response_budget_shares_output_between_environments() {
    use oxblade::engine::RenderBudget;

    let budget = RenderBudget::new(Limits::default().with_output(5));
    let request = RequestContext::default().with_budget(budget.clone());
    let first = Environment::builder(Views(&[("page", "abcd")])).build();
    let second = Environment::builder(Views(&[("page", "ef")])).build();
    assert_eq!(
        first.render_layers("page", [], &request, None).unwrap(),
        "abcd"
    );
    assert_eq!(budget.remaining_output(), 1);
    assert_eq!(
        second
            .render_layers("page", [], &request, None)
            .unwrap_err()
            .kind,
        ErrorKind::Limit
    );
    budget.charge_output(1).unwrap();
    assert_eq!(budget.charge_output(1).unwrap_err().kind, ErrorKind::Limit);
}

#[test]
fn response_budget_shares_iterations_expansion_and_active_view_depth() {
    use oxblade::engine::RenderBudget;

    let env = Environment::builder(Views(&[
        ("loop", "@foreach(i in values){{ i }}@endforeach"),
        ("json", "@json(values)"),
        ("nested", "@subview()"),
        ("plain", "plain"),
    ]))
    .directive_fn("subview", |_, out, context| {
        let inner = Environment::builder(Views(&[("page", "child")])).build();
        out.raw(&inner.render_layers("page", [], context.request(), None)?)
    })
    .unwrap()
    .build();
    let input = json!([1, 2]);
    let data = || ValueMap::from([("values".into(), Value::Json(&input))]);
    let budget = RenderBudget::new(
        Limits::default()
            .with_iterations(3)
            .with_expansion(4)
            .with_depth(1),
    );
    let request = RequestContext::default().with_budget(budget.clone());
    assert_eq!(
        env.render_layers("loop", [data()], &request, None).unwrap(),
        "12"
    );
    let err = env
        .render_layers("loop", [data()], &request, None)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    assert!(err.message.contains("iteration"), "{err}");
    assert_eq!(budget.remaining_expansion(), 0);
    let err = env
        .render_layers("json", [data()], &request, None)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    assert!(err.message.contains("expansion"), "{err}");
    let err = env.render_layers("nested", [], &request, None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    assert!(err.message.contains("depth"), "{err}");
    assert_eq!(
        env.render_layers("plain", [], &request, None).unwrap(),
        "plain"
    );
}

#[test]
fn json_and_js_check_remaining_output_and_allow_exact_fit() {
    for (directive, expected) in [("@json(data)", r#"\u003C"#), ("@js(data)", r#"\u003C"#)] {
        let source = format!("|{directive}");
        let data = || ValueMap::from([("data".into(), Value::string("<"))]);
        let render = |output| {
            let env = Environment::builder(Views(&[]))
                .options(Options::default().with_limits(Limits::default().with_output(output)))
                .build();
            env.render_str(&source, data())
        };
        let quote = if directive.starts_with("@json") {
            '"'
        } else {
            '\''
        };
        assert_eq!(render(9).unwrap(), format!("|{quote}{expected}{quote}"));
        assert_eq!(render(8).unwrap_err().kind, ErrorKind::Limit);
    }
}

#[test]
fn json_checks_encoding_depth_before_reading_children() {
    use oxblade::encode::{JsonKind, JsonValue};
    use std::{cell::Cell, rc::Rc};

    #[derive(Debug)]
    struct Probe(Rc<Cell<u32>>);

    impl JsonValue for Probe {
        fn json_kind(&self) -> JsonKind<'_> {
            JsonKind::Object(Box::new(std::iter::from_fn(|| {
                self.0.set(self.0.get() + 1);
                None
            })))
        }
    }

    impl oxblade::value::Object<'_> for Probe {
        fn type_name(&self) -> &'static str {
            "probe"
        }
        fn json_kind(&self) -> JsonKind<'_> {
            JsonValue::json_kind(self)
        }
    }

    let reads = Rc::new(Cell::new(0));
    let env = Environment::builder(Views(&[])).build();
    let data = ValueMap::from([("probe".into(), Value::object(Probe(reads.clone())))]);
    let error = env
        .render_str("@json([probe], [throw_on_error], 1)", data)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    assert!(
        error.message.contains("Maximum stack depth exceeded"),
        "{error}"
    );
    assert_eq!(reads.get(), 0);
}
