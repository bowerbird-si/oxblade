#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    fs,
    sync::{Arc, Mutex},
};

use laravel::{
    Application,
    http::{IntoResponse, Request},
    testing::MakesHttpRequests,
    view::{Html, view},
};
use oxblade::{
    attributes::{AttributeBag, AttributeValue, Attributes},
    engine::{Limits, RenderBudget, RequestContext},
    error::{Error, ErrorKind},
    extend::{MarkedResponse, PrefixComponentRender, StructuralInstrumentation, StructuralRender},
    region::{RegionState, Registration},
    value::{Value, ValueMap},
};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider, RecordedView, RenderedView,
    render_region_marked_with_request, render_region_marked_with_request_and_values,
    render_region_response_with_request, render_region_response_with_request_and_values,
    render_region_with_request, render_region_with_request_and_values,
    render_view_marked_with_request, render_view_marked_with_request_and_values,
    render_view_with_request,
};

const OPEN: &str = "<!--[if BLOCK]><![endif]-->";
const CLOSE: &str = "<!--[if ENDBLOCK]><![endif]-->";
const CLEAN: &str =
    r#"<main>éP |<span class="nested">β </span>|<b>I </b><span class="nested">β </span></main>"#;

fn marked_request() -> RequestContext<'static> {
    RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_extension(flags())),
        ..RequestContext::default()
    }
}

fn flags() -> StructuralRender {
    StructuralRender::new().markers(true)
}

#[tokio::test]
async fn recorded_mount_and_selected_update_match_native_nested_livewire() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    for (name, source) in [
        (
            "page",
            "<main>é@if(true)P @endif|<x-test-child />|@island()<b>@if(true)I @endif</b><x-test-child />@endisland</main>",
        ),
        ("child", "<span>@if(true)β @endif</span>"),
        (
            "splice",
            "<main>é|@tail()@verbatim\n|after</main>@endverbatim",
        ),
        (
            "splice_crlf",
            "<main>é|@tail_cr()@verbatim\n|after</main>@endverbatim",
        ),
        ("tail_cr", "@if(true)tail @endif\r"),
        ("tail", "@if(true)tail @endif"),
    ] {
        fs::write(views.join(format!("{name}.blade.html")), source).unwrap();
    }
    let native: serde_json::Value = serde_json::from_str(include_str!(
        "../../../conformance/markers/typed-splices.json"
    ))
    .unwrap();
    let saved = Arc::new(Mutex::new(None));
    let stored = Arc::clone(&saved);
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let stored = Arc::clone(&stored);
                BladeEngine::new().extend(move |builder| {
                    let stored = Arc::clone(&stored);
                    builder
                        .structural_instrumentation(
                            StructuralInstrumentation::new(Registration::new("test.typed", "1"))
                                .markers(OPEN, CLOSE),
                        )
                        .unwrap()
                        .component_prefix("test", |_, _, ctx, out| {
                            let child =
                                render_view_marked_with_request(&view("child", ()), ctx.request())
                                    .map_err(|error| {
                                        Error::new(ErrorKind::Render, error.to_string(), None)
                                    })?;
                            let budget = ctx
                                .request()
                                .budget
                                .clone()
                                .unwrap_or_else(|| RenderBudget::new(Limits::default()));
                            let child = child.with_html_inserted(
                                5,
                                &oxblade::Html::new(r#" class="nested""#),
                                &budget,
                            )?;
                            out.write_marked(child)?;
                            Ok(PrefixComponentRender::Direct)
                        })
                        .directive_fn("tail", |_, out, ctx| {
                            let tail =
                                render_view_marked_with_request(&view("tail", ()), ctx.request())
                                    .map_err(|error| {
                                    Error::new(ErrorKind::Render, error.to_string(), None)
                                })?;
                            out.write_marked(tail)
                        })
                        .unwrap()
                        .directive_fn("tail_cr", |_, out, ctx| {
                            let tail = render_view_marked_with_request(
                                &view("tail_cr", ()),
                                ctx.request(),
                            )
                            .map_err(|error| {
                                Error::new(ErrorKind::Render, error.to_string(), None)
                            })?;
                            out.write_marked(tail)
                        })
                        .unwrap()
                        .region_view("page")
                        .region_fn(
                            "island",
                            "endisland",
                            Registration::new("test.island", "1"),
                            move |region| {
                                if let Some(selection) = region.bound_selection() {
                                    *stored.lock().unwrap() = Some(selection.clone());
                                }
                                let body =
                                    region.render_body_marked(Default::default(), |_| Ok(()))?;
                                assert_eq!(
                                    body.html().as_str(),
                                    r#"<b>I </b><span class="nested">β </span>"#
                                );
                                region.out().write_marked(body)
                            },
                        )
                        .unwrap()
                })
            }));
        })
        .with_routing(move |routing, _| {
            let saved = Arc::clone(&saved);
            routing.routes(move |routes| {
                routes.get("/mount", |mut request: Request| async move {
                    request.extensions_mut().insert(flags());
                    RecordedView::new(view("page", ()), &request)
                });
                routes.get("/splice", |mut request: Request| async move {
                    request.extensions_mut().insert(flags());
                    RecordedView::new(view("splice", ()), &request)
                });
                routes.get("/splice-crlf", |mut request: Request| async move {
                    request.extensions_mut().insert(flags());
                    RecordedView::new(view("splice_crlf", ()), &request)
                });
                routes.get("/clean", || async move {
                    let request = marked_request();
                    let page = view("page", ());
                    assert_eq!(page.render().unwrap().as_str(), CLEAN);
                    assert_eq!(
                        render_view_with_request(&page, &request).unwrap(),
                        RenderedView::Html(Html::raw(CLEAN))
                    );
                    Html::raw(
                        render_view_marked_with_request(&page, &request)
                            .unwrap()
                            .freeze()
                            .as_str(),
                    )
                });
                let saved = Arc::clone(&saved);
                routes.get("/update", move || {
                    let selection = saved.lock().unwrap().clone().unwrap();
                    async move {
                        let (assembled, native_response) = {
                            let request = marked_request();
                            let state = RegionState::default();
                            let plain =
                                render_region_with_request(&selection, &state, &request).unwrap();
                            let marked =
                                render_region_marked_with_request(&selection, &state, &request)
                                    .unwrap();
                            assert_eq!(
                                plain,
                                RenderedView::Html(Html::raw(marked.html().as_str()))
                            );
                            let budget = request.budget.as_ref().unwrap();
                            let mut response = MarkedResponse::new(budget);
                            response.write_marked(marked).unwrap();
                            let assembled = response.into_response().into_response_bytes();
                            let native_response =
                                render_region_response_with_request(&selection, &state, &request)
                                    .unwrap();
                            (assembled, native_response)
                        };
                        let body = axum::body::to_bytes(
                            native_response.into_http().into_body(),
                            usize::MAX,
                        )
                        .await
                        .unwrap();
                        assert_eq!(body.as_ref(), assembled);
                        Html::raw(String::from_utf8(assembled).unwrap()).into_response()
                    }
                });
            });
        })
        .create();
    assert_eq!(
        app.get("/mount").await.assert_ok().text(),
        native["mount"].as_str().unwrap()
    );
    assert_eq!(
        app.get("/update").await.assert_ok().text(),
        native["island"].as_str().unwrap()
    );
    assert_eq!(
        app.get("/splice").await.assert_ok().text(),
        native["splice"].as_str().unwrap()
    );
    assert_eq!(
        app.get("/splice-crlf").await.assert_ok().text(),
        native["splice_crlf"].as_str().unwrap()
    );
    assert_eq!(app.get("/clean").await.assert_ok().text(), CLEAN);
}

fn sample_bag() -> AttributeBag {
    let mut attrs = Attributes::new();
    attrs.insert("class".into(), AttributeValue::Text("btn".into()));
    attrs.insert(
        "data-label".into(),
        AttributeValue::Text(r#"<"quoted">"#.into()),
    );
    AttributeBag::new(attrs)
}

fn sample_values() -> ValueMap<'static> {
    let mut values = ValueMap::new();
    values.insert("attributes".into(), Value::object(sample_bag()));
    values
}

#[tokio::test]
async fn marked_view_and_region_values_preserve_markers_bag_methods_and_isolation() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(views.join("components")).unwrap();
    for (name, source) in [
        (
            "host",
            "<section {{ attributes.merge({ class: 'primary' }) }}>@if(true)M @endif|@include('partial')|<x-card />|@island()@if(true)I @endif<div {{ attributes.merge({ class: 'island' }) }}>@include('partial')|<x-card />|@inner()@isset(attributes)[LEAK]@else[OK]@endisset @endinner</div>@endisland</section>",
        ),
        (
            "partial",
            "@isset(attributes)@if(attributes.has('data-label'))[LEAK]@else[NO-LABEL]@endif @else[NO-ATTR]@endisset",
        ),
        (
            "components/card",
            "<i>@isset(attributes)@if(attributes.has('data-label'))[LEAK]@else[COMP]@endif @else[COMP]@endisset</i>",
        ),
    ] {
        fs::write(views.join(format!("{name}.blade.html")), source).unwrap();
    }
    let saved = Arc::new(Mutex::new(None));
    let stored = Arc::clone(&saved);
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let stored = Arc::clone(&stored);
                BladeEngine::new().extend(move |builder| {
                    let stored = Arc::clone(&stored);
                    builder
                        .structural_instrumentation(
                            StructuralInstrumentation::new(Registration::new("test.values", "1"))
                                .markers(OPEN, CLOSE),
                        )
                        .unwrap()
                        .region_view("host")
                        .region_fn(
                            "island",
                            "endisland",
                            Registration::new("test.island", "1"),
                            move |region| {
                                if let Some(selection) = region.bound_selection() {
                                    *stored.lock().unwrap() = Some(selection.clone());
                                }
                                let mut scope = ValueMap::new();
                                scope.insert(
                                    "attributes".into(),
                                    Value::object(AttributeBag::default()),
                                );
                                let body = region.render_body_marked(scope, |_| Ok(()))?;
                                region.out().write_marked(body)
                            },
                        )
                        .unwrap()
                        .region_fn(
                            "inner",
                            "endinner",
                            Registration::new("test.inner", "1"),
                            |region| {
                                let body =
                                    region.render_body_marked(Default::default(), |_| Ok(()))?;
                                region.out().write_marked(body)
                            },
                        )
                        .unwrap()
                })
            }));
        })
        .with_routing(move |routing, _| {
            let saved = Arc::clone(&saved);
            routing.routes(move |routes| {
                routes.get("/view-marked-values", || async move {
                    let request = marked_request();
                    let v = view("host", ());
                    let marked =
                        render_view_marked_with_request_and_values(&v, &request, sample_values())
                            .unwrap();
                    assert!(
                        v.data().is_empty(),
                        "original View data must remain untouched"
                    );
                    let clean = marked.html().as_str().to_owned();
                    assert!(!clean.contains(OPEN), "clean HTML must not expose markers");
                    assert!(clean.contains(
                        r#"<section class="primary btn" data-label="&lt;&quot;quoted&quot;&gt;">"#
                    ));
                    assert!(
                        clean.contains("M |[NO-ATTR]|<i>[COMP] </i>|"),
                        "unexpected clean HTML: {clean}"
                    );
                    assert!(!clean.contains("LEAK"));

                    let budget = request.budget.as_ref().unwrap();
                    let mut response = MarkedResponse::new(budget);
                    response.write_marked(marked).unwrap();
                    let bytes = response.into_response().into_response_bytes();
                    let wire = String::from_utf8(bytes).unwrap();
                    assert!(
                        wire.contains(&format!("{OPEN}M {CLOSE}")),
                        "marked view must preserve block markers: {wire}"
                    );
                    assert!(
                        wire.contains(&format!("{OPEN}I {CLOSE}")),
                        "marked view must preserve nested island markers: {wire}"
                    );
                    Html::raw(wire)
                });
                let saved_budget = Arc::clone(&saved);
                routes.get("/budget-and-deep", move || {
                    let selection = saved_budget.lock().unwrap().clone().unwrap();
                    async move {
                        // Tight expansion budget on AttributeBag in both marked view and region response.
                        let mut big_attrs = Attributes::new();
                        for i in 0..8 {
                            big_attrs.insert(
                                format!("data-k{i}"),
                                AttributeValue::Bool(false),
                            );
                        }
                        let mut big_values = ValueMap::new();
                        big_values.insert(
                            "attributes".into(),
                            Value::object(AttributeBag::new(big_attrs)),
                        );
                        let make_tight = || RequestContext {
                            budget: Some(
                                RenderBudget::new(Limits {
                                    expansion: 4,
                                    ..Limits::default()
                                })
                                .with_extension(flags()),
                            ),
                            ..RequestContext::default()
                        };
                        for err in [
                            render_view_marked_with_request_and_values(
                                &view("host", ()),
                                &make_tight(),
                                big_values.clone(),
                            )
                            .err()
                            .expect("expected expansion limit error on marked view"),
                            render_region_with_request_and_values(
                                &selection,
                                &RegionState::default(),
                                &make_tight(),
                                big_values.clone(),
                            )
                            .unwrap_err(),
                            render_region_marked_with_request_and_values(
                                &selection,
                                &RegionState::default(),
                                &make_tight(),
                                big_values.clone(),
                            )
                            .err()
                            .expect("expected expansion limit error on marked region"),
                            render_region_response_with_request_and_values(
                                &selection,
                                &RegionState::default(),
                                &make_tight(),
                                big_values,
                            )
                            .unwrap_err(),
                        ] {
                            assert!(
                                err.to_string()
                                    .contains("collection expansion limit exceeded"),
                                "unexpected expansion error: {err}"
                            );
                        }

                        // Deep values rejected upfront on all three region *_and_values entry points on a 2 MiB stack.
                        let selection_clone = selection.clone();
                        std::thread::Builder::new()
                            .stack_size(2 * 1024 * 1024)
                            .spawn(move || {
                                let request = RequestContext::default();
                                let state = RegionState::default();
                                for err in [
                                    render_region_with_request_and_values(
                                        &selection_clone,
                                        &state,
                                        &request,
                                        deep_map(100_000),
                                    )
                                    .unwrap_err(),
                                    render_region_marked_with_request_and_values(
                                        &selection_clone,
                                        &state,
                                        &request,
                                        deep_map(100_000),
                                    )
                                    .err()
                                    .expect("expected depth error"),
                                    render_region_response_with_request_and_values(
                                        &selection_clone,
                                        &state,
                                        &request,
                                        deep_map(100_000),
                                    )
                                    .unwrap_err(),
                                ] {
                                    assert!(
                                        err.to_string()
                                            .contains("owned render data depth limit exceeded"),
                                        "unexpected error: {err}"
                                    );
                                }
                            })
                            .unwrap()
                            .join()
                            .unwrap();

                        Html::raw("ok")
                    }
                });
                let saved = Arc::clone(&saved);
                routes.get("/region-values", move || {
                    let selection = saved.lock().unwrap().clone().unwrap();
                    async move {
                        let (clean_str, marked_wire, response_wire) = {
                            let request = marked_request();
                            let state = RegionState::default();

                            let plain = render_region_with_request_and_values(
                                &selection,
                                &state,
                                &request,
                                sample_values(),
                            )
                            .unwrap();
                            let RenderedView::Html(plain_html) = plain else {
                                panic!("expected HTML region render");
                            };
                            let clean_str = plain_html.as_str().to_owned();
                            assert!(
                                !clean_str.contains(OPEN),
                                "clean region render must not expose markers"
                            );
                            assert_eq!(
                                clean_str,
                                r#"I <div class="island btn" data-label="&lt;&quot;quoted&quot;&gt;">[NO-LABEL] |<i>[COMP] </i>|[OK] </div>"#
                            );

                            let marked = render_region_marked_with_request_and_values(
                                &selection,
                                &state,
                                &request,
                                sample_values(),
                            )
                            .unwrap();
                            assert_eq!(marked.html().as_str(), clean_str);
                            let budget = request.budget.as_ref().unwrap();
                            let mut assembled = MarkedResponse::new(budget);
                            assembled.write_marked(marked).unwrap();
                            let marked_wire =
                                String::from_utf8(assembled.into_response().into_response_bytes())
                                    .unwrap();

                            let response = render_region_response_with_request_and_values(
                                &selection,
                                &state,
                                &request,
                                sample_values(),
                            )
                            .unwrap();
                            (clean_str, marked_wire, response)
                        };
                        let body = axum::body::to_bytes(
                            response_wire.into_http().into_body(),
                            usize::MAX,
                        )
                        .await
                        .unwrap();
                        let response_text = String::from_utf8(body.to_vec()).unwrap();
                        assert_eq!(response_text, marked_wire);
                        assert!(
                            response_text.contains(&format!("{OPEN}I {CLOSE}")),
                            "region response must preserve markers: {response_text}"
                        );
                        assert_eq!(
                            response_text.replace(OPEN, "").replace(CLOSE, ""),
                            clean_str
                        );
                        Html::raw(response_text)
                    }
                });
            });
        })
        .create();

    app.get("/view-marked-values").await.assert_ok();
    app.get("/region-values").await.assert_ok();
    app.get("/budget-and-deep").await.assert_ok();
}

fn deep_map(depth: usize) -> ValueMap<'static> {
    let mut current = Value::Int(1);
    for _ in 0..depth {
        let mut map = ValueMap::new();
        map.insert("n".into(), current);
        current = Value::Map(map);
    }
    let mut root = ValueMap::new();
    root.insert("deep".into(), current);
    root
}

#[test]
fn marked_view_and_region_values_reject_deep_values_without_stack_overflow() {
    let handle = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let request = RequestContext::default();
            let err = render_view_marked_with_request_and_values(
                &view("missing", ()),
                &request,
                deep_map(100_000),
            )
            .err()
            .expect("expected owned data depth error");
            assert!(
                err.to_string()
                    .contains("owned render data depth limit exceeded"),
                "unexpected error: {err}"
            );
        })
        .unwrap();
    handle.join().unwrap();
}

#[tokio::test]
async fn standalone_region_top_level_survives_repeat_retry_prologue_and_extends_each_isolation() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    for (name, source) in [
        (
            "page",
            "@repeat(badge)@if(fail_once){{ missing_var }}@endif[{{ badge }}|{{ shadowed }}]@endrepeat\n\
             @budget_retry()ok @endbudget_retry\n\
             @isolated()@extends('layout')@section('body'){{ badge }}|@each('row', items, 'item')@endsection\n@endisolated",
        ),
        (
            "layout",
            "<L>@isset(badge)[LEAK-LAYOUT]@else[OK-LAYOUT]@endisset:@yield('body')</L>",
        ),
        (
            "row",
            "<R>{{ item }}:@isset(badge)[LEAK-EACH]@else[OK-EACH]@endisset</R>",
        ),
    ] {
        fs::write(views.join(format!("{name}.blade.html")), source).unwrap();
    }

    let repeat_sel = Arc::new(Mutex::new(None));
    let retry_sel = Arc::new(Mutex::new(None));
    let isolated_sel = Arc::new(Mutex::new(None));
    let r1 = Arc::clone(&repeat_sel);
    let r2 = Arc::clone(&retry_sel);
    let r3 = Arc::clone(&isolated_sel);

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let r1 = Arc::clone(&r1);
                let r2 = Arc::clone(&r2);
                let r3 = Arc::clone(&r3);
                BladeEngine::new().extend(move |builder| {
                    let r1 = Arc::clone(&r1);
                    let r2 = Arc::clone(&r2);
                    let r3 = Arc::clone(&r3);
                    builder
                        .structural_instrumentation(
                            StructuralInstrumentation::new(Registration::new("test.repeat", "1"))
                                .markers(OPEN, CLOSE),
                        )
                        .unwrap()
                        .region_view("page")
                        .region_fn(
                            "repeat",
                            "endrepeat",
                            Registration::new("test.r1", "1"),
                            move |region| {
                                {
                                    let mut slot = r1.lock().unwrap();
                                    if slot.is_none() {
                                        *slot = region.bound_selection().cloned();
                                        return Ok(());
                                    }
                                }
                                // First attempt fails in body; second and third calls must still see top_level
                                // and verify prologue get / eval_opener / overlay precedence.
                                let mut scope_fail = ValueMap::new();
                                scope_fail.insert("fail_once".into(), Value::Bool(true));
                                scope_fail.insert("badge".into(), Value::string("from-scope"));
                                scope_fail.insert("shadowed".into(), Value::string("from-scope"));
                                assert!(region.render_body(scope_fail, |_| Ok(())).is_err());

                                let mut scope_ok = ValueMap::new();
                                scope_ok.insert("fail_once".into(), Value::Bool(false));
                                scope_ok.insert("badge".into(), Value::string("from-scope"));
                                scope_ok.insert("shadowed".into(), Value::string("from-scope"));
                                let first = region.render_body(scope_ok.clone(), |prologue| {
                                    assert_eq!(
                                        prologue
                                            .get("badge")
                                            .and_then(|v| v.as_str().map(str::to_owned)),
                                        Some("from-top".to_owned()),
                                        "prologue.get must see top_level over scope"
                                    );
                                    let opener = prologue.eval_opener()?;
                                    assert_eq!(
                                        opener.args().get(0)?.as_str(),
                                        Some("from-top"),
                                        "prologue.eval_opener must see top_level over scope"
                                    );
                                    let mut overlay = ValueMap::new();
                                    overlay
                                        .insert("shadowed".into(), Value::string("from-overlay"));
                                    prologue.overlay(overlay)?;
                                    Ok(())
                                })?;
                                let second = region.render_body_marked(scope_ok, |prologue| {
                                    assert_eq!(
                                        prologue
                                            .get("badge")
                                            .and_then(|v| v.as_str().map(str::to_owned)),
                                        Some("from-top".to_owned()),
                                        "second render_body_marked must still see top_level"
                                    );
                                    let mut overlay = ValueMap::new();
                                    overlay
                                        .insert("shadowed".into(), Value::string("from-overlay-2"));
                                    prologue.overlay(overlay)?;
                                    Ok(())
                                })?;
                                region.out().write_body(first)?;
                                region.out().write_marked(second)
                            },
                        )
                        .unwrap()
                        .region_fn(
                            "budget_retry",
                            "endbudget_retry",
                            Registration::new("test.r2", "1"),
                            move |region| {
                                {
                                    let mut slot = r2.lock().unwrap();
                                    if slot.is_none() {
                                        *slot = region.bound_selection().cloned();
                                        return Ok(());
                                    }
                                }
                                // Catch the first budget rejection and retry: retry MUST ALSO fail
                                // (top_level must not have been drained by the rejected attempt).
                                let first_err = region
                                    .render_body(ValueMap::new(), |_| Ok(()))
                                    .err()
                                    .expect("first attempt must fail expansion limit");
                                assert!(
                                    first_err
                                        .to_string()
                                        .contains("collection expansion limit exceeded"),
                                    "unexpected first error: {first_err}"
                                );
                                let retry = region.render_body(ValueMap::new(), |_| Ok(()))?;
                                region.out().write_body(retry)
                            },
                        )
                        .unwrap()
                        .region_fn(
                            "isolated",
                            "endisolated",
                            Registration::new("test.r3", "1"),
                            move |region| {
                                {
                                    let mut slot = r3.lock().unwrap();
                                    if slot.is_none() {
                                        *slot = region.bound_selection().cloned();
                                        return Ok(());
                                    }
                                }
                                let mut scope = ValueMap::new();
                                scope.insert(
                                    "items".into(),
                                    Value::List(vec![Value::string("a"), Value::string("b")]),
                                );
                                let body = region.render_body(scope, |_| Ok(()))?;
                                region.out().write_body(body)
                            },
                        )
                        .unwrap()
                })
            }));
        })
        .with_routing(move |routing, _| {
            let repeat_sel = Arc::clone(&repeat_sel);
            let retry_sel = Arc::clone(&retry_sel);
            let isolated_sel = Arc::clone(&isolated_sel);
            routing.routes(move |routes| {
                routes.get("/capture", || async move {
                    render_view_with_request(&view("page", ()), &RequestContext::default())
                        .unwrap();
                    Html::raw("ok")
                });
                routes.get("/run", move || {
                    let repeat_sel = repeat_sel.lock().unwrap().clone().unwrap();
                    let retry_sel = retry_sel.lock().unwrap().clone().unwrap();
                    let isolated_sel = isolated_sel.lock().unwrap().clone().unwrap();
                    async move {
                        let mut values = ValueMap::new();
                        values.insert("badge".into(), Value::string("from-top"));
                        values.insert("shadowed".into(), Value::string("from-top"));

                        let repeated = render_region_with_request_and_values(
                            &repeat_sel,
                            &RegionState::default(),
                            &marked_request(),
                            values.clone(),
                        )
                        .unwrap();
                        let RenderedView::Html(repeated_html) = repeated else {
                            panic!("expected HTML");
                        };
                        assert_eq!(
                            repeated_html.as_str(),
                            "[from-top|from-overlay][from-top|from-overlay-2]"
                        );

                        // Budget retry must NOT bypass the top_level bag expansion check.
                        let mut big_attrs = Attributes::new();
                        for i in 0..8 {
                            big_attrs.insert(format!("data-k{i}"), AttributeValue::Bool(false));
                        }
                        let mut big_values = ValueMap::new();
                        big_values.insert(
                            "attributes".into(),
                            Value::object(AttributeBag::new(big_attrs)),
                        );
                        let tight = RequestContext {
                            budget: Some(RenderBudget::new(Limits {
                                expansion: 4,
                                ..Limits::default()
                            })),
                            ..RequestContext::default()
                        };
                        let retry_err = render_region_with_request_and_values(
                            &retry_sel,
                            &RegionState::default(),
                            &tight,
                            big_values,
                        )
                        .unwrap_err();
                        assert!(
                            retry_err
                                .to_string()
                                .contains("collection expansion limit exceeded"),
                            "retry must still fail expansion limit: {retry_err}"
                        );

                        // @extends and @each inside a standalone region must not see top_level.
                        let isolated = render_region_with_request_and_values(
                            &isolated_sel,
                            &RegionState::default(),
                            &RequestContext::default(),
                            values.clone(),
                        )
                        .unwrap();
                        let RenderedView::Html(isolated_html) = isolated else {
                            panic!("expected HTML");
                        };
                        assert_eq!(
                            isolated_html.as_str(),
                            "<L>[OK-LAYOUT]:from-top|<R>a:[OK-EACH]</R><R>b:[OK-EACH]</R></L>"
                        );

                        Html::raw("ok")
                    }
                });
            });
        })
        .create();

    app.get("/capture").await.assert_ok();
    app.get("/run").await.assert_ok();
}

#[tokio::test]
async fn marked_with_values_rejects_plain_text_views_and_regions() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("plain_note.blade.html"),
        "plain @plain_region()body @endplain_region",
    )
    .unwrap();

    let plain_sel = Arc::new(Mutex::new(None));
    let stored = Arc::clone(&plain_sel);
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let stored = Arc::clone(&stored);
                BladeEngine::new().extend(move |builder| {
                    let stored = Arc::clone(&stored);
                    builder
                        .plain_text(true)
                        .structural_instrumentation(
                            StructuralInstrumentation::new(Registration::new("test.plain", "1"))
                                .markers(OPEN, CLOSE),
                        )
                        .unwrap()
                        .region_view("plain_note")
                        .region_fn(
                            "plain_region",
                            "endplain_region",
                            Registration::new("test.pr", "1"),
                            move |region| {
                                if let Some(selection) = region.bound_selection() {
                                    *stored.lock().unwrap() = Some(selection.clone());
                                }
                                Ok(())
                            },
                        )
                        .unwrap()
                })
            }));
        })
        .with_routing(move |routing, _| {
            let plain_sel = Arc::clone(&plain_sel);
            routing.routes(move |routes| {
                routes.get("/capture", || async move {
                    let rendered = render_view_with_request(
                        &view("plain_note", ()),
                        &RequestContext::default(),
                    )
                    .unwrap();
                    assert!(matches!(rendered, RenderedView::PlainText(_)));
                    Html::raw("ok")
                });
                routes.get("/check", move || {
                    let plain_sel = plain_sel.lock().unwrap().clone().unwrap();
                    async move {
                        assert!(plain_sel.is_plain_text());
                        let mut values = ValueMap::new();
                        values.insert("badge".into(), Value::string("from-top"));

                        let plain_err = render_view_marked_with_request_and_values(
                            &view("plain_note", ()),
                            &marked_request(),
                            values.clone(),
                        )
                        .err()
                        .expect("plain-text view must be rejected by marked render");
                        assert!(
                            plain_err.to_string().contains("marked HTML"),
                            "unexpected plain-text view error: {plain_err}"
                        );

                        let plain_region_err = render_region_marked_with_request_and_values(
                            &plain_sel,
                            &RegionState::default(),
                            &marked_request(),
                            values,
                        )
                        .err()
                        .expect("plain-text region must be rejected by marked render");
                        assert!(
                            plain_region_err.to_string().contains("plain text"),
                            "unexpected plain-text region error: {plain_region_err}"
                        );
                        Html::raw("ok")
                    }
                });
            });
        })
        .create();

    app.get("/capture").await.assert_ok();
    app.get("/check").await.assert_ok();
}

#[tokio::test]
async fn pagination_links_replay_markers_in_marked_renders_and_stay_clean_in_value_renders() {
    use oxblade::extend::{MountSelection, StructuralEvent, StructuralFrameState};
    use serde_json::json;

    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        "<main>{{ p.links('partial') }}|@include('partial')|{{ p.links('partial').to_string().len() }}|{{ p.links('partial').to_string() + '!' }}</main>",
    )
    .unwrap();
    fs::write(
        views.join("partial.blade.html"),
        "<div>@if(true)page @endif\n@foreach(x in [1]){{ x }}@endforeach</div>",
    )
    .unwrap();

    let loop_events = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = Arc::clone(&loop_events);

    let pager = || {
        json!({
            "path": "http://localhost/probe",
            "first_page_url": "http://localhost/probe?page=1",
            "prev_page_url": null,
            "next_page_url": "http://localhost/probe?page=2",
            "current_page": 1,
            "per_page": 2,
            "last_page": 4,
            "total": 8,
            "from": 1,
            "to": 2,
            "data": [1, 2]
        })
    };

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder
                        .structural_instrumentation(
                            StructuralInstrumentation::new(Registration::new("probe.pager", "1"))
                                .markers(OPEN, CLOSE)
                                .smart_keys(MountSelection::default().prefix("wire")),
                        )
                        .unwrap()
                })
            }));
        })
        .with_routing(move |routing, _| {
            let log_marked = Arc::clone(&log);
            routing.routes(move |routes| {
                routes.get("/marked", move || {
                let log_marked = Arc::clone(&log_marked);
                async move {
                    let state = StructuralFrameState::new();
                    let budget = RenderBudget::new(Limits::default()).with_extension(
                        StructuralRender::new()
                            .markers(true)
                            .frames(true)
                            .frame_state(state)
                            .observe(move |event| {
                                if let StructuralEvent::Loop { phase, .. } = event {
                                    log_marked.lock().unwrap().push(format!("{phase:?}"));
                                }
                            }),
                    );
                    let request = RequestContext {
                        budget: Some(budget.clone()),
                        ..RequestContext::default()
                    };
                    let piece = render_view_marked_with_request_and_values(
                        &view("page", json!({ "p": pager() })),
                        &request,
                        ValueMap::new(),
                    )
                    .unwrap();
                    let clean = piece.html().as_str().to_owned();
                    let expected_clean =
                        "<main><div>page 1</div>|<div>page 1</div>|17|&lt;div&gt;page 1&lt;/div&gt;!</main>";
                    assert_eq!(clean, expected_clean);

                    let mut response = MarkedResponse::new(&budget);
                    response.write_marked(piece).unwrap();
                    let wire =
                        String::from_utf8(response.into_response().into_response_bytes()).unwrap();
                    let marked_part = format!("<div>{OPEN}page {CLOSE}{OPEN}1{CLOSE}</div>");
                    assert_eq!(
                        wire,
                        format!("<main>{marked_part}|{marked_part}|17|&lt;div&gt;page 1&lt;/div&gt;!</main>")
                    );
                    assert_eq!(wire.replace(OPEN, "").replace(CLOSE, ""), expected_clean);

                    // Value render stays completely marker-free even with markers(true) attached.
                    let RenderedView::Html(value_rendered) =
                        render_view_with_request(&view("page", json!({ "p": pager() })), &request)
                            .unwrap()
                    else {
                        panic!("expected HTML view");
                    };
                    assert_eq!(value_rendered.as_str(), expected_clean);

                    Html::raw(wire)
                }
            });
                routes.get("/response", move |req: Request| async move {
                    let recorded = RecordedView::new(view("page", json!({ "p": pager() })), &req);
                    recorded.into_response_with_extension(StructuralRender::new().markers(true))
                });
            });
        })
        .create();

    app.get("/marked").await.assert_ok();
    // Only @include('partial') fires smart-key loop events (4 events: Enter, IterationStart,
    // NormalTail, Leave); p.links('partial') must NOT fire smart-key frame events.
    assert_eq!(
        loop_events.lock().unwrap().len(),
        4,
        "pagination links must not trigger smart-key frame events: {:?}",
        loop_events.lock().unwrap()
    );

    let marked_part = format!("<div>{OPEN}page {CLOSE}{OPEN}1{CLOSE}</div>");
    let response_body = app.get("/response").await.assert_ok().text();
    assert_eq!(
        response_body,
        format!("<main>{marked_part}|{marked_part}|17|&lt;div&gt;page 1&lt;/div&gt;!</main>")
    );
}

#[tokio::test]
async fn marked_single_fragment_views_and_prefix_options_preserve_sites() {
    use oxblade::extend::PrefixComponentOptions;
    use serde_json::json;

    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        concat!(
            "<header>@if(true)OUTER @endif</header>",
            "@fragment('panel')",
            "<section {{ attributes ?? '' }}>@if(true)<b>{{ title }}</b>@endif",
            "<x-panel-box><x-slot name=\"pageTitle\"> H </x-slot>@if(true)<i>S</i>@endif </x-panel-box>\n",
            "<u>next</u></section>",
            "@endfragment",
        ),
    )
    .unwrap();

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new()
                    .extend(|builder| {
                        builder
                            .structural_instrumentation(
                                StructuralInstrumentation::new(Registration::new(
                                    "test.fragment.marked",
                                    "1",
                                ))
                                .markers(OPEN, CLOSE),
                            )
                            .unwrap()
                    })
                    .component_prefix_with_options(
                        "panel",
                        PrefixComponentOptions::new()
                            .preserve_slots(true)
                            .preserve_closing_newline(true),
                        |_, _, ctx, out| {
                            let slots = ctx.slots();
                            assert_eq!(slots.names().collect::<Vec<_>>(), ["pageTitle", "slot"]);
                            out.write_marked(slots.marked("pageTitle")?.unwrap())?;
                            out.write_marked(slots.marked("slot")?.unwrap())?;
                            Ok(PrefixComponentRender::Direct)
                        },
                    )
            }));
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/fragment", || async {
                    let budget =
                        RenderBudget::new(Limits::default()).with_extension(flags());
                    let request = RequestContext {
                        budget: Some(budget.clone()),
                        ..RequestContext::default()
                    };
                    let mut attrs = Attributes::new();
                    attrs.insert("data-panel".into(), AttributeValue::Text("1".into()));
                    let mut values = ValueMap::new();
                    values.insert(
                        "attributes".into(),
                        Value::object(AttributeBag::new(attrs)),
                    );

                    // Both render_view_marked_with_request_and_values and
                    // render_view_marked_with_request support View::fragment(...).
                    let marked = render_view_marked_with_request_and_values(
                        &view("page", json!({ "title": "Hi" })).fragment("panel"),
                        &request,
                        values,
                    )
                    .unwrap();
                    assert_eq!(
                        marked.html().as_str(),
                        "<section data-panel=\"1\"><b>Hi</b> H <i>S</i> \n<u>next</u></section>"
                    );
                    let mut resp = MarkedResponse::new(&budget);
                    resp.write_marked(marked).unwrap();
                    let wire =
                        String::from_utf8(resp.into_response().into_response_bytes()).unwrap();
                    assert_eq!(
                        wire,
                        format!(
                            "<section data-panel=\"1\">{OPEN}<b>Hi</b>{CLOSE} H {OPEN}<i>S</i>{CLOSE} \n<u>next</u></section>"
                        )
                    );

                    // Markers-off fragment render stays clean.
                    let clean_req = RequestContext::default();
                    let clean = render_view_marked_with_request(
                        &view("page", json!({ "title": "Hi" })).fragment("panel"),
                        &clean_req,
                    )
                    .unwrap();
                    let clean_budget = RenderBudget::new(Limits::default());
                    let mut clean_resp = MarkedResponse::new(&clean_budget);
                    clean_resp.write_marked(clean).unwrap();
                    assert_eq!(
                        String::from_utf8(clean_resp.into_response().into_response_bytes())
                            .unwrap(),
                        "<section ><b>Hi</b> H <i>S</i> \n<u>next</u></section>"
                    );

                    Html::raw(wire)
                });
            });
        })
        .create();

    app.get("/fragment").await.assert_ok();
}
