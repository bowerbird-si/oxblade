#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use laravel::{
    Application,
    http::{Middleware, Next, Request, Response},
    testing::MakesHttpRequests,
    view::view,
};
use oxblade::{
    engine::{Limits, Options},
    region::{RegionSelection, Registration},
    value::Value,
};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider, CaptureRenderRecipe, RecordedView, RenderedView,
};
use serde_json::json;

fn write(root: &Path, file: &str, body: &str) {
    let path = root.join("resources/views").join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

type Selections = Arc<Mutex<Vec<Option<RegionSelection>>>>;

fn region_probe(saved: Selections) -> BladeEngine {
    BladeEngine::new()
        .extend(|builder| {
            builder
                .region_view("region")
                .directive_fn("repeat", |_, out, _| {
                    let repeated = oxblade_laravel::render_each("region", json!([1]), "item", None)
                        .map_err(|error| {
                            oxblade::error::Error::new(
                                oxblade::error::ErrorKind::Render,
                                error.to_string(),
                                None,
                            )
                        })?;
                    out.raw(repeated.as_str())
                })
                .unwrap()
        })
        .region_fn(
            "probe",
            "endprobe",
            Registration::new("probe.selection", "1"),
            move |region| {
                saved.lock().unwrap().push(region.selection().cloned());
                region.out().raw("x")
            },
        )
}

struct Wrapper(BladeEngine);

impl laravel::view::Engine for Wrapper {
    fn render(
        &self,
        template: &laravel::view::Template<'_>,
    ) -> laravel::Result<laravel::view::Html> {
        self.0.render(template)
    }
}

#[derive(Clone, Copy)]
struct RegionReplay;

impl Middleware for RegionReplay {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let marker = CaptureRenderRecipe::install(&mut request)?;
        let mut response = next.run(request).await;
        let recipe = marker.take(&mut response).await?.unwrap();
        recipe.with_request_context(|facts| {
            assert!(
                matches!(recipe.render(&facts)?, RenderedView::Html(html) if html.as_str() == "xx")
            );
            Ok::<_, laravel::Error>(())
        })??;
        Ok(response)
    }
}

fn report_selections(name: &str, selections: &[Option<RegionSelection>]) {
    assert_eq!(selections.len(), 2);
    let presence: Vec<_> = selections.iter().map(Option::is_some).collect();
    let hashes: Vec<_> = selections
        .iter()
        .flatten()
        .map(|selection| {
            let mut hasher = DefaultHasher::new();
            selection.hash(&mut hasher);
            hasher.finish()
        })
        .collect();
    println!(
        "DIFF: {name} selectors {presence:?}, equal: {}, hashes: {hashes:?}, debug: {selections:?}",
        selections[0] == selections[1],
    );
}

#[tokio::test]
async fn region_selections_match_the_released_adapter() {
    use laravel::mail::{self, Message};
    use laravel::view::Html;
    use oxblade::engine::RequestContext;
    use oxblade_laravel::{render_each, render_view_with_request};

    // Both versions must load the same path, since it is part of the revision.
    let temp = tempfile::tempdir().unwrap();
    let root = std::env::var_os("OXBLADE_DIFF_REGION_FIXTURE")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().to_owned());
    let template = "@probe()@endprobe\n@probe()@endprobe";
    write(&root, "region.blade.html", template);
    write(&root, "uncatalogued.blade.html", template);
    write(&root, "links.blade.html", "{{ p.links('region') }}");
    write(&root, "each.blade.html", "@repeat()");

    let saved = Arc::new(Mutex::new(Vec::new()));
    let app = Application::configure()
        .for_testing(&root)
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                region_probe(saved.clone())
            }));
        })
        .with_middleware(|global, _| {
            global.append(RegionReplay);
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/recorded", |request: Request| async move {
                    RecordedView::new(view("region", ()), &request)
                });
            });
        })
        .create();
    let take = || std::mem::take(&mut *saved.lock().unwrap());
    let (page, detached) = app.scope(async || {
        assert_eq!(view("region", ()).render().unwrap().as_str(), "xx");
        let page = take();
        report_selections("page", &page);
        assert!(page.iter().all(Option::is_some));
        assert_ne!(page[0], page[1]);


        assert_eq!(view("uncatalogued", ()).render().unwrap().as_str(), "xx");
        let uncatalogued = take();
        report_selections("uncatalogued", &uncatalogued);
        assert_eq!(uncatalogued, [None, None]);

        for (name, message) in [
            ("HTML mail", Message::new().html(view("region", ()))),
            ("text mail", Message::new().text(view("region", ()))),
        ] {
            mail::render(message).unwrap();
            let selections = take();
            report_selections(name, &selections);
            assert_eq!(selections, page);
        }

        assert_eq!(render_each("region", json!([1]), "item", None).unwrap().as_str(), "xx");
        let repeated = take();
        report_selections("render_each", &repeated);
        assert_eq!(repeated, page);

        let wire = json!({
            "path": "https://example.test/places", "first_page_url": "https://example.test/places?page=1",
            "prev_page_url": null, "next_page_url": "https://example.test/places?page=2",
            "current_page": 1, "per_page": 2, "last_page": 4, "total": 8,
            "from": 1, "to": 2, "data": [1, 2]
        });
        assert_eq!(view("links", json!({"p": wire})).render().unwrap().as_str(), "xx");
        let links = take();
        report_selections("pagination", &links);
        assert_eq!(links, page);

        for (case, target) in [
            ("explicit view", view("region", ())),
            ("explicit pagination", view("links", json!({"p": wire}))),
            ("explicit render_each", view("each", ())),
            ("explicit markup operation", view("region", ())
                .with_html("__oxblade_view_operation", Html::raw(r#""Sections""#))),
        ] {
            render_view_with_request(&target, &RequestContext::default()).unwrap();
            let selections = take();
            report_selections(case, &selections);
            assert_eq!(selections, page);
        }
        let compile_only = view("region", ()).with_html("__oxblade_compile_only", Html::raw(""));
        render_view_with_request(&compile_only, &RequestContext::default()).unwrap();
        assert!(take().is_empty());
        println!("DIFF: explicit compile-only markup does not call regions");
        (page, view("region", ()))
    }).await;

    app.get("/recorded").await.assert_ok();
    let pair = take();
    assert_eq!(pair.len(), 4);
    for (name, selections) in [("RecordedView", &pair[..2]), ("replay", &pair[2..])] {
        report_selections(name, selections);
        assert_eq!(selections, page);
    }

    let wrapped = Application::configure()
        .for_testing(&root)
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                Wrapper(region_probe(saved.clone()))
            }));
        })
        .create();
    wrapped
        .scope(async || {
            render_view_with_request(&view("region", ()), &RequestContext::default()).unwrap();
            let selections = take();
            report_selections("explicit wrapper", &selections);
            assert_eq!(selections, page);
        })
        .await;

    let error = render_view_with_request(&detached, &RequestContext::default()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("requires a Laravel application context")
    );
    assert!(take().is_empty());
    println!("DIFF: explicit without context rejects before calling regions");
}

#[derive(Clone, Copy)]
struct ReplayProbe;

impl Middleware for ReplayProbe {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let marker = CaptureRenderRecipe::install(&mut request)?;
        let mut response = next.run(request).await;
        let recipe = marker.take(&mut response).await?.unwrap();
        recipe.with_request_context(|facts| {
            assert!(facts.budget.is_none());
            let mut actual = String::new();
            for _ in 0..2 {
                let RenderedView::Html(html) = recipe.render(&facts)? else {
                    unreachable!();
                };
                actual.push_str(html.as_str());
            }
            assert_eq!(actual, "xx");
            println!("DIFF: replay twice {actual:?}");
            Ok::<_, laravel::Error>(())
        })??;
        Ok(response)
    }
}

#[tokio::test]
async fn non_region_outputs_match_the_released_adapter() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "replay.blade.html", "x");
    let replay = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().options(Options {
                    limits: Limits {
                        output: 1,
                        ..Limits::default()
                    },
                    ..Options::default()
                })
            }));
        })
        .with_middleware(|global, _| {
            global.append(ReplayProbe);
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/replay", |request: Request| async move {
                    laravel::view::share("features", json!({"invoice": true}));
                    RecordedView::new(view("replay", ()), &request)
                });
            });
        })
        .create();
    replay.get("/replay").await.assert_ok();

    write(
        root.path(),
        "global.blade.html",
        "@can('create'){{ 'yes' }}@endcan|@can('create', ''){{ 'yes' }}@endcan",
    );
    write(
        root.path(),
        "global-error.blade.html",
        "@can('missing'){{ 'no' }}@endcan",
    );
    write(
        root.path(),
        "marker.blade.html",
        "{{ __oxblade_markdown_mail }}",
    );
    write(root.path(), "mail.blade.html", "{{ '<fixture>' }}");
    write(root.path(), "outer.blade.html", "@include('partial')");
    write(root.path(), "partial.blade.html", "one");
    write(
        root.path(),
        "pagination.blade.html",
        "{{ p.links('links') }}",
    );
    write(
        root.path(),
        "links.blade.html",
        "{{ paginator.current_page() }}:{{ elements.len() }}:{{ paginator.next_page_url() }}",
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| config.app.debug = false)
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| builder.plain_text(false))
            }));
        })
        .create();
    app.scope(async || {
        let global = view("global", json!({"abilities": {"create": {"": true}}})).render().unwrap();
        assert_eq!(global.as_str(), "yes|yes");
        println!("DIFF: legacy global {:?}", global.as_str());
        let error = view("global-error", ()).render().unwrap_err().to_string();
        assert!(error.contains("ability was not checked for the supplied route key"));
        // Only the fixture's temporary directory varies between the two runs.
        let error = error.replace(root.path().to_str().unwrap(), "<fixture>");
        println!("DIFF: unchecked ability error {error:?}");

        let marker = view("marker", json!({"__oxblade_markdown_mail": "view data"})).render().unwrap();
        assert_eq!(marker.as_str(), "view data");
        println!("DIFF: marker-shaped view data {:?}", marker.as_str());

        #[cfg(feature = "mail")]
        {
            use laravel::mail::{self, Message};
            use oxblade_laravel::markdown_mail;

        let plain = mail::render(Message::new().text(view("mail", ()))).unwrap();
        assert_eq!(plain.text(), Some("&lt;fixture&gt;"));
        println!("DIFF: plain mail {:?}", plain.text());
        let markdown = mail::render(markdown_mail(Message::new(), view("mail", ()))).unwrap();
        println!("DIFF: markdown mail {:?} {:?}", markdown.html(), markdown.text());
        }

        assert_eq!(view("outer", ()).render().unwrap().as_str(), "one");
        write(root.path(), "partial.blade.html", "two");
        let cached = view("partial", ()).render().unwrap();
        assert_eq!(cached.as_str(), "one");
        println!("DIFF: cached root {:?}", cached.as_str());

        let wire = json!({
            "path": "https://example.test/places", "first_page_url": "https://example.test/places?page=1",
            "prev_page_url": null, "next_page_url": "https://example.test/places?page=2",
            "current_page": 1, "per_page": 2, "last_page": 4, "total": 8,
            "from": 1, "to": 2, "data": [1, 2]
        });
        let pagination = view("pagination", json!({"p": wire})).render().unwrap();
        println!("DIFF: pagination {:?}", pagination.as_str());
    }).await;
}

#[tokio::test]
async fn unused_region_registration_keeps_ordinary_request_maps_unchanged() {
    const APP_KEY: &str = "\0oxblade:context-attachments";
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "ordinary.blade.html", "@request_maps()");
    for registered in [false, true] {
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(move |providers| {
                providers.add(BladeServiceProvider::new(move |_| {
                    let engine = BladeEngine::new().extend(|builder| {
                        builder
                            .directive_fn("request_maps", |_, out, cx| {
                                let request = cx.request();
                                out.raw(&format!(
                                    "{}|{}",
                                    request.old_input.len(),
                                    request
                                        .context
                                        .get(APP_KEY)
                                        .and_then(Value::as_str)
                                        .unwrap_or("<missing>"),
                                ))
                            })
                            .unwrap()
                    });
                    if registered {
                        engine.region_fn(
                            "unused",
                            "endunused",
                            Registration::new("probe.unused", "1"),
                            |_| Ok(()),
                        )
                    } else {
                        engine
                    }
                }));
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.post("/post", |request: Request| async move {
                        laravel::context::add(APP_KEY, "application value");
                        view("ordinary", ()).with_input(&request)
                    });
                });
            })
            .create();
        let response = app.post("/post").form(json!({"name": "Jane"})).await;
        let output = response.assert_ok().text();
        let (old_input, context) = output.split_once('|').unwrap();
        println!("DIFF: ordinary old_input entries (region {registered}) {old_input}");
        println!("DIFF: ordinary app context (region {registered}) {context:?}");
        assert_eq!((old_input, context), ("0", "application value"));
    }
}

#[cfg(feature = "mail")]
#[tokio::test]
async fn markdown_mail_html_wrapper_sees_only_application_markup() {
    use laravel::{
        mail::{self, Message},
        view::{Engine, Html, Template, TemplateError},
    };
    use oxblade_laravel::markdown_mail;

    struct MarkupCheckingEngine(BladeEngine);

    impl Engine for MarkupCheckingEngine {
        fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
            // The released text path already carries its own format marker.
            // Check HTML at the registered wrapper, before Blade gets a chance
            // to remove any private fields.
            if !template.is_plain_text()
                && !matches!(template.data_layers().markup, [(key, _)] if key == "greeting")
            {
                return Err(TemplateError::new(
                    "HTML wrapper expected only greeting markup",
                    template.path(),
                )
                .into());
            }
            self.0.render(template)
        }
    }

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "letter.blade.html", "{{ greeting }}");
    let app = Application::configure()
        .for_testing(root.path())
        .with_views(|views, _| {
            views.engine("blade.html", MarkupCheckingEngine(BladeEngine::new()));
        })
        .create();
    app.scope(async || {
        let letter = view("letter", ()).with_html("greeting", Html::raw("hi"));
        let bare = mail::render(Message::new().html(letter.clone())).unwrap();
        assert_eq!(bare.html(), Some("hi"));
        println!("DIFF: wrapped bare HTML {:?}", bare.html());
        let email = mail::render(markdown_mail(Message::new(), letter)).unwrap();
        assert_eq!(email.html(), Some("hi"));
        println!("DIFF: wrapped markdown HTML {:?}", email.html());
    })
    .await;
}

#[tokio::test]
async fn trusted_fallback_keeps_the_legacy_adapter_output_ceiling() {
    use laravel::view::Html;
    use oxblade_laravel::{EachFallback, render_each};

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "row.blade.html", "{{ item }}");
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder.options(Options {
                        limits: Limits {
                            output: 3,
                            ..Limits::default()
                        },
                        ..Options::default()
                    })
                })
            }));
        })
        .create();
    app.scope(async || {
        let html = render_each(
            "row",
            json!([]),
            "item",
            Some(EachFallback::Html(Html::raw("12345"))),
        )
        .unwrap();
        assert_eq!(html.as_str(), "12345");
        let error = render_each("row", json!(["12345"]), "item", None).unwrap_err();
        assert!(
            error.to_string().contains("output limit exceeded"),
            "{error}"
        );
        println!(
            "DIFF: repeated HTML fallback {:?}; ordinary row rejected at extension ceiling",
            html.as_str()
        );
    })
    .await;
}

#[cfg(feature = "mail")]
#[tokio::test]
async fn ordinary_mail_keeps_legacy_output_with_extension_ceiling() {
    use laravel::view::Html;

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "message.blade.html", "<x-mail::layout />");
    write(
        root.path(),
        "vendor/mail/html/layout.blade.html",
        &"<p>x</p>".repeat(32),
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder.options(Options {
                        limits: Limits {
                            output: 1_000,
                            ..Limits::default()
                        },
                        ..Options::default()
                    })
                })
            }));
        })
        .create();
    app.scope(async || {
        let family = "test".repeat(50);
        let css = format!("p {{ font-family: {family}; }}");
        let html = view("message", ())
            .with_html("__oxblade_mail_theme", Html::raw(css))
            .render()
            .unwrap();
        let paragraph = format!("<p style=\"font-family: {family};\">x</p>");
        let expected = format!(
            "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.0 Transitional//EN\" \"http://www.w3.org/TR/REC-html40/loose.dtd\">\n<html><body>\n{}\n</body></html>",
            [paragraph.as_str(); 32].join("\n"),
        );
        assert_eq!(html.as_str().len(), 7_558);
        assert_eq!(html.as_str(), expected);
        println!("DIFF: ordinary mail with extension ceiling {:?}", html.as_str());
    }).await;
}
