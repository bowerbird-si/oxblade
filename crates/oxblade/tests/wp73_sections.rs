#![allow(missing_docs, clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use oxblade::{
    engine::{Environment, Limits, RenderBudget, RenderState, RequestContext},
    error::{ErrorKind, Result},
    loader::{Loader, MemoryLoader},
    region::{RegionMode, RegionState, Registration},
    value::{Value, ValueMap},
};

fn request(state: &RenderState) -> RequestContext<'static> {
    RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_render_state(state.clone())),
        ..Default::default()
    }
}

fn render(
    env: &Environment<impl Loader>,
    name: &str,
    request: &RequestContext<'_>,
) -> Result<String> {
    env.render_layers(name, [ValueMap::new()], request, None)
}

#[test]
fn nested_render_publishes_only_completed_sections_after_opt_in() {
    let child = Environment::builder(MemoryLoader::new().view(
        "child",
        "<child>@yield('x','missing')</child>@section('x')<child-section/>@stop",
    ))
    .build();
    let env = Environment::builder(MemoryLoader::new().view(
        "parent",
        "@section('x')@child()@stop<parent>@yield('x')</parent>",
    ))
    .directive_fn("child", move |_, out, cx| {
        out.raw(&render(&child, "child", cx.request())?)
    })
    .unwrap()
    .build();

    for local in [RequestContext::default(), request(&RenderState::new())] {
        assert_eq!(
            render(&env, "parent", &local).unwrap(),
            "<parent><child>missing</child></parent>"
        );
    }
    let shared = request(&RenderState::with_shared_sections());
    assert_eq!(
        render(&env, "parent", &shared).unwrap(),
        "<parent><child-section/></parent>"
    );
}

#[test]
fn shared_section_output_keeps_rewritten_echoes_escaped() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("producer", "@section('x'){{ MARKUP }}@stop")
            .view("reader", "@yield('x','missing')"),
    )
    .echo_source(Registration::new("test.echo", "1"), |source| {
        Ok(source.trim().eq("MARKUP").then(|| "'<em/>'".to_owned()))
    })
    .build();
    let shared = request(&RenderState::with_shared_sections());
    assert_eq!(render(&env, "producer", &shared).unwrap(), "");
    assert_eq!(render(&env, "reader", &shared).unwrap(), "&lt;em/&gt;");
    assert_eq!(
        render(&env, "reader", &RequestContext::default()).unwrap(),
        "missing"
    );
}

#[test]
fn plain_text_and_html_publish_independently_on_the_same_handle() {
    fn assert_traits<
        T: Send + Sync + Unpin + std::panic::RefUnwindSafe + std::panic::UnwindSafe,
    >() {
    }
    assert_traits::<RenderState>();

    let loader = MemoryLoader::new()
        .view("producer", "@section('x', unsafe_text)")
        .view("reader", "@yield('x','missing')");
    let plain = Environment::builder(loader.clone())
        .plain_text(true)
        .build();
    let html = Environment::builder(loader).build();
    let state = RenderState::with_shared_sections();
    let producer = std::thread::spawn({
        let state = state.clone();
        move || {
            let data = [("unsafe_text".into(), Value::string("<script/>"))]
                .into_iter()
                .collect();
            plain
                .render_layers("producer", [data], &request(&state), None)
                .unwrap()
        }
    });
    assert_eq!(producer.join().unwrap(), "");
    let shared = request(&state);
    assert_eq!(render(&html, "reader", &shared).unwrap(), "missing");
    let data = [("unsafe_text".into(), Value::string("<em/>"))]
        .into_iter()
        .collect();
    html.render_layers("producer", [data], &shared, None)
        .unwrap();
    assert_eq!(render(&html, "reader", &shared).unwrap(), "&lt;em/&gt;");
    let reader = Environment::builder(MemoryLoader::new().view("reader", "@yield('x')"))
        .plain_text(true)
        .build();
    assert_eq!(render(&reader, "reader", &shared).unwrap(), "<script/>");
}

#[test]
fn fragment_and_standalone_region_use_sections_but_not_shared_fragment_output() {
    let selection = Arc::new(Mutex::new(None));
    let saved = Arc::clone(&selection);
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "seed",
                "@fragment('f')<picked/>@endfragment\n@section('x','seed')",
            )
            .view(
                "page",
                "@part()@yield('x','missing')@section('x')<region/>@overwrite\n@endpart",
            )
            .view("consumer", "@yield('x','missing')"),
    )
    .region_view("page")
    .region_fn(
        "part",
        "endpart",
        Registration::new("test.sections", "1"),
        move |region| {
            if region.mode() == RegionMode::Inline {
                *saved.lock().unwrap() = region.selection().cloned();
            }
            let body = region.render_body(ValueMap::new(), |_| Ok(()))?;
            region.out().write_body(body)
        },
    )
    .unwrap()
    .build();

    let shared = request(&RenderState::with_shared_sections());
    assert_eq!(
        env.render_layers("seed", [ValueMap::new()], &shared, Some("f"))
            .unwrap(),
        "<picked/>"
    );
    assert_eq!(render(&env, "page", &shared).unwrap(), "seed");
    assert_eq!(render(&env, "consumer", &shared).unwrap(), "<region/>");
    assert_eq!(
        env.render_fragment_layers("consumer", [ValueMap::new()], &shared, None)
            .unwrap(),
        ""
    );

    let selection = selection.lock().unwrap().take().unwrap();
    let region_state = RegionState::default();
    let ordinary = request(&RenderState::new());
    assert_eq!(
        env.render_region(&selection, &region_state, &ordinary)
            .unwrap(),
        "missing"
    );
    assert_eq!(render(&env, "consumer", &ordinary).unwrap(), "missing");
    let update = request(&RenderState::with_shared_sections());
    render(&env, "seed", &update).unwrap();
    assert_eq!(
        env.render_region(&selection, &region_state, &update)
            .unwrap(),
        "seed"
    );
    assert_eq!(render(&env, "consumer", &update).unwrap(), "<region/>");
}

#[test]
fn shared_snapshot_is_ordered_metered_and_does_not_drain_the_store() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("first", "@section('x','first')")
            .view("second", "@section('y')<second/>@stop")
            .view("empty", "")
            .view("reader", "@yield('x')@yield('y')"),
    )
    .build();
    let state = RenderState::with_shared_sections();
    let shared = request(&state);
    assert_eq!(render(&env, "first", &shared).unwrap(), "");
    let output = env
        .render_section_layers("second", [ValueMap::new()], &shared)
        .unwrap();
    assert_eq!(
        output.keys().map(String::as_str).collect::<Vec<_>>(),
        ["x", "y"]
    );
    assert_eq!(output["x"], "first");
    assert_eq!(output["y"], "<second/>");
    let limited = RequestContext {
        budget: Some(
            RenderBudget::new(Limits {
                output: 5,
                ..Limits::default()
            })
            .with_render_state(state),
        ),
        ..Default::default()
    };
    let error = env
        .render_section_layers("empty", [ValueMap::new()], &limited)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(render(&env, "reader", &shared).unwrap(), "first<second/>");
}

#[test]
fn failed_capture_or_parent_merge_does_not_replace_a_completed_section() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("first", "@section('x')<L>@parent</L>@stop")
            .view("failed", "@section('x'){{ missing }}@overwrite")
            .view("merge", "@section('x')<P/>@stop")
            .view("reader", "@yield('x')")
            .view(
                "combined",
                "@include('first')@include('merge')@include('reader')",
            ),
    )
    .build();
    let state = RenderState::with_shared_sections();
    let shared = request(&state);
    render(&env, "first", &shared).unwrap();
    let limited = RequestContext {
        budget: Some(
            RenderBudget::new(Limits {
                output: 7,
                ..Limits::default()
            })
            .with_render_state(state),
        ),
        ..Default::default()
    };
    assert!(render(&env, "failed", &shared).is_err());
    let error = render(&env, "merge", &limited).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(limited.budget.as_ref().unwrap().remaining_output(), 0);
    assert_eq!(render(&env, "reader", &shared).unwrap(), "<L></L>");
    render(&env, "merge", &shared).unwrap();
    assert_eq!(render(&env, "reader", &shared).unwrap(), "<L><P/></L>");

    let remaining = |state| {
        let budget = RenderBudget::new(Limits::default())
            .with_work_limit(256)
            .with_render_state(state);
        let request = RequestContext {
            budget: Some(budget.clone()),
            ..Default::default()
        };
        assert_eq!(render(&env, "combined", &request).unwrap(), "<L><P/></L>");
        (budget.remaining_output(), budget.remaining_work())
    };
    let (output, work) = remaining(RenderState::new());
    assert_eq!(
        remaining(RenderState::with_shared_sections()),
        (output - "x".len(), work - "<L><P/></L>".len())
    );
}

#[test]
fn shared_section_names_are_charged_before_insertion() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("producer", "@section('ab','')@section('cd','')")
            .view("reader", "[@yield('ab','absent')|@yield('cd','absent')]"),
    )
    .build();
    for (limits, expected, remaining, failure) in [
        (
            Limits {
                expansion: 0,
                output: 32,
                ..Limits::default()
            },
            "[absent|absent]",
            32,
            "collection expansion limit exceeded",
        ),
        (
            Limits {
                output: 3,
                ..Limits::default()
            },
            "[|absent]",
            1,
            "render output limit exceeded",
        ),
    ] {
        let state = RenderState::with_shared_sections();
        let budget = RenderBudget::new(limits).with_render_state(state.clone());
        let producer = RequestContext {
            budget: Some(budget.clone()),
            ..Default::default()
        };
        let error = render(&env, "producer", &producer).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert!(error.message.starts_with(failure), "{error}");
        assert!(!error.message.contains("while evaluating text"), "{error}");
        assert_eq!(budget.remaining_output(), remaining);
        assert_eq!(render(&env, "reader", &request(&state)).unwrap(), expected);
    }

    let budget = RenderBudget::new(Limits {
        expansion: 0,
        output: 3,
        ..Limits::default()
    })
    .with_render_state(RenderState::new());
    let local = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(render(&env, "producer", &local).unwrap(), "");
    assert_eq!(budget.remaining_output(), 3);
}

#[test]
fn section_conditions_meter_the_shared_reader_before_trimming() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("producer", "@section('x', content)")
            .view("present", "@hasSection('x')<yes/>@endif")
            .view("missing", "@sectionMissing('x')<yes/>@endif"),
    )
    .build();
    let state = RenderState::with_shared_sections();
    let shared = request(&state);
    let data = [("content".into(), Value::string(" \t\r\n".repeat(1024)))]
        .into_iter()
        .collect();
    env.render_layers("producer", [data], &shared, None)
        .unwrap();
    for (view, expected) in [("present", ""), ("missing", "<yes/>")] {
        let reader = RequestContext {
            budget: Some(
                RenderBudget::new(Limits::default())
                    .with_work_limit(256)
                    .with_render_state(state.clone()),
            ),
            ..Default::default()
        };
        let error = render(&env, view, &reader).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert!(error.message.contains("work limit"));
        assert_eq!(render(&env, view, &shared).unwrap(), expected);
    }
}

#[test]
fn shared_parent_escapes_resolve_only_when_written_and_charge_emitted_bytes() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("producer", "@section('x', '@@@parent')")
            .view("reader", "@yield('x')")
            .view("local", "@include('producer')@yield('x')")
            .view("show", "@section('x')<unused/>@show")
            .view("empty", ""),
    )
    .build();
    let state = RenderState::with_shared_sections();
    let shared = request(&state);
    assert_eq!(
        render(&env, "local", &request(&RenderState::new())).unwrap(),
        "@@@parent"
    );
    render(&env, "producer", &shared).unwrap();
    let budget = RenderBudget::new(Limits {
        output: "@@parent".len(),
        ..Limits::default()
    })
    .with_render_state(state);
    let reader = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(render(&env, "reader", &reader).unwrap(), "@@parent");
    assert_eq!(budget.remaining_output(), 0);
    assert_eq!(render(&env, "show", &shared).unwrap(), "@@parent");
    assert_eq!(
        env.render_section_layers("empty", [ValueMap::new()], &shared)
            .unwrap()["x"],
        "@@@parent"
    );
}

#[test]
fn shared_yields_find_escapes_only_within_parent_marker_boundaries() {
    let producer = include_str!(
        "../../../conformance/cases/directives/shared-sections-parent-boundaries/views/producer.blade.html"
    );
    let reader = include_str!(
        "../../../conformance/cases/directives/shared-sections-parent-boundaries/template.blade.html"
    );
    let expected = include_str!(
        "../../../conformance/cases/directives/shared-sections-parent-boundaries/expected.html"
    );
    let views = MemoryLoader::new()
        .view("producer", producer)
        .view("reader", reader)
        .view("local", "@include('producer')@include('reader')");
    let data = || {
        [
            ("at".to_owned(), Value::string("@")),
            ("parent_text".to_owned(), Value::string("@parent")),
            ("word".to_owned(), Value::string("parent")),
            ("escaped_parent".to_owned(), Value::string("@@parent")),
        ]
        .into_iter()
        .collect()
    };
    let env = Environment::builder(views).build();
    let state = RenderState::with_shared_sections();
    env.render_layers("producer", [data()], &request(&state), None)
        .unwrap();
    let budget = RenderBudget::new(Limits {
        output: expected.len(),
        ..Limits::default()
    })
    .with_render_state(state);
    let reader = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(render(&env, "reader", &reader).unwrap(), expected);
    assert_eq!(budget.remaining_output(), 0);
    assert_eq!(
        env.render_layers("local", [data()], &request(&RenderState::new()), None)
            .unwrap(),
        concat!(
            "<cross>@@parent</cross><left>@!</left><split>@@parent</split>",
            "<start>@@parent</start><tail>@@parent</tail><duplicate>@@parent</duplicate>"
        )
    );
}

#[test]
fn shared_yield_resolves_parent_escapes_after_escaping_the_fallback() {
    let template = include_str!(
        "../../../conformance/cases/directives/shared-sections-yield-fallback/template.blade.html"
    );
    let expected = include_str!(
        "../../../conformance/cases/directives/shared-sections-yield-fallback/expected.html"
    );
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", template)
            .view("bounded", "@yield('absent', fallback)"),
    )
    .build();
    let data = || {
        [("fallback".to_owned(), Value::string("<b>@@parent</b>"))]
            .into_iter()
            .collect()
    };
    for (state, expected) in [
        (
            RenderState::new(),
            "<literal>@@parent</literal><escaped>&lt;b&gt;@@parent&lt;/b&gt;</escaped>",
        ),
        (RenderState::with_shared_sections(), expected),
    ] {
        assert_eq!(
            env.render_layers("page", [data()], &request(&state), None)
                .unwrap(),
            expected
        );
    }

    let budget = RenderBudget::new(Limits {
        output: "&lt;b&gt;@@parent&lt;/b&gt;".len(),
        ..Limits::default()
    })
    .with_render_state(RenderState::with_shared_sections());
    let reader = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(
        env.render_layers("bounded", [data()], &reader, None)
            .unwrap(),
        "&lt;b&gt;@parent&lt;/b&gt;"
    );
    assert_eq!(budget.remaining_output(), 0);
}

#[test]
fn host_render_each_resets_only_local_sections() {
    let env = Environment::builder(
        MemoryLoader::new().view("row", "<row>@yield('x','missing')</row>@section('x', item)"),
    )
    .build();
    for (state, expected) in [
        (RenderState::new(), "<row>missing</row><row>missing</row>"),
        (
            RenderState::with_shared_sections(),
            "<row>missing</row><row>one</row>",
        ),
    ] {
        assert_eq!(
            env.render_each_layers(
                "row",
                Value::List(vec![Value::string("one"), Value::string("two")]),
                "item",
                None,
                [ValueMap::new()],
                &request(&state),
            )
            .unwrap(),
            expected
        );
    }
}
