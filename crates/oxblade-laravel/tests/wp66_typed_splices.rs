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
    engine::{Limits, RenderBudget, RequestContext},
    error::{Error, ErrorKind},
    extend::{MarkedResponse, PrefixComponentRender, StructuralInstrumentation, StructuralRender},
    region::{RegionState, Registration},
};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider, RecordedView, RenderedView,
    render_region_marked_with_request, render_region_response_with_request,
    render_region_with_request, render_view_marked_with_request, render_view_with_request,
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
