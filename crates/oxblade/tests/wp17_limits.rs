//! WP17b: render limits and deep nesting. Runaway templates, hostile data and absurd nesting must end in a
//! clean `oxblade::Error`, never a panic, an abort, a stack overflow or an unbounded allocation.
//!
//! Each deep-nesting case runs on a thread with the 2 MiB stack Rust gives test threads, since a web server's
//! worker threads are no bigger. A case that overflows the stack aborts the whole test binary, so each is its
//! own test and a known failure is `#[ignore]`d with the reason.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.

use oxblade::{
    engine::{Environment, Limits, Options},
    error::{ErrorKind, Result},
    loader::{Loader, Source, missing_view},
    value::{Value, ValueMap},
};
use serde_json::{Value as Json, json};
use std::time::{Duration, Instant};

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

fn limited(depth: usize, output: usize, iterations: usize, expansion: usize) -> Options {
    Options::default().with_limits(
        Limits::default()
            .with_depth(depth)
            .with_output(output)
            .with_iterations(iterations)
            .with_expansion(expansion),
    )
}

fn run(views: &[(&str, &str)], options: Options, data: &Json) -> (Result<String>, Duration) {
    let engine = Environment::builder(Views::new(views))
        .options(options)
        .build();
    let values: ValueMap<'_> = data
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), Value::Json(value)))
        .collect();
    let started = Instant::now();
    let result = engine.render("main", values);
    (result, started.elapsed())
}

fn assert_limit(views: &[(&str, &str)], options: Options, data: &Json, reason: &str) {
    let (result, elapsed) = run(views, options, data);
    eprintln!("{reason}: {elapsed:?}");
    let error = result.expect_err(reason);
    assert_eq!(error.kind, ErrorKind::Limit, "{reason}: {error}");
    assert!(
        elapsed < Duration::from_secs(20),
        "{reason} took {elapsed:?}"
    );
    assert!(!error.message.is_empty());
}

fn on_small_stack<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(work)
        .unwrap()
        .join()
        .expect("the render must not panic")
}

// --- limits -------------------------------------------------------------------------------------------

#[test]
fn recursion_stops_at_the_depth_limit_in_every_form() {
    let recursive: &[&[(&str, &str)]] = &[
        &[("main", "@include('main')")],
        &[
            ("main", "@if(true)@include('a')@endif"),
            ("a", "x @include('b')"),
            ("b", "y @include('a')"),
        ],
        &[("main", "<x-r/>"), ("components.r", "<x-r/>")],
        &[
            ("main", "<x-r>a</x-r>"),
            ("components.r", "<x-r>{{ slot }}</x-r>"),
        ],
        &[
            ("main", "<x-r><x-slot:s><x-r/></x-slot:s></x-r>"),
            ("components.r", "{{ s ?? '' }}<x-r/>"),
        ],
        &[("main", "@extends('main')@section('x')y @endsection")],
        &[
            ("main", "@extends('layout')@section('x')y @endsection"),
            ("layout", "@extends('main')"),
        ],
        &[("main", "@each('main', [1, 2], 'item')")],
        &[("main", "@include(name)")],
    ];
    for views in recursive {
        for depth in [1, 2, 8, 64] {
            let (result, elapsed) = run(
                views,
                limited(depth, 1 << 20, 1 << 20, 1 << 20),
                &json!({ "name": "main" }),
            );
            let error = result.expect_err("recursion must be stopped");
            assert_eq!(
                error.kind,
                ErrorKind::Limit,
                "depth {depth}, views {views:?}: {error}"
            );
            assert!(elapsed < Duration::from_secs(20));
        }
    }
}

#[test]
fn the_default_limits_stop_recursion_loops_output_and_expansion() {
    let defaults = Options::default();
    let huge = json!({});
    for (template, reason) in [
        ("@include('main')", "include recursion"),
        ("@while(true)@endwhile", "endless loop"),
        (
            "@foreach(i in 0..1000000000){{ i }} @endforeach",
            "huge range loop",
        ),
        (
            "@foreach(i in 0..400)@foreach(j in 0..400) @endforeach @endforeach",
            "nested loops multiply",
        ),
        (
            "@foreach(i in 0..100){{ str::repeat('x', 100000) }} @endforeach",
            "output grows past the cap",
        ),
        ("{{ str::repeat('x', 10000000000) }}", "one huge string"),
        (
            "{{ str::repeat('x', 9223372036854775807) }}",
            "string size overflows",
        ),
        ("{{ 'x'.repeat(10000000000) }}", "repeat method"),
        (
            "{{ 'xxx'.replace('x', str::repeat('y', 5000000)) }}",
            "replace grows past the cap",
        ),
    ] {
        let (result, elapsed) = run(&[("main", template)], defaults, &huge);
        let error = result.expect_err(reason);
        assert_eq!(
            error.kind,
            ErrorKind::Limit,
            "{reason}: `{template}` gave {error}"
        );
        assert!(
            elapsed < Duration::from_secs(20),
            "{reason} took {elapsed:?}"
        );
    }
}

#[test]
fn collection_methods_stop_at_the_expansion_limit() {
    let list: Vec<u32> = (0..5000).collect();
    let data = json!({ "list": list });
    for template in [
        "{{ list.sliding(1000, 1).len() }}",
        "{{ list.cross_join(list).len() }}",
        "{{ list.multiply(1000).len() }}",
        "{{ list.pad(1000000000, 0).len() }}",
    ] {
        assert_limit(&[("main", template)], Options::default(), &data, template);
    }
    let list: Vec<u32> = (0..400).collect();
    let data = json!({ "list": list });
    for template in [
        "{{ list.flat_map(|i| list).len() }}",
        "{{ list.map(|i| list).flatten().len() }}",
    ] {
        assert_limit(&[("main", template)], Options::default(), &data, template);
    }
}

#[test]
fn flat_map_and_flatten_are_checked_while_they_grow() {
    let list: Vec<u32> = (0..100_000).collect();
    let data = json!({ "list": list });
    let values: ValueMap<'_> = data
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), Value::Json(value)))
        .collect();
    for template in [
        "{{ list.flat_map(|i| list).len() }}",
        "{{ list.map(|i| list).flatten().len() }}",
    ] {
        // Without incremental expansion checks, 100k x 100k = 10B items would burn
        // well past 5M work units before stopping. With incremental checks, the
        // expansion limit trips well inside the 5M work ceiling regardless of CPU load.
        let engine = Environment::builder(Views::new(&[("main", template)]))
            .work_limit(5_000_000)
            .build();
        let error = engine.render("main", values.clone()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{template}: {error}");
        assert!(
            error.message.contains("expansion"),
            "{template} hit unexpected limit: {error}"
        );
    }
}

#[test]
fn string_padding_is_checked_before_it_allocates() {
    for template in [
        "{{ 'x'.pad_left(1500000000) }}",
        "{{ 'x'.pad_right(1500000000) }}",
        "{{ 'x'.pad_both(1500000000) }}",
        "{{ str::pad_left('x', 1500000000) }}",
    ] {
        assert_limit(
            &[("main", template)],
            Options::default(),
            &json!({}),
            template,
        );
    }
}

#[test]
fn formatting_widths_are_checked_before_they_allocate() {
    for template in [
        "{{ sprintf('%1500000000s', 'x') }}",
        "{{ php::sprintf('%1500000000s', 'x') }}",
        "{{ number_format(1.5, 1500000000) }}",
        "{{ php::number_format(1.5, 1500000000) }}",
    ] {
        let (result, elapsed) = run(&[("main", template)], Options::default(), &json!({}));
        assert!(result.is_err(), "{template}");
        assert!(
            elapsed < Duration::from_secs(2),
            "{template} took {elapsed:?}"
        );
    }
}

#[test]
fn string_building_in_a_loop_is_capped_too() {
    assert_limit(
        &[(
            "main",
            "@let(mut s = 'x')@foreach(i in 0..60)@code(s = s + s;) @endforeach {{ s.len() }}",
        )],
        Options::default(),
        &json!({}),
        "doubling a string 60 times",
    );
}

#[test]
fn list_building_in_a_loop_is_capped_too() {
    assert_limit(
        &[(
            "main",
            "@let(mut l = [1])@foreach(i in 0..60)@code(l = l.merge(l);) @endforeach {{ l.len() }}",
        )],
        Options::default(),
        &json!({}),
        "doubling a list 60 times",
    );
}

#[test]
fn small_limits_hold_exactly() {
    let options = limited(4, 16, 10, 8);
    for (template, reason) in [
        ("0123456789abcdefg", "17 bytes against a 16 byte cap"),
        (
            "@foreach(i in 0..11) @endforeach",
            "11 iterations against a cap of 10",
        ),
        (
            "@foreach(i in 0..9) @endforeach",
            "9 items against an expansion cap of 8",
        ),
    ] {
        let (result, _) = run(&[("main", template)], options, &json!({}));
        let error = result.expect_err(reason);
        assert_eq!(error.kind, ErrorKind::Limit, "{reason}: {error}");
    }
    for template in [
        "0123456789abcdef",
        "@foreach(i in 0..8) @endforeach",
        "@foreach(i in 0..8)@endforeach",
    ] {
        let (result, _) = run(&[("main", template)], options, &json!({}));
        assert!(result.is_ok(), "{template}: {result:?}");
    }
}

#[test]
fn successful_renders_never_exceed_the_output_limit() {
    for cap in [0, 1, 7, 64, 1000] {
        let template = "@foreach(i in 0..50){{ i }}, @endforeach<p>{{ v }}</p>";
        let (result, _) = run(
            &[("main", template)],
            limited(8, cap, 1 << 16, 1 << 16),
            &json!({ "v": "<&>" }),
        );
        match result {
            Ok(output) => assert!(output.len() <= cap, "cap {cap}: {} bytes", output.len()),
            Err(error) => assert_eq!(error.kind, ErrorKind::Limit, "cap {cap}: {error}"),
        }
    }
}

#[test]
fn intermediate_captures_count_against_the_output_limit() {
    let views = [
        (
            "main",
            "<x-box>@foreach(i in 0..2000)abcdefgh @endforeach</x-box>",
        ),
        ("components.box", "{{ '' }}"),
    ];
    assert_limit(
        &views,
        limited(8, 1000, 1 << 20, 1 << 20),
        &json!({}),
        "a slot nobody prints",
    );
    assert_limit(
        &[(
            "main",
            "@push('s')@foreach(i in 0..2000)abcdefgh @endforeach @endpush",
        )],
        limited(8, 1000, 1 << 20, 1 << 20),
        &json!({}),
        "a stack nobody prints",
    );
}

#[test]
fn expansion_limit_applies_to_data_as_well_as_to_ranges() {
    let big: Vec<u32> = (0..5000).collect();
    let data = json!({ "list": big });
    assert_limit(
        &[("main", "@foreach(x in list) @endforeach")],
        limited(8, 1 << 20, 1 << 20, 100),
        &data,
        "iterating 5000 items with an expansion cap of 100",
    );
}

#[test]
fn errors_name_the_view_chain_that_led_to_the_limit() {
    let (result, _) = run(
        &[
            ("main", "<x-outer/>"),
            ("components.outer", "@include('inner')"),
            ("inner", "@foreach(i in 0..1000000) @endforeach"),
        ],
        Options::default(),
        &json!({}),
    );
    let error = result.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(error.span.is_some() || !error.chain.is_empty(), "{error:?}");
}

// --- deep nesting -------------------------------------------------------------------------------------

fn clean(result: Result<String>) {
    match result {
        Ok(_) => {}
        Err(error) => assert!(
            matches!(
                error.kind,
                ErrorKind::Lex
                    | ErrorKind::Parse
                    | ErrorKind::Syntax
                    | ErrorKind::Compile
                    | ErrorKind::Limit
                    | ErrorKind::Render
            ),
            "{error:?}"
        ),
    }
}

fn render_deep(template: String) -> Result<String> {
    let engine = Environment::builder(Views(vec![("main".into(), template)])).build();
    engine.render("main", ValueMap::new())
}

#[test]
fn deeply_nested_directives_do_not_overflow_the_stack() {
    for depth in [100, 1_000, 10_000, 100_000] {
        let template = format!(
            "{}x\n{}",
            "@if(true)\n".repeat(depth),
            "@endif\n".repeat(depth)
        );
        clean(on_small_stack(move || render_deep(template)));
    }
}

#[test]
fn deeply_nested_loops_do_not_overflow_the_stack() {
    for depth in [100, 1_000, 10_000, 50_000] {
        let template = format!(
            "{}x\n{}",
            "@foreach(i in 0..1)\n".repeat(depth),
            "@endforeach\n".repeat(depth)
        );
        clean(on_small_stack(move || render_deep(template)));
    }
}

#[test]
fn deeply_nested_parentheses_do_not_overflow_the_stack() {
    for depth in [100, 1_000, 10_000, 100_000] {
        let template = format!("{{{{ {}1{} }}}}", "(".repeat(depth), ")".repeat(depth));
        clean(on_small_stack(move || render_deep(template)));
    }
}

#[test]
fn deeply_nested_list_literals_do_not_overflow_the_stack() {
    for depth in [100, 1_000, 10_000, 100_000] {
        let template = format!("@json({}1{})", "[".repeat(depth), "]".repeat(depth));
        clean(on_small_stack(move || render_deep(template)));
    }
}

#[test]
fn long_operator_chains_do_not_overflow_the_stack() {
    for depth in [1_000, 10_000, 100_000] {
        for operator in ["+", "-", "*", "&&", "||", "??", "==", "<"] {
            let template = format!("{{{{ 1{} }}}}", format!(" {operator} 1").repeat(depth));
            clean(on_small_stack(move || render_deep(template)));
        }
    }
}

#[test]
fn long_prefix_chains_do_not_overflow_the_stack() {
    for depth in [1_000, 10_000, 100_000] {
        for prefix in ["!", "-"] {
            let template = format!("{{{{ {}1 }}}}", prefix.repeat(depth));
            clean(on_small_stack(move || render_deep(template)));
        }
    }
}

#[test]
fn long_method_and_field_chains_do_not_overflow_the_stack() {
    for depth in [1_000, 10_000, 100_000] {
        let template = format!("{{{{ v{} }}}}", ".trim()".repeat(depth));
        clean(on_small_stack(move || render_deep(template)));
        let template = format!("{{{{ v{} }}}}", ".a".repeat(depth));
        clean(on_small_stack(move || render_deep(template)));
        let template = format!("{{{{ v{} }}}}", "?.a".repeat(depth));
        clean(on_small_stack(move || render_deep(template)));
    }
}

#[test]
fn deeply_nested_closures_and_calls_do_not_overflow_the_stack() {
    for depth in [100, 1_000, 10_000] {
        let calls = format!("{{{{ {}1{} }}}}", "e(".repeat(depth), ")".repeat(depth));
        clean(on_small_stack(move || render_deep(calls)));
        let closures = format!("{{{{ [1].map({}1) }}}}", "|x| ".repeat(depth));
        clean(on_small_stack(move || render_deep(closures)));
    }
}

#[test]
fn deeply_nested_components_and_slots_do_not_overflow_the_stack() {
    for depth in [100, 1_000, 10_000, 50_000] {
        let template = format!("{}x{}", "<x-a>".repeat(depth), "</x-a>".repeat(depth));
        clean(on_small_stack(move || {
            let engine = Environment::builder(Views(vec![
                ("main".into(), template),
                ("components.a".into(), "<b>{{ slot }}</b>".into()),
            ]))
            .build();
            engine.render("main", ValueMap::new())
        }));
        let template = format!("{}x{}", "<div>".repeat(depth), "</div>".repeat(depth));
        clean(on_small_stack(move || render_deep(template)));
    }
}

#[test]
fn deeply_nested_block_syntax_does_not_overflow_the_stack() {
    for depth in [1_000, 100_000] {
        for template in [
            "@section('a') ".repeat(depth),
            "@push('a') ".repeat(depth),
            "<x-slot:a> ".repeat(depth),
        ] {
            clean(on_small_stack(move || render_deep(template)));
        }
    }
}

#[test]
fn unterminated_openers_stay_cheap_at_moderate_sizes() {
    for unit in [
        "{{-- ",
        "{{ ",
        "{!! ",
        "@verbatim ",
        "@php ",
        "@json(",
        "@include('main', {",
    ] {
        let template = unit.repeat(500);
        let (result, elapsed) = on_small_stack(move || {
            let started = Instant::now();
            (render_deep(template), started.elapsed())
        });
        clean(result);
        assert!(
            elapsed < Duration::from_secs(5),
            "{unit:?} x 500 took {elapsed:?}"
        );
    }
}

#[test]
fn unterminated_openers_are_lexed_in_linear_time() {
    for unit in [
        "{{ ",
        "{{-- ",
        "{!! ",
        "@verbatim ",
        "@php ",
        "@json(",
        "@include('main', {",
    ] {
        // The fastest of three runs, so that a busy machine doesn't fail the comparison. Quadratic work took
        // seconds at 16,000 openers; linear work takes milliseconds.
        let time = |count: usize| {
            let template = unit.repeat(count);
            (0..3)
                .map(|_| {
                    let started = Instant::now();
                    clean(render_deep(template.clone()));
                    started.elapsed()
                })
                .min()
                .unwrap_or_default()
        };
        let small = time(4_000);
        let large = time(16_000);
        assert!(
            large < small * 8 + Duration::from_millis(250),
            "{unit:?}: 4000 openers took {small:?}, 16000 took {large:?}; linear work would take about four times as long"
        );
    }
}

/// `{ "v": [[[…1…]]] }`, built by hand: `json!` would serialize the nested value recursively on the test's stack.
fn deep_data(depth: usize) -> Json {
    let mut value = Json::from(1);
    for _ in 0..depth {
        value = Json::Array(vec![value]);
    }
    let mut object = serde_json::Map::new();
    object.insert("v".into(), value);
    Json::Object(object)
}

#[test]
fn deeply_nested_data_encodes_or_fails_cleanly() {
    let owned = std::sync::Arc::new(deep_data(3_000));
    let shared = std::sync::Arc::clone(&owned);
    let result = on_small_stack(move || {
        let values: ValueMap<'_> = shared
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), Value::Json(value)))
            .collect();
        let engine =
            Environment::builder(Views::new(&[("main", "@json(v)|@js(v)|{{ v.len() }}")])).build();
        engine.render("main", values)
    });
    clean(result);
    // Dropping the nested value recursively is the test's own cost, not the engine's; do it on a big stack.
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || drop(owned))
        .unwrap()
        .join()
        .unwrap();
}

/// Operations that recurse over the data itself. Parsed JSON is capped at 128 levels by `serde_json`, but a
/// recursive Rust type (a comment tree, a linked list) reaches the engine as deep data.
macro_rules! deep_data_cases {
    ($($name:ident: $template:expr;)*) => {$(
        #[test]
        fn $name() {
            let data = std::sync::Arc::new(deep_data(4_000));
            let shared = std::sync::Arc::clone(&data);
            let result = on_small_stack(move || {
                let values: ValueMap<'_> = shared
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(key, value)| (key.clone(), Value::Json(value)))
                    .collect();
                Environment::builder(Views::new(&[("main", $template)])).build().render("main", values)
            });
            clean(result);
            std::thread::Builder::new()
                .stack_size(256 * 1024 * 1024)
                .spawn(move || drop(data))
                .unwrap()
                .join()
                .unwrap();
        }
    )*};
}

deep_data_cases! {
    flatten_over_deeply_nested_data: "{{ v.flatten().len() }}";
    dot_over_deeply_nested_data: "{{ v.dot().len() }}";
    replace_recursive_over_deeply_nested_data: "{{ v.replace_recursive(v).len() }}";
    equality_over_deeply_nested_data: "{{ v == v }}";
    contains_over_deeply_nested_data: "{{ v.contains(v) }}";
    search_over_deeply_nested_data: "{{ v.search(v) }}";
    diff_over_deeply_nested_data: "{{ v.diff(v).len() }}";
    intersect_over_deeply_nested_data: "{{ v.intersect(v).len() }}";
    sort_over_deeply_nested_data: "{{ [v, v].sort().len() }}";
    to_json_over_deeply_nested_data: "{{ v.to_json() }}";
    php_json_encode_over_deeply_nested_data: "{{ php::json_encode(v) }}";
}
