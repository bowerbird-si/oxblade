#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use oxblade::{
    engine::{Environment, Limits, Options, RenderBudget, RenderState, RequestContext},
    error::{ErrorKind, Result},
    extend::PrefixComponentRender,
    loader::{Loader, MemoryLoader},
    region::{Registration, RenderedBody},
    value::{Value, ValueMap},
};

const PART: Registration = Registration::new("test.part", "1");

fn render(
    env: &Environment<impl Loader>,
    view: &str,
    request: &RequestContext<'_>,
) -> Result<String> {
    env.render_layers(view, [ValueMap::new()], request, None)
}

fn output_limit(output: usize) -> Options {
    Options {
        limits: Limits {
            output,
            ..Limits::default()
        },
        ..Options::default()
    }
}

#[test]
fn nested_values_keep_the_producers_trust_mode() {
    let views = MemoryLoader::new()
        .view("child", "<i>{{ label }}</i>")
        .view("parent", "{{ child }}");
    let html = Environment::builder(views.clone()).build();
    let plain = Environment::builder(views).plain_text(true).build();
    let data = || ValueMap::from([("label".into(), Value::string("<a>&"))]);

    let mut parent = ValueMap::new();
    html.nest(&mut parent, "child", "child", data()).unwrap();
    assert_eq!(
        html.render("parent", parent).unwrap(),
        "<i>&lt;a&gt;&amp;</i>"
    );

    let mut parent = ValueMap::new();
    plain.nest(&mut parent, "child", "child", data()).unwrap();
    assert_eq!(
        html.render("parent", parent).unwrap(),
        "&lt;i&gt;&lt;a&gt;&amp;&lt;/i&gt;"
    );
}

fn render_forwarding_default_request(
    eager: bool,
    parent_limit: usize,
    child_limit: usize,
) -> Result<String> {
    let child = Environment::builder(MemoryLoader::new().view("page", "long"))
        .options(output_limit(child_limit))
        .build();
    let parent = Environment::builder(
        MemoryLoader::new()
            .view("inline", "@forward()")
            .view("eager", "@forward_block()@endforward_block"),
    )
    .options(output_limit(parent_limit));
    let parent = if eager {
        parent.block_directive_fn("forward_block", "endforward_block", move |_, _, out, cx| {
            assert_eq!(render(&child, "page", cx.request())?, "long");
            out.raw("!")
        })?
    } else {
        parent.directive_fn("forward", move |_, out, cx| {
            assert_eq!(render(&child, "page", cx.request())?, "long");
            out.raw("!")
        })?
    };
    render(
        &parent.build(),
        if eager { "eager" } else { "inline" },
        &RequestContext::default(),
    )
}

#[test]
fn default_callbacks_do_not_bypass_a_smaller_child_limit() {
    for eager in [false, true] {
        assert_eq!(
            render_forwarding_default_request(eager, 16, 2)
                .unwrap_err()
                .kind,
            ErrorKind::Limit
        );
    }
}

#[test]
fn default_callbacks_spend_parent_allowance_on_child_work() {
    for eager in [false, true] {
        assert_eq!(
            render_forwarding_default_request(eager, 4, 16)
                .unwrap_err()
                .kind,
            ErrorKind::Limit
        );
        assert_eq!(
            render_forwarding_default_request(eager, 5, 16).unwrap(),
            "!"
        );
    }
}

#[test]
fn inherited_budget_also_obeys_the_child_environment_limits() {
    for (view, message) in [
        ("output", "output limit"),
        ("iteration", "iteration limit"),
        ("expansion", "expansion limit"),
        ("depth", "depth limit"),
    ] {
        let grandchild = Environment::builder(MemoryLoader::new().view("page", "YY")).build();
        let child = Environment::builder(
            MemoryLoader::new()
                .view("output", "{{ 'XX' }}@nested()")
                .view(
                    "iteration",
                    "@let(mut n = 0)@while(n < 3)@code(n += 1;)@endwhile",
                )
                .view("expansion", "@for(i in 0..3)@endfor")
                .view("depth", "@include('e')")
                .view("e", ""),
        )
        .options(Options {
            limits: Limits {
                output: 3,
                iterations: 2,
                expansion: 2,
                depth: if view == "depth" {
                    2
                } else {
                    Limits::default().depth
                },
            },
            ..Options::default()
        })
        .directive_fn("nested", move |_, _, cx| {
            render(&grandchild, "page", cx.request()).map(drop)
        })
        .unwrap()
        .build();
        let limits = Limits {
            output: 64,
            ..Limits::default()
        };
        let budget = RenderBudget::new(limits);
        let request = RequestContext {
            budget: Some(budget.clone()),
            ..Default::default()
        };
        // Keep shared view depth active while the child runs, and inspect its
        // error before the parent resumes on the unrestricted response handle.
        let env = Environment::builder(MemoryLoader::new().view("page", "@forward()"))
            .directive_fn("forward", move |_, out, cx| {
                let err = render(&child, view, cx.request()).unwrap_err();
                assert_eq!(err.kind, ErrorKind::Limit);
                assert!(err.message.contains(message), "{err}");
                out.raw("done")
            })
            .unwrap()
            .build();
        assert_eq!(render(&env, "page", &request).unwrap(), "done");
        if view == "output" {
            assert_eq!(budget.remaining_output(), limits.output - 2 - 4);
        }
    }
}

#[test]
fn direct_prefix_handler_forwards_explicit_budget_and_render_state() {
    let child =
        Environment::builder(MemoryLoader::new().view("page", "@push('s'){{ 'child' }}@endpush"))
            .build();
    let parent = Environment::builder(
        MemoryLoader::new().view("page", "<x-forward-child />@stack('s','empty')"),
    )
    .component_prefix("forward", move |_, _, cx, _| {
        assert_eq!(render(&child, "page", cx.request())?, "");
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    let budget = RenderBudget::new(Limits {
        output: 11,
        expansion: 1,
        ..Limits::default()
    })
    .with_render_state(RenderState::new());
    let request = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(render(&parent, "page", &request).unwrap(), "child");
    assert_eq!(budget.remaining_output(), 0); // name, capture and yield
    assert_eq!(budget.remaining_expansion(), 0);
}

#[test]
fn direct_prefix_handler_with_default_request_spends_parent_allowance() {
    for limit in [4, 5] {
        let child = Environment::builder(MemoryLoader::new().view("page", "long")).build();
        let parent = Environment::builder(MemoryLoader::new().view("page", "<x-forward-child />"))
            .options(output_limit(limit))
            .component_prefix("forward", move |_, _, cx, out| {
                assert_eq!(render(&child, "page", cx.request())?, "long");
                out.raw("!")?;
                Ok(PrefixComponentRender::Direct)
            })
            .build();
        let result = render(&parent, "page", &RequestContext::default());
        if limit == 4 {
            assert_eq!(result.unwrap_err().kind, ErrorKind::Limit);
        } else {
            assert_eq!(result.unwrap(), "!");
        }
    }
}

#[test]
fn section_substitution_charges_offsets_before_replacing_the_section() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        concat!(
            "@section('s'){{ 'A' }}@parent(){{ 'B' }}@endsection\n",
            "@part()@section('s'){{ 'X' }}@parent()@parent()@endsection\n@endpart\n",
            "@yield('s')",
        ),
    ))
    .options(output_limit(14))
    .region_fn("part", "endpart", PART, |region| {
        let err = region.render_body_plain(ValueMap::new()).err().unwrap();
        assert_eq!(err.kind, ErrorKind::Limit);
        Ok(())
    })
    .unwrap()
    .build();
    assert_eq!(env.render("page", ValueMap::new()).unwrap(), "AB");
}

#[test]
fn cross_budget_body_forwarding_charges_offsets_before_touching_the_destination() {
    let destination = Environment::builder(MemoryLoader::new().view(
        "page",
        "@section('s')@forward()@endsection\n@section('s','Z')@yield('s')",
    ))
    .directive_fn("forward", |_, out, cx| {
        let body = cx
            .request()
            .extension::<RefCell<Option<RenderedBody>>>()
            .unwrap()
            .borrow_mut()
            .take()
            .unwrap();
        out.raw("A")?;
        assert_eq!(out.write_body(body).unwrap_err().kind, ErrorKind::Limit);
        out.raw("B")
    })
    .unwrap()
    .build();
    let producer = Environment::builder(
        MemoryLoader::new().view("page", "@part(){{ 'X' }}@parent()@parent()@endpart"),
    )
    .region_fn("part", "endpart", PART, move |region| {
        let body = region.render_body_plain(ValueMap::new())?;
        let budget = RenderBudget::new(output_limit(8).limits);
        let request = RequestContext {
            budget: Some(budget.clone().with_extension(RefCell::new(Some(body)))),
            ..Default::default()
        };
        assert_eq!(render(&destination, "page", &request)?, "AB");
        assert_eq!(budget.remaining_output(), 3);
        Ok(())
    })
    .unwrap()
    .build();
    assert_eq!(producer.render("page", ValueMap::new()).unwrap(), "");
}

#[test]
fn dropping_request_drops_extensions_with_a_pending_region_body() {
    struct Pending {
        body: RefCell<Option<RenderedBody>>,
        dropped: Rc<Cell<bool>>,
    }

    impl Drop for Pending {
        fn drop(&mut self) {
            self.dropped.set(true);
        }
    }

    let env = Environment::builder(MemoryLoader::new().view("page", "@part(){{ 'body' }}@endpart"))
        .region_fn("part", "endpart", PART, |region| {
            let body = region.render_body_plain(ValueMap::new())?;
            region
                .request()
                .extension::<Pending>()
                .unwrap()
                .body
                .replace(Some(body));
            Ok(())
        })
        .unwrap()
        .build();
    let dropped = Rc::new(Cell::new(false));
    let request = RequestContext {
        budget: Some(
            RenderBudget::new(Limits::default()).with_extension(Pending {
                body: RefCell::new(None),
                dropped: dropped.clone(),
            }),
        ),
        ..Default::default()
    };
    assert_eq!(render(&env, "page", &request).unwrap(), "");
    assert!(
        request
            .extension::<Pending>()
            .unwrap()
            .body
            .borrow()
            .is_some()
    );
    assert!(!dropped.get());
    drop(request);
    assert!(dropped.get());
}
