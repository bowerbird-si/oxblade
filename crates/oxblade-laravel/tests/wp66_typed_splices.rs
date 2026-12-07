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
                        let tight = RequestContext {
                            budget: Some(
                                RenderBudget::new(Limits {
                                    expansion: 4,
                                    ..Limits::default()
                                })
                                .with_extension(flags()),
                            ),
                            ..RequestContext::default()
                        };
                        assert!(
                            render_view_marked_with_request_and_values(
                                &view("host", ()),
                                &tight,
                                big_values.clone(),
                            )
                            .is_err()
                        );
                        assert!(
                            render_region_response_with_request_and_values(
                                &selection,
                                &RegionState::default(),
                                &tight,
                                big_values,
                            )
                            .is_err()
                        );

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
