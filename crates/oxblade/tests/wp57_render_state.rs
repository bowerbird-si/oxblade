#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    cell::RefCell,
    sync::{Arc, Barrier, Mutex},
    thread,
};

use oxblade::{
    engine::{Environment, Limits, RenderBudget, RenderState, RequestContext},
    error::{ErrorKind, Result},
    extend::{PrefixComponentRender, Site},
    loader::{Loader, MemoryLoader, Source},
    region::{RegionMode, RegionState, Registration, RenderedBody},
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
    view: &str,
    request: &RequestContext<'_>,
) -> Result<String> {
    env.render_layers(view, [ValueMap::new()], request, None)
}

#[test]
fn separate_child_contributes_to_layout_after_the_child_sections() {
    let child = Environment::builder(MemoryLoader::new().view(
        "child",
        "@push('scripts'){{ 'B' }}@endpush\n@prepend('scripts'){{ 'Y' }}@endprepend<article/>",
    ))
    .build();
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                concat!(
                    "@extends('layout')",
                    "@section('body')",
                    "<first>@stack('scripts','none')</first>",
                    "@push('scripts'){{ 'A' }}@endpush\n@prepend('scripts'){{ 'X' }}@endprepend\n",
                    "@child()",
                    "@push('scripts'){{ 'C' }}@endpush\n",
                    "@endsection",
                ),
            )
            .view(
                "layout",
                "<head>@hasstack('scripts')@stack('scripts')@endif</head><body>@yield('body')</body>",
            ),
    )
    .directive_fn("child", move |_, out, cx| {
        out.raw(&render(&child, "child", cx.request())?)
    })
    .unwrap()
    .build();
    let local = "<head>XAC</head><body><first>none</first><article/></body>";
    assert_eq!(env.render("page", ValueMap::new()).unwrap(), local);
    assert_eq!(
        render(&env, "page", &RequestContext::default()).unwrap(),
        local
    );
    let no_handle = RequestContext {
        budget: Some(RenderBudget::new(Limits::default())),
        ..Default::default()
    };
    assert_eq!(render(&env, "page", &no_handle).unwrap(), local);

    let shared = request(&RenderState::new());
    assert_eq!(
        render(&env, "page", &shared).unwrap(),
        "<head>YXACB</head><body><first>none</first><article/></body>"
    );
}

#[test]
fn nested_direct_prefix_components_share_stacks_and_once_like_includes() {
    let views = MemoryLoader::new()
        .view(
            "include",
            concat!(
                "@extends('layout')@section('body')",
                "@push('s')[before]@endpush\n",
                "@include('child', { label: 'one', via_tag: false })",
                "@push('s')[after]@endpush\n",
                "@include('child', { label: 'two', via_tag: false })",
                "@endsection",
            ),
        )
        .view(
            "prefix",
            concat!(
                "@extends('layout')@section('body')",
                "@push('s')[before]@endpush\n",
                r#"<oxwire:child label="one" :via_tag="true" />"#,
                "@push('s')[after]@endpush\n",
                r#"<oxwire:child label="two" :via_tag="true" />"#,
                "@endsection",
            ),
        )
        .view(
            "child",
            concat!(
                "@prepend('s')[prepend-{{ label }}]@endprepend\n",
                "@push('s')[child-{{ label }}]@endpush\n",
                "@pushOnce('s', 'asset')[asset-{{ label }}]@endpushOnce\n",
                "<article>{{ label }}@once<strong>once</strong>@endonce\n",
                r#"@if(via_tag)<oxwire:grandchild :label="label" />"#,
                "@else\n@include('grandchild', { label: label })@endif",
                "</article>",
            ),
        )
        .view(
            "grandchild",
            "@push('s')[grand-{{ label }}]@endpush<i>{{ label }}</i>",
        )
        .view(
            "layout",
            "<head>@stack('s')</head><main>@yield('body')</main>@push('s')[late]@endpush",
        )
        .view("stack", "@stack('s')");
    let sites = Arc::new(Mutex::new(Vec::<Site>::new()));
    let env = Arc::<Environment<MemoryLoader>>::new_cyclic(|env| {
        let env = env.clone();
        let sites = sites.clone();
        Environment::builder(views)
            .tag_namespace("oxwire", "wire")
            .unwrap()
            .component_prefix("wire", move |_, view, cx, out| {
                sites.lock().unwrap().push(cx.site().unwrap());
                let html = env.upgrade().unwrap().render_layers(
                    view,
                    [cx.data().clone()],
                    cx.request(),
                    None,
                )?;
                out.raw(&html)?;
                Ok(PrefixComponentRender::Direct)
            })
            .build()
    });

    let include_request = request(&RenderState::new());
    let prefix_request = request(&RenderState::new());
    let include = render(env.as_ref(), "include", &include_request).unwrap();
    let prefix = render(env.as_ref(), "prefix", &prefix_request).unwrap();
    assert_eq!(include, prefix);
    assert_eq!(
        prefix,
        concat!(
            "<head>[prepend-two][prepend-one][before][after]",
            "[child-one][asset-one][child-two][grand-one][grand-two]</head>",
            "<main><article>one<strong>once</strong><i>one</i></article>",
            "<article>two<i>two</i></article></main>",
        )
    );
    let include_stack = render(env.as_ref(), "stack", &include_request).unwrap();
    let prefix_stack = render(env.as_ref(), "stack", &prefix_request).unwrap();
    assert_eq!(include_stack, prefix_stack);
    assert!(prefix_stack.contains("[late]"));
    {
        let sites = sites.lock().unwrap();
        assert_eq!(sites.len(), 4);
        // Distinct child tags execute the same grandchild opener in the child view.
        assert_ne!(sites[0], sites[2]);
        assert_eq!(sites[1], sites[3]);
    }

    let no_handle = || RequestContext {
        budget: Some(RenderBudget::new(Limits::default())),
        ..Default::default()
    };
    // Includes still share one renderer. Separate component renders only share
    // the budget, so their pushes stay local and each child executes its once body.
    assert_eq!(
        render(env.as_ref(), "include", &no_handle()).unwrap(),
        include
    );
    assert_eq!(
        render(env.as_ref(), "prefix", &no_handle()).unwrap(),
        concat!(
            "<head>[before][after]</head>",
            "<main><article>one<strong>once</strong><i>one</i></article>",
            "<article>two<strong>once</strong><i>two</i></article></main>",
        )
    );
}

#[test]
fn once_keys_and_source_sites_survive_separate_renders_without_aliasing() {
    struct Sources;
    impl Loader for Sources {
        fn load(&self, name: &str) -> Result<Source> {
            let (diagnostic, text) = match name {
                "wrapper" => ("wrapper.html", "@include('entry')"),
                "other" => ("other.html", "@once(){{ 'A' }}@endonce"),
                "edited" => ("same.html", "@once(){{ 'B' }}@endonce"),
                _ => ("same.html", "@once(){{ 'A' }}@endonce"),
            };
            Ok(Source::new(diagnostic, text))
        }
    }
    let env = Environment::builder(Sources).build();
    let state = RenderState::new();
    let shared = request(&state);
    assert_eq!(render(&env, "entry", &shared).unwrap(), "A");
    assert_eq!(render(&env, "other", &shared).unwrap(), "A");
    assert_eq!(render(&env, "edited", &shared).unwrap(), "B");
    assert_eq!(render(&env, "alias", &shared).unwrap(), "");
    assert_eq!(render(&env, "wrapper", &shared).unwrap(), "");
    assert_eq!(render(&env, "entry", &shared).unwrap(), "");
    assert_eq!(
        render(&env, "entry", &request(&RenderState::new())).unwrap(),
        "A"
    );

    let env = Environment::builder(
        MemoryLoader::new()
            .view("one", "@once('unique'){{ 'first' }}@endonce")
            .view(
                "two",
                "@once('unique'){{ 'second' }}@endonce\n@pushOnce('js','unique'){{ 'bad' }}@endpushOnce\n@tryonce()@stack('js','empty')",
            ),
    )
    .directive_fn("tryonce", |_, out, cx| {
        cx.stacks().once("unique", || out.raw("unexpected"))
    })
    .unwrap()
    .build();
    assert_eq!(render(&env, "one", &shared).unwrap(), "first");
    assert_eq!(render(&env, "two", &request(&state)).unwrap(), "empty");
}

#[test]
fn a_standalone_region_can_join_the_store_without_sharing_fragment_output() {
    let selection = Arc::new(Mutex::new(None));
    let saved = selection.clone();
    let env = Environment::builder(
        MemoryLoader::new()
            .view("seed", "@push('js'){{ 'S' }}@endpush")
            .view(
                "page",
                "@part()@stack('js','-')@push('js'){{ 'R' }}@endpush\n@endpart",
            )
            .view("consumer", "@fragment('f')@stack('js','-')@endfragment"),
    )
    .region_view("page")
    .region_fn(
        "part",
        "endpart",
        Registration::new("test.part", "1"),
        move |region| {
            if region.mode() == RegionMode::Inline {
                *saved.lock().unwrap() = region.selection().cloned();
                return Ok(());
            }
            let body = region.render_body(ValueMap::new(), |_| Ok(()))?;
            region.out().write_body(body)
        },
    )
    .unwrap()
    .build();
    let shared = request(&RenderState::new());
    render(&env, "page", &shared).unwrap();
    let selection = selection.lock().unwrap().take().unwrap();
    let local = RequestContext::default();
    let region_state = RegionState::default();
    render(&env, "seed", &shared).unwrap();
    assert_eq!(
        env.render_region(&selection, &region_state, &local)
            .unwrap(),
        "-"
    );
    assert_eq!(render(&env, "consumer", &shared).unwrap(), "S");
    assert_eq!(
        env.render_region(&selection, &region_state, &shared)
            .unwrap(),
        "S"
    );
    assert_eq!(
        env.render_fragment_layers("consumer", [ValueMap::new()], &shared, Some(&["f"]))
            .unwrap(),
        "SR"
    );
    assert_eq!(render(&env, "consumer", &local).unwrap(), "-");
}

#[test]
fn budget_charges_captures_keys_yields_and_nested_view_depth() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("producer", "@pushOnce('s','k'){{ 'A' }}@endpushOnce")
            .view("consumer", "@stack('s')"),
    )
    .build();
    let budget = RenderBudget::new(Limits {
        output: 4,    // one each for the key, name, capture and first yield
        expansion: 2, // the once claim and the stack capture
        ..Limits::default()
    })
    .with_render_state(RenderState::new());
    let shared = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(render(&env, "producer", &shared).unwrap(), "");
    assert_eq!(render(&env, "producer", &shared).unwrap(), "");
    assert_eq!(budget.remaining_expansion(), 0);
    assert_eq!(budget.remaining_output(), 1);
    assert_eq!(render(&env, "consumer", &shared).unwrap(), "A");
    assert_eq!(budget.remaining_output(), 0);
    assert_eq!(
        render(&env, "consumer", &shared).unwrap_err().kind,
        ErrorKind::Limit
    );

    let outer = Environment::builder(MemoryLoader::new().view("page", "@child()"))
        .directive_fn("child", move |_, out, cx| {
            out.raw(&render(&env, "producer", cx.request())?)
        })
        .unwrap()
        .build();
    let shallow = RequestContext {
        budget: Some(
            RenderBudget::new(Limits {
                depth: 1,
                ..Limits::default()
            })
            .with_render_state(RenderState::new()),
        ),
        ..Default::default()
    };
    assert_eq!(
        render(&outer, "page", &shallow).unwrap_err().kind,
        ErrorKind::Limit
    );
}

#[test]
fn caught_lazy_body_error_keeps_only_completed_effects() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "producer",
                concat!(
                    "@recover()",
                    "@push('js'){{ 'kept' }}@endpush\n",
                    "@once('seen'){{ 'discarded' }}@endonce\n",
                    "@push('js')incomplete{{ 1 / 0 }}@endpush\n",
                    "@endrecover",
                ),
            )
            .view(
                "consumer",
                "@once('seen'){{ 'unexpected' }}@endonce\n@stack('js')",
            ),
    )
    .block_directive_fn_lazy("recover", "endrecover", |_, body, _, _| {
        assert!(body.render().unwrap_err().message.contains("zero"));
        Ok(())
    })
    .unwrap()
    .build();
    let shared = request(&RenderState::new());
    assert_eq!(render(&env, "producer", &shared).unwrap(), "");
    assert_eq!(render(&env, "consumer", &shared).unwrap(), "kept");
}

#[test]
fn concurrent_once_claim_skips_inflight_body_and_captures_publish_at_completion() {
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let state = RenderState::new();
    let worker_state = state.clone();
    let (begin, end) = (entered.clone(), release.clone());
    let worker = thread::spawn(move || {
        let env = Environment::builder(MemoryLoader::new().view(
            "producer",
            "@pushOnce('s','key')@pause(){{ 'A' }}@endpushOnce",
        ))
        .directive_fn("pause", move |_, _, _| {
            begin.wait();
            end.wait();
            Ok(())
        })
        .unwrap()
        .build();
        render(&env, "producer", &request(&worker_state)).unwrap()
    });
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "producer",
                "@pushOnce('s','key'){{ 'X' }}@endpushOnce\n@push('s'){{ 'B' }}@endpush",
            )
            .view("consumer", "@stack('s','empty')"),
    )
    .build();
    let shared = request(&state);
    entered.wait();
    let before = render(&env, "consumer", &shared);
    let producer = render(&env, "producer", &shared);
    release.wait();
    assert_eq!(worker.join().unwrap(), "");
    assert_eq!(before.unwrap(), "empty");
    assert_eq!(producer.unwrap(), "");
    assert_eq!(render(&env, "consumer", &shared).unwrap(), "BA");
}

#[test]
fn plain_text_stack_output_cannot_be_yielded_as_html() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("producer", "@push('s'){{ dangerous }}@endpush")
            .view("consumer", "@stack('s','empty')"),
    )
    .plain_text(true)
    .build();
    let shared = request(&RenderState::new());
    let data = [("dangerous".to_owned(), Value::string("<script/>"))]
        .into_iter()
        .collect();
    env.render_layers("producer", [data], &shared, None)
        .unwrap();
    assert_eq!(render(&env, "consumer", &shared).unwrap(), "<script/>");
    let html =
        Environment::builder(MemoryLoader::new().view("consumer", "@stack('s','empty')")).build();
    assert_eq!(render(&html, "consumer", &shared).unwrap(), "empty");
}

#[test]
fn plain_text_slots_are_escaped_before_entering_a_shared_html_stack() {
    let child = Environment::builder(
        MemoryLoader::new()
            .view("push", "@push('s'){{ slot }}|{{ label }}@endpush")
            .view("convert", "@push('s'){{ slot.to_html() }}@endpush"),
    )
    .build();
    let plain = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "<x-forward-push><x-slot:label>{{ text }}</x-slot:label>{{ text }}</x-forward-push>",
            )
            .view("convert", "<x-forward-convert>{{ text }}</x-forward-convert>"),
    )
    .plain_text(true)
    .component_prefix("forward", move |_, view, cx, _| {
        let html = child.render_layers(view, [cx.data().clone()], cx.request(), None)?;
        assert!(html.is_empty());
        Ok(PrefixComponentRender::Direct)
    })
    .build();
    let layout =
        Environment::builder(MemoryLoader::new().view("layout", "@stack('s','empty')")).build();
    let data = || {
        [("text".into(), Value::string("<a>&"))]
            .into_iter()
            .collect()
    };
    let shared = request(&RenderState::new());
    assert_eq!(
        plain
            .render_layers("page", [data()], &shared, None)
            .unwrap(),
        ""
    );
    assert_eq!(
        render(&layout, "layout", &shared).unwrap(),
        "&lt;a&gt;&amp;|&lt;a&gt;&amp;"
    );

    let fresh = request(&RenderState::new());
    let error = plain
        .render_layers("convert", [data()], &fresh, None)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    assert!(
        error
            .message
            .contains("plain-text slot is not trusted HTML"),
        "{error}"
    );
    assert_eq!(render(&layout, "layout", &fresh).unwrap(), "empty");
}

#[test]
fn plain_text_region_bodies_cannot_be_forwarded_into_a_shared_html_stack() {
    for plain_text in [false, true] {
        let child = Environment::builder(MemoryLoader::new().view("push", "@forward()"))
            .directive_fn("forward", |_, _, cx| {
                let body = cx
                    .request()
                    .extension::<RefCell<Option<RenderedBody>>>()
                    .unwrap()
                    .borrow_mut()
                    .take()
                    .unwrap();
                cx.stacks().push("s", |out| out.write_body(body))
            })
            .unwrap()
            .build();
        let producer =
            Environment::builder(MemoryLoader::new().view("page", "@part(){{ text }}@endpart"))
                .plain_text(plain_text)
                .region_fn(
                    "part",
                    "endpart",
                    Registration::new("test.part", "1"),
                    move |region| {
                        let scope = [("text".into(), Value::string("<a>&"))]
                            .into_iter()
                            .collect();
                        let body = region.render_body_plain(scope)?;
                        let forwarded = RequestContext {
                            budget: Some(
                                region
                                    .budget()
                                    .clone()
                                    .with_extension(RefCell::new(Some(body))),
                            ),
                            ..region.request().clone()
                        };
                        assert_eq!(render(&child, "push", &forwarded)?, "");
                        Ok(())
                    },
                )
                .unwrap()
                .build();
        let layout =
            Environment::builder(MemoryLoader::new().view("layout", "@stack('s','empty')")).build();
        let shared = request(&RenderState::new());
        let result = render(&producer, "page", &shared);
        if plain_text {
            let error = result.unwrap_err();
            assert_eq!(error.kind, ErrorKind::Render);
            assert!(
                error
                    .message
                    .contains("cannot capture HTML in a plain-text render"),
                "{error}"
            );
            assert_eq!(render(&layout, "layout", &shared).unwrap(), "empty");
        } else {
            assert_eq!(result.unwrap(), "");
            assert_eq!(
                render(&layout, "layout", &shared).unwrap(),
                "&lt;a&gt;&amp;"
            );
        }
    }
}

#[test]
fn stack_yield_charges_parent_markers_before_publishing_a_capture() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("producer", "@push('a')@parent()@parent()@endpush")
            .view("copy", "@push('b')@stack('a')@endpush")
            .view(
                "status",
                "<a>@hasstack('a'){{ 'Y' }}@endif</a><b>@hasstack('b'){{ 'Y' }}@endif</b>",
            ),
    )
    .build();
    let state = RenderState::new();
    let marker_bytes = 2 * size_of::<usize>();
    let budget = RenderBudget::new(Limits {
        // Name a, two original marker units, name b, and one byte short of
        // copying both stored offsets. The stack contains no text.
        output: 1 + 2 + 1 + marker_bytes - 1,
        ..Limits::default()
    })
    .with_render_state(state.clone());
    let shared = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(render(&env, "producer", &shared).unwrap(), "");
    assert_eq!(
        render(&env, "copy", &shared).unwrap_err().kind,
        ErrorKind::Limit
    );
    assert_eq!(budget.remaining_output(), marker_bytes - 1);
    assert_eq!(
        render(&env, "status", &request(&state)).unwrap(),
        "<a>Y</a><b></b>"
    );

    let exact = RenderBudget::new(Limits {
        output: 1 + marker_bytes,
        ..Limits::default()
    })
    .with_render_state(state.clone());
    let consumer = RequestContext {
        budget: Some(exact.clone()),
        ..Default::default()
    };
    assert_eq!(render(&env, "copy", &consumer).unwrap(), "");
    assert_eq!(exact.remaining_output(), 0);
    assert_eq!(
        render(&env, "status", &request(&state)).unwrap(),
        "<a>Y</a><b>Y</b>"
    );
}
