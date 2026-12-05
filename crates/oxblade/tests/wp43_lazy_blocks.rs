#![allow(missing_docs, clippy::unwrap_used)]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use oxblade::{
    engine::{Environment, Limits, Options, RenderBudget, RequestContext},
    error::ErrorKind,
    extend::{Body, PrefixComponentRender},
    loader::MemoryLoader,
    value::Value,
};

#[test]
fn cache_hit_skips_all_effects_and_body_budget() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let source = concat!(
        "@cache('key')",
        "@push('unwanted')<script/>@endpush\n",
        "@once('key'){{ 'bad' }}@endonce\n",
        "<x-probe-effect />",
        "@foreach(n in [1, 2]){{ n }}@endforeach\n",
        "{{ 1 / 0 }}@endcache\n",
        "@stack('unwanted')",
        "@once('key'){{ 'once' }}@endonce"
    );
    let limits = Limits {
        // Only the callback's output and the later @once key and output fit.
        output: "hitkeyonce".len(),
        expansion: 1,
        iterations: 0,
        ..Limits::default()
    };
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .options(Options {
            limits,
            ..Options::default()
        })
        .component_prefix("probe", move |_, _, _, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(PrefixComponentRender::Direct)
        })
        .block_directive_fn_lazy("cache", "endcache", |args, _body: Body, out, _| {
            assert_eq!(args.string(0)?, "key");
            out.raw("hit")
        })
        .unwrap()
        .build();
    let budget = RenderBudget::new(limits);
    let request = RequestContext {
        budget: Some(budget.clone()),
        ..RequestContext::default()
    };
    assert_eq!(
        env.render_layers("page", [Default::default()], &request, None)
            .unwrap(),
        "hitonce"
    );
    assert_eq!(budget.remaining_output(), 0);
    assert_eq!(budget.remaining_expansion(), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn second_render_errors_even_if_the_first_failed() {
    let env = Environment::builder(MemoryLoader::new().view("page", "@lazy()<b/>@endlazy"))
        .block_directive_fn_lazy("lazy", "endlazy", |_, body, out, _| {
            out.raw(body.render()?.as_str())?;
            body.render().map(|_| ())
        })
        .unwrap()
        .block_directive_fn_lazy("recover", "endrecover", |_, body, out, _| {
            let first = body.render().unwrap_err();
            assert!(!body.interrupted());
            assert!(first.message.contains("zero"), "{first}");
            let second = body.render().unwrap_err();
            assert!(second.message.contains("only be rendered once"), "{second}");
            out.raw("recovered")
        })
        .unwrap()
        .build();
    let error = env.render("page", Default::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    assert!(error.message.contains("only be rendered once"), "{error}");
    assert!(error.span.is_some());
    assert_eq!(error.chain[0].name, "page");
    assert_eq!(
        env.render_str("@recover{{ 1 / 0 }}@endrecover", Default::default())
            .unwrap(),
        "recovered"
    );
}

#[test]
fn caught_section_merge_errors_preserve_the_section_and_budget_charges() {
    for (original, attempted, limit) in [
        ("{{ 'A' }}", "@append", 4),
        ("{{ 'A' }}@parent()", "@stop", 6),
    ] {
        let template = format!(
            "@section('s'){original}@stop\n@recover()@section('s')<>{attempted}\n@endrecover\n@yield('s')"
        );
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .block_directive_fn_lazy("recover", "endrecover", |_, body, _, cx| {
                let error = body.render().unwrap_err();
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
                // The failed charge changes nothing, but the original section, the
                // new capture and any completed merge writes still cost bytes.
                assert_eq!(cx.request().budget.as_ref().unwrap().remaining_output(), 1);
                Ok(())
            })
            .unwrap()
            .build();
        let budget = RenderBudget::new(Limits {
            output: limit,
            ..Limits::default()
        });
        let request = RequestContext {
            budget: Some(budget.clone()),
            ..RequestContext::default()
        };
        assert_eq!(
            env.render_layers("page", [Default::default()], &request, None)
                .unwrap(),
            "A"
        );
        assert_eq!(budget.remaining_output(), 0);
    }
}

#[test]
fn caught_body_error_keeps_completed_stack_push_and_once_key() {
    let source = concat!(
        "@recover()",
        "@push('items')<item/>@endpush\n",
        "@once('seen')<discarded/>@endonce\n",
        "{{ 1 / 0 }}@endrecover\n",
        "@stack('items')",
        "@once('seen')<duplicate/>@endonce"
    );
    let env = Environment::builder(MemoryLoader::new())
        .block_directive_fn_lazy("recover", "endrecover", |_, body, _, _| {
            assert!(body.render().unwrap_err().message.contains("zero"));
            Ok(())
        })
        .unwrap()
        .build();
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        "<item/>"
    );
}

#[test]
fn function_blocks_capture_escaped_html_but_not_plain_text() {
    for plain_text in [false, true] {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&calls);
        let env = Environment::builder(MemoryLoader::new())
            .plain_text(plain_text)
            .helper(
                "probe",
                Arc::new(move |args| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(args[0].clone())
                }),
            )
            .directive_fn("mode", move |_, _, cx| {
                assert_eq!(cx.plain_text(), plain_text);
                Ok(())
            })
            .unwrap()
            .component_prefix("mode", move |_, _, cx, _| {
                assert_eq!(cx.plain_text(), plain_text);
                Ok(PrefixComponentRender::Direct)
            })
            .block_directive_fn("eager", "endeager", |_, html, out, cx| {
                assert!(!cx.plain_text());
                out.raw(html.as_str())
            })
            .unwrap()
            .block_directive_fn_lazy("lazy", "endlazy", move |_, body, out, cx| {
                assert_eq!(cx.plain_text(), plain_text);
                out.raw(body.render()?.as_str())
            })
            .unwrap()
            .block_directive_fn_lazy("skipbody", "endskipbody", |_, _, out, _| out.raw("skip"))
            .unwrap()
            .build();
        let data = || {
            [("value".into(), Value::string("<a>&"))]
                .into_iter()
                .collect()
        };
        let expected = "&lt;a&gt;&amp;";
        assert_eq!(
            env.render_str("@mode()<x-mode-probe />{{ value }}", data())
                .unwrap(),
            if plain_text { "<a>&" } else { expected }
        );
        for template in [
            "@eager(){{ probe(value) }}@endeager",
            "@lazy(){{ probe(value) }}@endlazy",
        ] {
            let result = env.render_str(template, data());
            if plain_text {
                let error = result.unwrap_err();
                assert_eq!(error.kind, ErrorKind::Render);
                assert!(error.message.contains("plain-text"), "{error}");
            } else {
                assert_eq!(result.unwrap(), expected);
            }
        }
        assert_eq!(
            env.render_str("@skipbody(){{ probe(value) }}@endskipbody", data())
                .unwrap(),
            "skip"
        );
        assert_eq!(calls.load(Ordering::SeqCst), if plain_text { 0 } else { 2 });
    }
}

#[test]
fn renders_in_the_current_scope_at_the_call_and_shares_stack_state() {
    let env = Environment::builder(MemoryLoader::new())
        .helper("identity", Arc::new(|args| Ok(args[0].clone())))
        .block_directive_fn_lazy("lazy", "endlazy", |args, body, out, cx| {
            out.raw("[")?;
            cx.stacks().push("items", |out| {
                out.escaped(&cx.call("identity", vec![args.get(0)?.clone()])?.display()?)
            })?;
            let html = body.render()?;
            out.raw(html.as_str())?;
            out.raw("]")
        })
        .unwrap()
        .build();

    // The block sees both caller locals and the callback's stack write. Body locals
    // shadow until the capture exits, and its own stack writes survive the capture.
    let source = concat!(
        "@let(label = 'outer')\n",
        "@foreach(n in [1, 2])",
        "@lazy(n){{ label }}:@stack('items')",
        "@let(label = 'inner')\n{{ label }}",
        "@push('items')+@endpush\n",
        "@endlazy\n",
        "{{ label }}@endforeach"
    );
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        "[outer:1inner]outer[outer:1+2inner]outer"
    );
}

#[test]
fn forwards_partial_capture_then_propagates_loop_control() {
    let env = Environment::builder(MemoryLoader::new())
        .block_directive_fn_lazy("lazy", "endlazy", |args, body, out, _| {
            assert!(!body.interrupted());
            out.raw(body.render()?.as_str())?;
            assert_eq!(body.interrupted(), args.integer(0)? == 1);
            out.raw("!")
        })
        .unwrap()
        .build();
    let source = concat!(
        "@foreach(n in [1, 2])",
        "@lazy(n)<b>{{ n }}</b>@if(n == 1)@continue @endif\n",
        "@endlazy\n",
        "<reached/>@endforeach!"
    );
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        "<b>1</b>!<b>2</b>!<reached/>!"
    );
}

#[test]
fn cache_skips_an_interrupted_body_but_writes_it_once() {
    let stored = Arc::new(Mutex::new(None::<oxblade::Html>));
    let cache = Arc::clone(&stored);
    let env = Environment::builder(MemoryLoader::new())
        .block_directive_fn_lazy("cache", "endcache", move |_, body, out, _| {
            let mut cached = cache.lock().unwrap();
            if let Some(hit) = &*cached {
                return out.raw(hit.as_str());
            }
            let html = body.render()?;
            out.raw(html.as_str())?;
            if !body.interrupted() {
                *cached = Some(html);
            }
            Ok(())
        })
        .unwrap()
        .build();
    let source = concat!(
        "@foreach(i in [1, 2])\n",
        "@cache('g', 60)x{{ i }}@if(i == 1)@break @endif\n",
        "@endcache\n",
        "@endforeach",
    );
    for _ in 0..2 {
        assert_eq!(env.render_str(source, Default::default()).unwrap(), "x1");
        assert!(stored.lock().unwrap().is_none());
    }
}

#[test]
fn forwarding_a_block_unchanged_preserves_parent_substitution() {
    let views = MemoryLoader::new()
        .view("layout", "@section('content')<u>BASE</u>@show")
        .view(
            "page",
            concat!(
                "@extends('layout')\n",
                "@section('content')\n",
                "A @wrap <b>x</b> @parent <i>y</i> @endwrap Z\n",
                "@endsection\n",
            ),
        );
    for lazy in [false, true] {
        let builder = Environment::builder(views.clone());
        let env = if lazy {
            builder.block_directive_fn_lazy("wrap", "endwrap", |_, body, out, _| {
                out.raw(body.render()?.as_str())
            })
        } else {
            builder.block_directive_fn("wrap", "endwrap", |_, body, out, _| out.raw(body.as_str()))
        }
        .unwrap()
        .build();
        assert_eq!(
            env.render("page", Default::default()).unwrap(),
            "A  <b>x</b> <u>BASE</u> <i>y</i>  Z\n",
        );
    }
}

#[test]
fn transformed_blocks_with_parent_error_at_the_opener() {
    let env = Environment::builder(MemoryLoader::new())
        .block_directive_fn("eager", "endeager", |_, body, out, _| {
            out.raw(&body.as_str().to_uppercase())
        })
        .unwrap()
        .block_directive_fn_lazy("lazy", "endlazy", |_, body, out, _| {
            out.raw(&body.render()?.as_str().to_uppercase())
        })
        .unwrap()
        .build();
    for (open, close) in [("eager", "endeager"), ("lazy", "endlazy")] {
        for body in ["<b>x</b>@parent()", "@parent"] {
            let template = format!("head\n@{open}(){body}\n@{close}");
            let error = env.render_str(&template, Default::default()).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Render);
            assert!(
                error
                    .message
                    .contains("requires forwarding the body unchanged")
            );
            assert_eq!(error.span.unwrap().start, 5);
        }
    }
}

#[test]
fn first_original_forward_reuses_capture_charge_but_other_writes_do_not() {
    let render = |limit, template| {
        let limits = Limits {
            output: limit,
            ..Limits::default()
        };
        let request = RequestContext {
            budget: Some(RenderBudget::new(limits)),
            ..RequestContext::default()
        };
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .block_directive_fn_lazy("lazy", "endlazy", |args, body, out, cx| {
                let mode = args.values().first().map(|_| args.integer(0)).transpose()?;
                if mode == Some(1) {
                    return out.raw("hit");
                }
                let html = body.render()?;
                match mode {
                    Some(2) => Ok(()),
                    Some(3) => {
                        out.raw(html.as_str())?;
                        out.raw(html.as_str())
                    }
                    Some(4) => out.raw(html.clone().as_str()),
                    Some(5) => {
                        drop(html);
                        let replacement = String::from("<p/>");
                        out.raw(&replacement)
                    }
                    Some(6) => out.raw(&html.as_str()[..3]),
                    Some(7) => cx.stacks().push("s", |out| out.raw(html.as_str())),
                    _ => out.raw(html.as_str()),
                }
            })
            .unwrap()
            .build();
        env.render_layers("page", [Default::default()], &request, None)
    };
    for (limit, template, expected) in [
        (3, "@lazy(1)<oversized/>@endlazy", "hit"),
        (4, "@lazy()@lazy<p/>@endlazy\n@endlazy", "<p/>"),
        (4, "@lazy(2)<p/>@endlazy", ""),
        (8, "@lazy(3)<p/>@endlazy", "<p/><p/>"),
        (8, "@lazy(4)<p/>@endlazy", "<p/>"),
        (8, "@lazy(5)<p/>@endlazy", "<p/>"),
        (7, "@lazy(6)<p/>@endlazy", "<p/"),
        (9, "@lazy(7)<p/>@endlazy", ""),
    ] {
        assert_eq!(render(limit, template).unwrap(), expected);
        let error = render(limit - 1, template).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{template}: {error}");
        assert!(error.span.is_some());
    }
}

#[test]
fn rendered_body_charges_iterations_and_collection_expansion() {
    let render = |limits, open| {
        let request = RequestContext {
            budget: Some(RenderBudget::new(limits)),
            ..RequestContext::default()
        };
        let view = format!("@lazy({open})@foreach(n in [1, 2]){{{{ n }}}}@endforeach\n@endlazy");
        Environment::builder(MemoryLoader::new().view("page", view))
            .block_directive_fn_lazy("lazy", "endlazy", |args, body, out, _| {
                if matches!(args.get(0)?, Value::Bool(true)) {
                    out.raw(body.render()?.as_str())?;
                }
                Ok(())
            })
            .unwrap()
            .build()
            .render_layers("page", [Default::default()], &request, None)
    };
    for (limits, message) in [
        (
            Limits {
                iterations: 1,
                ..Limits::default()
            },
            "loop iteration",
        ),
        (
            Limits {
                expansion: 1,
                ..Limits::default()
            },
            "collection expansion",
        ),
    ] {
        assert_eq!(render(limits, false).unwrap(), "");
        let error = render(limits, true).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert!(error.message.contains(message), "{error}");
    }
}
