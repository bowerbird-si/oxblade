//! WP17b: output correctness. Every output context encodes user data; trust can't be forged from data;
//! template names stay inside the view roots; templates can't reach the environment, files or config.
//!
//! The contexts are checked two ways:
//!
//! - differentially: render with a harmless placeholder, then with the tricky value, and require that the
//!   second output is the first with the placeholder replaced by an independent reference escape of the value;
//!   so data can change nothing but the text it stands for;
//! - by decoding: `@json` and `@js` output must decode back to the input and must not contain anything that
//!   can close a `<script>` block or an attribute.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.

use oxblade::{
    engine::Environment,
    error::{Error, ErrorKind, Result},
    loader::{FilesystemLoader, Loader, Source, missing_view},
    value::{Value, ValueMap},
};
use serde_json::{Value as Json, json};
use std::{fs, path::PathBuf};

/// Quotes, angle brackets, ampersands, backslashes, entities, line separators and script closers.
const TRICKY: &[&str] = &[
    "plain",
    "",
    "\"",
    "'",
    "<",
    ">",
    "&",
    "&amp;",
    "&#039;",
    "&#x27;",
    "&lt;script&gt;alert(1)&lt;/script&gt;",
    "\\",
    "\\\"",
    "\\'",
    "\\u0022",
    "</script>",
    "</SCRIPT >",
    "</script\t>",
    "<script>alert(1)</script>",
    "<!--",
    "-->",
    "<!--<script>",
    "]]>",
    "\" onmouseover=\"alert(1)",
    "' onmouseover='alert(1)",
    "\"><script>alert(1)</script>",
    "'><img src=x onerror=alert(1)>",
    "javascript:alert(1)",
    "\u{2028}",
    "\u{2029}",
    "a\u{2028}b\u{2029}c",
    "line\nbreak",
    "\r\n",
    "tab\there",
    "\0",
    "\u{feff}",
    "`${alert(1)}`",
    "'+alert(1)+'",
    "');alert(1);('",
    "'; alert(1); '",
    "{{ 1 + 1 }}",
    "{!! 1 !!}",
    "@if(true)x@endif",
    "<x-card>nested</x-card>",
    "<?php echo 1; ?>",
    "é ü 日本語 \u{1F600}",
    "%s %d {0}",
    "<a href=\"x\" title='y'>&</a>",
];

struct Views(Vec<(String, String)>);

impl Views {
    fn new(views: &[(&str, &str)]) -> Self {
        Self(
            views
                .iter()
                .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
                .collect(),
        )
    }
}

impl Loader for Views {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .iter()
            .find(|(view, _)| view == name)
            .map(|(_, text)| Source::new(name, text.as_str()))
            .ok_or_else(|| missing_view(name))
    }
}

fn values(data: &Json) -> ValueMap<'_> {
    data.as_object()
        .expect("test data is an object")
        .iter()
        .map(|(key, value)| (key.clone(), Value::Json(value)))
        .collect()
}

fn render(views: &[(&str, &str)], data: &Json) -> Result<String> {
    Environment::builder(Views::new(views))
        .build()
        .render("main", values(data))
}

/// An escape written independently of the engine's `e()`.
fn reference_escape(input: &str) -> String {
    input
        .chars()
        .map(|ch| match ch {
            '&' => "&amp;".to_owned(),
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '"' => "&quot;".to_owned(),
            '\'' => "&#039;".to_owned(),
            other => other.to_string(),
        })
        .collect()
}

fn html_decode(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&amp;", "&")
}

/// Decodes the body of a JavaScript string literal that uses JSON's escapes plus `\'`.
fn js_unescape(body: &str) -> String {
    let mut out = String::new();
    let mut units: Vec<u16> = Vec::new();
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push_str(&String::from_utf16(&std::mem::take(&mut units)).unwrap());
            out.push(ch);
            continue;
        }
        let escape = chars.next().expect("a backslash is never last");
        if escape == 'u' {
            let hex: String = chars.by_ref().take(4).collect();
            units.push(u16::from_str_radix(&hex, 16).expect("four hex digits"));
            continue;
        }
        out.push_str(&String::from_utf16(&std::mem::take(&mut units)).unwrap());
        out.push(match escape {
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '\\' | '/' | '"' | '\'' => escape,
            other => panic!("unexpected escape \\{other} in {body}"),
        });
    }
    out.push_str(&String::from_utf16(&units).unwrap());
    out
}

/// Decodes what `@js` printed: a quoted string, `JSON.parse('…')` or a bare JSON literal.
fn js_decode(script: &str) -> Json {
    if let Some(body) = script
        .strip_prefix("JSON.parse('")
        .and_then(|rest| rest.strip_suffix("')"))
    {
        assert!(
            !body.contains('\''),
            "unescaped quote inside the literal: {script}"
        );
        serde_json::from_str(&js_unescape(body)).expect("JSON.parse argument is JSON")
    } else if let Some(body) = script
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        assert!(
            !body.contains('\''),
            "unescaped quote inside the literal: {script}"
        );
        Json::String(js_unescape(body))
    } else {
        serde_json::from_str(script).expect("bare @js output is JSON")
    }
}

/// PHP's `trim()` default set, which Blade applies to slot content and to attribute-bag values.
fn php_trim(input: &str) -> &str {
    input.trim_matches([' ', '\t', '\n', '\r', '\0', '\u{b}'])
}

fn marker_free(views: &[(&str, &str)], context: &str) {
    let baseline = render(views, &json!({ "v": "ZZZ" })).unwrap();
    assert!(
        baseline.contains("ZZZ"),
        "{context}: the template never prints `v`: {baseline}"
    );
}

/// Renders the views once with a placeholder and once with `value`; only the placeholder's text may differ.
fn assert_only_encoded(views: &[(&str, &str)], context: &str) {
    assert_only_encoded_as(views, context, reference_escape);
}

/// Like `assert_only_encoded`, for contexts where Blade also trims the value, as slots and the attribute bag do.
fn assert_only_encoded_trimmed(views: &[(&str, &str)], context: &str) {
    assert_only_encoded_as(views, context, |value| reference_escape(php_trim(value)));
}

fn assert_only_encoded_as(
    views: &[(&str, &str)],
    context: &str,
    expected: impl Fn(&str) -> String,
) {
    marker_free(views, context);
    let baseline = render(views, &json!({ "v": "ZZZ" })).unwrap();
    for value in TRICKY {
        let actual = render(views, &json!({ "v": value })).unwrap_or_else(|error| {
            panic!("{context}: rendering {value:?} failed: {error}");
        });
        assert_eq!(
            actual,
            baseline.replace("ZZZ", &expected(value)),
            "{context}: {value:?} changed more than its own text"
        );
    }
}

// --- text, attributes ---------------------------------------------------------------------------------

#[test]
fn text_context_encodes_every_tricky_input() {
    assert_only_encoded(&[("main", "<p>{{ v }}</p>")], "text");
    for value in TRICKY {
        let output = render(&[("main", "<p>{{ v }}</p>")], &json!({ "v": value })).unwrap();
        let inner = output
            .strip_prefix("<p>")
            .and_then(|rest| rest.strip_suffix("</p>"))
            .unwrap();
        assert!(
            !inner.contains(['<', '>', '"', '\'']),
            "{value:?} -> {output}"
        );
        assert_eq!(html_decode(inner), *value);
    }
}

#[test]
fn double_quoted_attributes_cannot_be_closed_by_data() {
    let views = [("main", r#"<a title="{{ v }}" href="/x?q={{ v }}">t</a>"#)];
    assert_only_encoded(&views, "double-quoted attribute");
    for value in TRICKY {
        let output = render(&views, &json!({ "v": value })).unwrap();
        assert_eq!(output.matches('"').count(), 4, "{value:?} -> {output}");
    }
}

#[test]
fn single_quoted_attributes_cannot_be_closed_by_data() {
    let views = [("main", "<a title='{{ v }}' data-q='{{ v }}'>t</a>")];
    assert_only_encoded(&views, "single-quoted attribute");
    for value in TRICKY {
        let output = render(&views, &json!({ "v": value })).unwrap();
        assert_eq!(output.matches('\'').count(), 4, "{value:?} -> {output}");
    }
}

#[test]
fn unquoted_attribute_values_are_a_known_gap_but_markup_is_still_encoded() {
    let views = [("main", "<a title={{ v }}>t</a>")];
    for value in TRICKY {
        let output = render(&views, &json!({ "v": value })).unwrap();
        assert!(!output.contains("<script"), "{value:?} -> {output}");
        let inner = output
            .strip_prefix("<a title=")
            .and_then(|rest| rest.strip_suffix(">t</a>"))
            .unwrap();
        assert!(
            !inner.contains(['<', '>', '"', '\'']),
            "{value:?} -> {output}"
        );
    }
}

#[test]
fn already_encoded_input_is_encoded_again() {
    let output = render(
        &[("main", "{{ v }}")],
        &json!({ "v": "&lt;b&gt; &amp; &#039;" }),
    )
    .unwrap();
    assert_eq!(output, "&amp;lt;b&amp;gt; &amp;amp; &amp;#039;");
}

#[test]
fn non_string_values_print_without_markup() {
    let data = json!({ "n": 7, "f": 0.5, "t": true, "z": null });
    let output = render(&[("main", "{{ n }}|{{ f }}|{{ t }}|{{ z }}")], &data).unwrap();
    assert_eq!(output, "7|0.5|true|");
}

#[test]
fn lists_and_maps_cannot_be_echoed_into_markup() {
    for data in [json!({ "v": ["<b>"] }), json!({ "v": { "a": "<b>" } })] {
        let error = render(&[("main", "{{ v }}")], &data).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Render);
    }
}

#[test]
fn data_never_runs_as_template_source() {
    for value in [
        "{{ 1 + 1 }}",
        "{!! 1 !!}",
        "@if(true)x@endif",
        "@include('main')",
        "<x-card>y</x-card>",
    ] {
        let output = render(&[("main", "{{ v }}")], &json!({ "v": value })).unwrap();
        assert_eq!(output, reference_escape(value));
    }
}

// --- script blocks ------------------------------------------------------------------------------------

fn script_values() -> Vec<Json> {
    let mut all: Vec<Json> = TRICKY.iter().map(|text| json!(text)).collect();
    for text in TRICKY {
        all.push(json!([text, { "k": text, *text: [text] }]));
        all.push(json!({ *text: text, "n": 1, "f": 1.5, "t": true, "z": null, "e": [], "o": {} }));
    }
    all
}

fn assert_cannot_leave_script(output: &str, context: &str) {
    let closers = output.to_ascii_lowercase().matches("</script").count();
    assert_eq!(
        closers, 1,
        "{context}: only the template's own closer may appear: {output}"
    );
    assert!(!output.contains("<!--"), "{context}: {output}");
    assert!(
        !output.contains(['\u{2028}', '\u{2029}']),
        "{context}: raw line separator in {output}"
    );
}

#[test]
fn json_in_a_script_block_decodes_back_and_cannot_close_the_script() {
    let views = [("main", "<script>var d = @json(v);</script>")];
    for value in script_values() {
        let output = render(&views, &json!({ "v": value })).unwrap();
        assert_cannot_leave_script(&output, "@json");
        let body = output
            .strip_prefix("<script>var d = ")
            .and_then(|rest| rest.strip_suffix(";</script>"))
            .unwrap();
        assert!(body.is_ascii(), "{body}");
        assert!(!body.contains(['<', '>', '&', '\'']), "{body}");
        assert_eq!(serde_json::from_str::<Json>(body).unwrap(), value);
    }
}

#[test]
fn json_in_a_data_script_and_in_a_single_quoted_attribute_is_safe() {
    for value in script_values() {
        let output = render(
            &[(
                "main",
                r#"<script type="application/json">@json(v)</script><div data-d='@json(v)'></div>"#,
            )],
            &json!({ "v": value }),
        )
        .unwrap();
        assert_eq!(
            output.to_ascii_lowercase().matches("</script").count(),
            1,
            "{output}"
        );
        let attribute = output
            .split("data-d='")
            .nth(1)
            .unwrap()
            .strip_suffix("'></div>")
            .unwrap();
        assert!(!attribute.contains('\''), "{attribute}");
        assert_eq!(serde_json::from_str::<Json>(attribute).unwrap(), value);
    }
}

#[test]
fn js_in_a_script_block_decodes_back_and_cannot_close_the_script() {
    let views = [("main", "<script>var d = @js(v);</script>")];
    for value in script_values() {
        let output = render(&views, &json!({ "v": value })).unwrap();
        assert_cannot_leave_script(&output, "@js");
        let body = output
            .strip_prefix("<script>var d = ")
            .and_then(|rest| rest.strip_suffix(";</script>"))
            .unwrap();
        assert!(!body.contains(['<', '>', '&']), "{body}");
        assert_eq!(js_decode(body), value, "via {body}");
    }
}

#[test]
fn alpine_attributes_with_js_decode_back_and_cannot_close_the_attribute() {
    let views = [(
        "main",
        r#"<div x-data="{ v: @js(v) }" @click="tab = @js(v)" :class="@js(v)"></div>"#,
    )];
    for value in script_values() {
        let output = render(&views, &json!({ "v": value })).unwrap();
        assert_eq!(
            output.matches('"').count(),
            6,
            "an attribute was closed early: {output}"
        );
        let literal = output
            .strip_prefix(r#"<div x-data="{ v: "#)
            .and_then(|rest| rest.split_once(r#" }" @click="tab = "#))
            .map(|(first, rest)| (first, rest.split_once(r#"" :class=""#).unwrap().0))
            .unwrap();
        assert_eq!(js_decode(literal.0), value, "via {output}");
        assert_eq!(js_decode(literal.1), value, "via {output}");
    }
}

#[test]
fn an_html_echo_inside_a_javascript_attribute_is_only_html_safe() {
    let views = [("main", r#"<div @click="tab = '{{ v }}'"></div>"#)];
    let output = render(&views, &json!({ "v": "'; alert(1); '" })).unwrap();
    assert_eq!(
        output.matches('"').count(),
        2,
        "the attribute itself is safe: {output}"
    );
    let attribute = output.split('"').nth(1).unwrap();
    assert_eq!(
        html_decode(attribute),
        "tab = ''; alert(1); ''",
        "the browser decodes the entities before Alpine runs the expression; design/threat-model.md says to use @js"
    );
}

#[test]
fn the_checker_warns_about_an_echo_inside_a_javascript_attribute() {
    use oxblade::{
        Shape,
        check::{Checker, DiagnosticKind},
        lexer::DirectiveTable,
        parser::parse,
        shape::TypeRegistry,
        span::SourceMap,
    };

    #[derive(Shape)]
    #[allow(dead_code)]
    struct Model {
        v: String,
    }

    for (source, warns) in [
        (r#"<div @click="tab = '{{ v }}'"></div>"#, 1),
        (r#"<div x-data="{ a: '{{ v }}' }"></div>"#, 1),
        (r#"<button onclick="go('{{ v }}')"></button>"#, 1),
        (r#"<div title="{{ v }}"></div>"#, 0),
        (r#"<div x-data="{ a: @js(v) }"></div>"#, 0),
        (
            r#"<button onclick="{{ v }} {{ v }}" title="{{ v }}">{{ v }}</button>"#,
            2,
        ),
        (
            r#"<button onclick={{ v }} title="{{ v }}">{{ v }}</button>"#,
            1,
        ),
        (r#"<!-- <div x-data=" --> <div title="{{ v }}"></div>"#, 0),
        (
            r#"<button onclick="{{ '>' }} {{ v }}"> {{ v }} </button>"#,
            2,
        ),
        (
            r#"<div title="<!--"></div><button onclick="{{ v }}">go</button><!-- footer -->"#,
            1,
        ),
    ] {
        let mut sources = SourceMap::new();
        let mut registry = TypeRegistry::default();
        let model = Model::serialize_shape(&mut registry);
        let file = sources.add("main.blade.html", source).unwrap();
        let parsed = parse(file, source, &DirectiveTable::new());
        assert!(parsed.errors.is_empty(), "{source}: {:?}", parsed.errors);
        let checker = Checker::new(&registry, &sources, &());
        let report = checker.check(&parsed.template, &checker.scope(model));
        let warned = report
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.kind == DiagnosticKind::Warning
                    && diagnostic.code == "script-attribute-echo"
            })
            .count();
        assert_eq!(warned, warns, "{source}");
    }
}

// --- slots, components -------------------------------------------------------------------------------

#[test]
fn slot_content_is_encoded_once() {
    let views = [
        ("main", "<x-card>{{ v }}</x-card>"),
        ("components.card", "<div>{{ slot }}</div>"),
    ];
    assert_only_encoded_trimmed(&views, "default slot");
    let raw_slot = [
        ("main", "<x-card>{{ v }}</x-card>"),
        ("components.card", "<div>{!! slot !!}</div>"),
    ];
    assert_only_encoded_trimmed(&raw_slot, "default slot printed raw");
}

#[test]
fn named_slots_and_slot_attributes_are_encoded() {
    let views = [
        (
            "main",
            r#"<x-card><x-slot:title class="t" data-x="{{ v }}">{{ v }}</x-slot:title>{{ v }}</x-card>"#,
        ),
        (
            "components.card",
            r#"<h1 {{ title.attributes }}>{{ title }}</h1><div>{{ slot }}</div>"#,
        ),
    ];
    assert_only_encoded_trimmed(&views, "named slot");
}

#[test]
fn component_attributes_and_props_are_encoded() {
    let views = [
        (
            "main",
            r#"<x-card :title="v" :data-x="v" data-y="{{ v }}" data-z='{{ v }}' id="a"/>"#,
        ),
        (
            "components.card",
            r#"@props(title: String)<div {{ attributes }} title="{{ title }}" data-t='{{ title }}'></div>"#,
        ),
    ];
    marker_free(&views, "component attributes");
    let baseline = render(&views, &json!({ "v": "ZZZ" })).unwrap();
    for value in TRICKY {
        let output = render(&views, &json!({ "v": value })).unwrap();
        let encoded = reference_escape(value);
        let trimmed = reference_escape(php_trim(value));
        let expected = baseline
            .replace(r#"data-x="ZZZ""#, &format!(r#"data-x="{trimmed}""#))
            .replace(r#"data-y="ZZZ""#, &format!(r#"data-y="{trimmed}""#))
            .replace(r#"data-z="ZZZ""#, &format!(r#"data-z="{trimmed}""#))
            .replace("ZZZ", &encoded);
        assert_eq!(
            output, expected,
            "{value:?}: bag values are trimmed like Blade's, props are not"
        );
    }
}

#[test]
fn the_attribute_bag_encodes_merged_and_bound_values() {
    let views = [
        ("main", r#"<x-card :data-x="v" :title="v" :v="v"/>"#),
        (
            "components.card",
            r#"@props(v: String)<div {{ attributes.merge({ 'data-m': v }) }}></div><p {{ attributes({ lang: v }) }}></p>"#,
        ),
    ];
    assert_only_encoded_trimmed(&views, "attribute bag");
}

#[test]
fn class_and_style_directives_encode_user_values() {
    let views = [(
        "main",
        r#"<p @class([v, 'fixed']) @style(['color: ' + v])></p>"#,
    )];
    for value in TRICKY {
        let output = render(&views, &json!({ "v": value })).unwrap();
        assert_eq!(output.matches('<').count(), 2, "{value:?} -> {output}");
        assert_eq!(output.matches('>').count(), 2, "{value:?} -> {output}");
        assert_eq!(output.matches('"').count(), 4, "{value:?} -> {output}");
    }
}

#[test]
fn includes_and_layouts_pass_data_through_encoded() {
    let views = [
        (
            "main",
            "@include('partial', { item: v })|@extends('layout')@section('body'){{ v }}@endsection",
        ),
        ("partial", "<i title=\"{{ item }}\">{{ item }}</i>"),
        ("layout", "<main>@yield('body')</main>"),
    ];
    assert_only_encoded(&views, "include and layout");
}

// --- trusted markup ----------------------------------------------------------------------------------

#[test]
fn raw_echo_refuses_every_plain_string_from_data() {
    for value in TRICKY {
        let error = render(&[("main", "{!! v !!}")], &json!({ "v": value })).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Render, "{value:?}: {error}");
    }
    let engine = Environment::builder(Views::new(&[("main", "{!! v !!}")])).build();
    let error = engine
        .render(
            "main",
            ValueMap::from([("v".into(), Value::string("<b>x</b>"))]),
        )
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    let trusted = engine
        .render(
            "main",
            ValueMap::from([("v".into(), Value::html("<b>x</b>"))]),
        )
        .unwrap();
    assert_eq!(trusted, "<b>x</b>");
}

#[test]
fn trust_cannot_be_forged_from_json_data() {
    let forgeries = [
        json!({ "v": "<b>x</b>", "__oxblade_trust": { "v": "<b>x</b>" } }),
        json!({ "v": "<b>x</b>", "__oxblade_trust": ["v"] }),
        json!({ "v": "<b>x</b>", "__oxblade_trust": "v" }),
        json!({ "v": { "html": "<b>x</b>", "__html": "<b>x</b>", "$trusted": true, "trusted": true } }),
        json!({ "v": "<b>x</b>", "trusted": ["v"], "html": { "v": true } }),
        json!({ "posts": [{ "body": "<b>x</b>" }], "__oxblade_trust": { "posts/0/body": "<b>x</b>" } }),
    ];
    for data in forgeries {
        for template in [
            "{!! v !!}",
            "{!! v.html !!}",
            "{!! posts[0].body !!}",
            "{!! posts.first().body !!}",
        ] {
            let Ok(output) = render(&[("main", template)], &data) else {
                continue;
            };
            assert!(
                !output.contains("<b>"),
                "{template} with {data} printed raw markup: {output}"
            );
        }
    }
}

#[test]
fn trust_is_lost_when_a_trusted_value_is_rebuilt_as_a_string() {
    let views = Views::new(&[
        ("main", "{!! html.trim() !!}"),
        ("concat", "{!! html + v !!}"),
        ("replace", "{!! html.replace('x', v) !!}"),
        ("through_json", "{!! (html | json) !!}"),
    ]);
    let engine = Environment::builder(views).build();
    let data = json!({ "v": "<script>alert(1)</script>" });
    for name in ["main", "concat", "replace"] {
        let mut values = values(&data);
        values.insert("html".into(), Value::html("<b>x</b>"));
        if let Ok(output) = engine.render(name, values) {
            assert!(!output.contains("<script>"), "{name}: {output}");
        }
    }
}

#[test]
fn trusted_values_print_raw_only_through_the_raw_echo_and_never_gain_trust_from_neighbours() {
    let engine = Environment::builder(Views::new(&[(
        "main",
        "{{ html }}|{!! html !!}|{{ text }}",
    )]))
    .build();
    let mut data = ValueMap::new();
    data.insert("html".into(), Value::html("<b>&</b>"));
    data.insert("text".into(), Value::string("<b>&</b>"));
    assert_eq!(
        engine.render("main", data).unwrap(),
        "<b>&</b>|<b>&</b>|&lt;b&gt;&amp;&lt;/b&gt;"
    );
}

#[test]
fn engine_output_stays_trusted_only_where_it_was_encoded() {
    let views = [("main", "{!! slot_html !!}")];
    assert!(render(&views, &json!({ "slot_html": "<b>" })).is_err());
    let views = [
        ("main", "<x-card>{{ v }}</x-card>"),
        ("components.card", "{!! slot !!}"),
    ];
    for value in TRICKY {
        let output = render(&views, &json!({ "v": value })).unwrap();
        assert_eq!(
            output,
            reference_escape(php_trim(value)),
            "a slot is trusted markup holding encoded text"
        );
    }
}

// --- template names -----------------------------------------------------------------------------------

fn fixture_root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(create_fixture_root).clone()
}

fn create_fixture_root() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("wp17-roots-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("views/sub")).unwrap();
    fs::create_dir_all(root.join("views/vendor/pkg")).unwrap();
    fs::create_dir_all(root.join("package")).unwrap();
    fs::write(root.join("views/ok.blade.html"), "OK").unwrap();
    fs::write(root.join("views/sub/inner.blade.html"), "INNER").unwrap();
    fs::write(root.join("views/vendor/pkg/over.blade.html"), "OVERRIDE").unwrap();
    fs::write(root.join("package/chip.blade.html"), "CHIP").unwrap();
    fs::write(root.join("secret.blade.html"), "TOP-SECRET-OUTSIDE").unwrap();
    fs::write(root.join("views/secret.txt"), "TOP-SECRET-TEXT").unwrap();
    fs::write(root.join("passwd"), "TOP-SECRET-ABSOLUTE").unwrap();
    root
}

fn escaping_names(root: &std::path::Path) -> Vec<String> {
    let absolute = root.join("secret").to_string_lossy().into_owned();
    let mut names: Vec<String> = [
        "../secret",
        "..secret",
        "../../secret",
        "a/../../secret",
        "sub/../../secret",
        "sub.../secret",
        "..",
        ".",
        "...",
        "",
        " ",
        "ok ",
        " ok",
        "ok\0",
        "ok/",
        "ok.",
        ".ok",
        "sub..inner",
        "sub.",
        "sub/inner",
        "sub\\inner",
        "..\\secret",
        "%2e%2e/secret",
        "%2e%2e%2fsecret",
        "..%2fsecret",
        "....//secret",
        "ok.blade.html",
        "ok.blade.html/../../secret",
        "/etc/passwd",
        "/etc/passwd.blade.html",
        "C:\\Windows\\win",
        "file:///etc/passwd",
        "~/secret",
        "$HOME/secret",
        "ok\n../secret",
        "pkg::../secret",
        "pkg::..secret",
        "pkg::/secret",
        "..::secret",
        "../pkg::secret",
        "::secret",
        "pkg::",
        "pkg::::secret",
        "a::b::c",
        "vendor::over",
        "pkg::/etc/passwd",
        "fixture::../chip",
        "fixture::..chip",
        "fixture::/chip",
        "fixture::chip/../../secret",
        "\u{ff0e}\u{ff0e}/secret",
        "\u{2024}\u{2024}.secret",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    names.push(absolute.clone());
    names.push(format!("{absolute}.blade.html"));
    names.push(root.join("passwd").to_string_lossy().into_owned());
    names
}

fn leaks(text: &str) -> bool {
    text.contains("TOP-SECRET")
}

#[test]
fn the_filesystem_loader_never_leaves_its_roots() {
    let root = fixture_root();
    let loader =
        FilesystemLoader::new(root.join("views")).namespace("fixture", root.join("package"));
    for name in escaping_names(&root) {
        for result in [
            loader.load(&name).map(Some),
            loader.find(&name),
            loader.find_component(&name),
        ] {
            if let Ok(Some(source)) = result {
                assert!(!leaks(&source.text), "{name:?} loaded {}", source.name);
                let path = std::path::Path::new(&source.name);
                assert!(
                    path.starts_with(root.join("views")) || path.starts_with(root.join("package")),
                    "{name:?} resolved to {}",
                    source.name
                );
            }
        }
    }
    assert_eq!(&*loader.load("ok").unwrap().text, "OK");
    assert_eq!(&*loader.load("sub.inner").unwrap().text, "INNER");
    assert_eq!(&*loader.load("fixture::chip").unwrap().text, "CHIP");
    assert_eq!(&*loader.load("pkg::over").unwrap().text, "OVERRIDE");
}

#[test]
fn view_names_chosen_by_data_cannot_leave_the_roots() {
    let root = fixture_root();
    let templates = [
        "@include(name)",
        "@includeIf(name)",
        "@includeWhen(true, name)",
        "@includeUnless(false, name)",
        "@includeFirst([name])",
        "@extends(name)@section('x')y @endsection",
        "@each(name, [1], 'item')",
        "<x-dynamic-component :component=\"name\"/>",
    ];
    for name in escaping_names(&root) {
        for template in templates {
            let main = Source::new("main", template);
            let loader = Mixed {
                main,
                files: FilesystemLoader::new(root.join("views"))
                    .namespace("fixture", root.join("package")),
            };
            let engine = Environment::builder(loader).build();
            let data = json!({ "name": name });
            if let Ok(output) = engine.render("main", values(&data)) {
                assert!(!leaks(&output), "{template} with {name:?} leaked: {output}");
            }
        }
    }
}

#[test]
fn component_tag_names_cannot_leave_the_roots() {
    let root = fixture_root();
    for tag in [
        "<x-..secret/>",
        "<x-../secret/>",
        "<x-.secret/>",
        "<x-sub/../../secret/>",
        "<x-fixture::../chip/>",
        "<x-pkg::..secret/>",
        "<x-/etc/passwd/>",
        "<x-ok.blade.html/>",
    ] {
        let loader = Mixed {
            main: Source::new("main", tag),
            files: FilesystemLoader::new(root.join("views"))
                .namespace("fixture", root.join("package")),
        };
        if let Ok(output) = Environment::builder(loader)
            .build()
            .render("main", ValueMap::new())
        {
            assert!(!leaks(&output), "{tag}: {output}");
        }
    }
}

/// The entry template comes from memory; everything else from the filesystem roots.
struct Mixed {
    main: Source,
    files: FilesystemLoader,
}

impl Loader for Mixed {
    fn load(&self, name: &str) -> Result<Source> {
        if name == "main" {
            Ok(self.main.clone())
        } else {
            self.files.load(name)
        }
    }

    fn find(&self, name: &str) -> Result<Option<Source>> {
        if name == "main" {
            Ok(Some(self.main.clone()))
        } else {
            self.files.find(name)
        }
    }

    fn find_component(&self, name: &str) -> Result<Option<Source>> {
        self.files.find_component(name)
    }
}

// --- environment, files, configuration ---------------------------------------------------------------

#[test]
fn templates_cannot_read_the_environment_files_or_configuration() {
    let root = fixture_root();
    let secret_path = root.join("passwd").to_string_lossy().into_owned();
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home".into());

    let calls: Vec<String> = vec![
        "{{ env('CARGO_MANIFEST_DIR') }}".into(),
        "{{ env('HOME', 'x') }}".into(),
        "{{ config('app.key') }}".into(),
        "{{ config('database.connections') }}".into(),
        "{{ getenv('HOME') }}".into(),
        "{{ std::env::var('CARGO_MANIFEST_DIR') }}".into(),
        "{{ env::var('CARGO_MANIFEST_DIR') }}".into(),
        "{{ std::env::vars() }}".into(),
        "{{ std::fs::read_to_string('/etc/hostname') }}".into(),
        "{{ fs::read_to_string('/etc/hostname') }}".into(),
        format!("{{{{ std::fs::read_to_string('{secret_path}') }}}}"),
        format!("{{{{ file_get_contents('{secret_path}') }}}}"),
        format!("{{{{ php::file_get_contents('{secret_path}') }}}}"),
        format!("{{{{ file('{secret_path}') }}}}"),
        format!("{{{{ include_str('{secret_path}') }}}}"),
        format!("{{{{ readfile('{secret_path}') }}}}"),
        "{{ php::getenv('HOME') }}".into(),
        "{{ php::env('HOME') }}".into(),
        "{{ php::config('app.key') }}".into(),
        "{{ std::process::Command::new('id') }}".into(),
        "{{ shell_exec('id') }}".into(),
        "{{ exec('id') }}".into(),
        "{{ system('id') }}".into(),
        "{{ base_path() }}".into(),
        "{{ storage_path('logs') }}".into(),
        "{{ app('config') }}".into(),
        "{{ app().config }}".into(),
        "{{ __DIR__ }}".into(),
        "{{ __FILE__ }}".into(),
        "{{ $_ENV['HOME'] }}".into(),
        "{{ $_SERVER['HOME'] }}".into(),
        "{{ std::env::current_dir() }}".into(),
        "{{ std::path::Path::new('/etc').exists() }}".into(),
        "{{ cfg!(unix) }}".into(),
        "{{ env!('CARGO_MANIFEST_DIR') }}".into(),
        "{{ option_env!('HOME') }}".into(),
        "{{ include_str!('/etc/hostname') }}".into(),
        "{{ concat!(env!('HOME')) }}".into(),
        "@code(let x = std::env::var('HOME');)".into(),
        "@let(x = std::env::var('HOME'))".into(),
        "@include('/etc/hostname')".into(),
        format!("@include('{secret_path}')"),
        format!("@include('{secret_path}.blade.html')"),
    ];
    for template in calls {
        let result = render(&[("main", template.as_str())], &json!({}));
        match result {
            Err(Error { .. }) => {}
            Ok(output) => {
                assert!(
                    !output.contains(manifest_dir),
                    "{template} leaked CARGO_MANIFEST_DIR: {output}"
                );
                assert!(!output.contains(&home), "{template} leaked HOME: {output}");
                assert!(!leaks(&output), "{template} leaked a file: {output}");
                panic!(
                    "{template} rendered {output:?}; every environment, file or config read must fail"
                );
            }
        }
    }
}

#[test]
fn php_blocks_and_unknown_directives_never_execute() {
    for template in [
        "@php echo getenv('HOME'); @endphp",
        "<?php echo getenv('HOME'); ?>",
        "@unknowndirective(getenv('HOME'))",
        "@verbatim{{ getenv('HOME') }}@endverbatim",
        "@@php echo 1; @@endphp",
    ] {
        if let Ok(output) = render(&[("main", template)], &json!({})) {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/home".into());
            assert!(!output.contains(&home), "{template}: {output}");
        }
    }
}
