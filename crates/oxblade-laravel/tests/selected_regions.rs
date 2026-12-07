#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    error::Error as _,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use laravel::{
    Application,
    config::{Config, Env},
    foundation::ServiceProvider,
    view::{Html, TemplateError, view},
};
use oxblade::{
    engine::{Limits, Options, RenderBudget, RenderState, RequestContext, SharedBudget},
    error::{Error, ErrorKind},
    region::{Region, RegionMode, RegionSelection, RegionState, Registration},
    value::{Value, ValueMap},
};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider, RenderedView, register_blade_extensions,
    render_region_with_request, render_view_with_request,
};
use serde_json::json;

type Saved = Arc<Mutex<Option<RegionSelection>>>;

fn write(root: &Path, file: &str, body: &str) -> PathBuf {
    let path = root.join("resources/views").join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, body).unwrap();
    path
}

fn html(text: &str) -> RenderedView {
    RenderedView::Html(Html::raw(text))
}

fn mount(view: &laravel::view::View) -> RenderedView {
    render_view_with_request(view, &RequestContext::default()).unwrap()
}

fn blade_error(error: &laravel::Error) -> &Error {
    error
        .downcast_ref::<TemplateError>()
        .unwrap()
        .source()
        .unwrap()
        .downcast_ref::<Error>()
        .unwrap()
}

fn take_unbound(saved: &Saved) -> RegionSelection {
    let selection = saved.lock().unwrap().take().unwrap();
    let error = render_region_with_request(
        &selection,
        &RegionState::default(),
        &RequestContext::default(),
    )
    .unwrap_err();
    let error = blade_error(&error);
    assert_eq!(error.kind, ErrorKind::Load);
    assert_eq!(error.message, "missing or stale region selection");
    selection
}

fn entry(
    engine: BladeEngine,
    saved: Saved,
    key: &'static str,
    version: &'static str,
    render: impl for<'r, 'a> Fn(&mut Region<'r, 'a>) -> oxblade::error::Result<()>
    + Send
    + Sync
    + 'static,
) -> BladeEngine {
    engine
        .extend(move |builder| builder.region_view(key))
        .region_fn(
            "piece",
            "endpiece",
            Registration::new("test.piece", version),
            move |region| {
                if region.mode() == RegionMode::Inline {
                    *saved.lock().unwrap() = region.bound_selection().cloned();
                }
                render(region)
            },
        )
}

fn render_update(
    saved: &Saved,
    request: &RequestContext<'_>,
    out: &mut oxblade::extend::DirectiveOutput<'_>,
) -> oxblade::error::Result<()> {
    let selection = saved.lock().unwrap().clone().unwrap();
    let rendered = render_region_with_request(&selection, &RegionState::default(), request)
        .map_err(|error| Error::new(ErrorKind::Render, error.to_string(), None))?;
    match rendered {
        RenderedView::Html(html) => out.raw(html.as_str()),
        RenderedView::PlainText(text) => out.escaped(&text),
    }
}

fn render_body(region: &mut Region<'_, '_>) -> oxblade::error::Result<()> {
    let body = region.render_body_plain(ValueMap::new())?;
    region.out().write_body(body)
}

struct Package;

impl ServiceProvider for Package {
    fn config(&self, config: &mut Config, _: &Env) {
        register_blade_extensions(config, |builder, _| {
            builder.helper("from_package", Arc::new(|_| Ok(Value::string("package"))))
        });
    }
}

#[tokio::test]
async fn resolves_namespaced_include_without_running_either_surrounding_view() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        "{{ probe() }}@include('pieces::panel')",
    );
    write(
        root.path(),
        "pieces/panel.blade.html",
        concat!(
            "{{ probe() }}@piece()",
            "{{ from_package() }}:{{ from_app() }}:{{ config('app.name') }}:{{ received }}:",
            "@env('update'){{ session('phase') }}:{{ context('note') }}:{{ old('field') }}:@endenv{{ '' }}",
            "@auth{{ auth_user.name }}:@endauth{{ '' }}@can('polish')allowed:@endcan",
            "{{ csrf_token() }}@endpiece",
        ),
    );
    let saved = Saved::default();
    let probe = Arc::new(AtomicUsize::new(0));
    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| config.app.name = "Fixture".into())
        .with_providers(|providers| {
            providers.add(Package);
            let saved = saved.clone();
            let probe = probe.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                let probe = probe.clone();
                entry(
                    BladeEngine::new()
                        .namespace("pieces", "resources/views/pieces")
                        .helper(
                            "probe",
                            Arc::new(move |_| {
                                probe.fetch_add(1, Ordering::Relaxed);
                                Ok(Value::string(""))
                            }),
                        )
                        .extend(|builder| {
                            builder.helper("from_app", Arc::new(|_| Ok(Value::string("app"))))
                        }),
                    saved.clone(),
                    "pieces::panel",
                    "1",
                    |region| {
                        if region.mode() == RegionMode::Inline {
                            return Ok(());
                        }
                        assert!(region.eval_caller_args().is_err());
                        let data = ValueMap::from([(
                            "received".into(),
                            Value::Int(*region.state().get::<i64>().unwrap()),
                        )]);
                        let body = region.render_body_plain(data)?;
                        region.out().write_body(body)
                    },
                )
            }));
        })
        .create();

    app.scope(async || {
        let _ = mount(&view("page", ()));
        assert_eq!(probe.load(Ordering::Relaxed), 2);
        let selection = saved.lock().unwrap().clone().unwrap();
        // These values are borrowed from the update, not converted to JSON to
        // cross the Laravel handoff or read from the mount's view data.
        let user = json!({"name": "reader"});
        let note = String::from("<update>");
        let request = RequestContext {
            environment: "update".into(),
            session: ValueMap::from([
                ("phase".into(), Value::string("later")),
                ("_token".into(), Value::string("csrf")),
            ]),
            old_input: ValueMap::from([("field".into(), Value::string("typed"))]),
            context: ValueMap::from([("note".into(), Value::string(note.as_str()))]),
            user: Some(Value::Json(&user)),
            abilities: [("polish".into(), true)].into_iter().collect(),
            ..Default::default()
        };
        assert_eq!(
            render_region_with_request(&selection, &RegionState::new(7_i64), &request).unwrap(),
            html("package:app:Fixture:7:later:&lt;update&gt;:typed:reader:allowed:csrf"),
        );
        assert_eq!(probe.load(Ordering::Relaxed), 2);
    })
    .await;
}

#[tokio::test]
async fn resolves_a_region_inside_an_aliased_component() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "<main><x-card /></main>");
    write(
        root.path(),
        "components/card.blade.html",
        "<article>@piece()<b>inside</b>@endpiece</article>",
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(
                    BladeEngine::new()
                        .extend(|builder| builder.alias_component("components.card", "card")),
                    saved.clone(),
                    "components.card",
                    "1",
                    render_body,
                )
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(
            mount(&view("page", ())),
            html("<main><article><b>inside</b></article></main>"),
        );
        let selection = saved.lock().unwrap().clone().unwrap();
        assert_eq!(
            render_region_with_request(
                &selection,
                &RegionState::default(),
                &RequestContext::default()
            )
            .unwrap(),
            html("<b>inside</b>"),
        );
    })
    .await;
}

#[tokio::test]
async fn stale_missing_and_foreign_application_selections_charge_before_rejection() {
    let root = tempfile::tempdir().unwrap();
    let path = write(
        root.path(),
        "page.blade.html",
        "@piece(){{ 'old' }}@endpiece",
    );
    let saved = Saved::default();
    let app = |callback: fn(&mut Region<'_, '_>) -> oxblade::error::Result<()>| {
        Application::configure()
            .for_testing(root.path())
            .with_config(|config, _| config.app.debug = false)
            .with_providers(|providers| {
                let saved = saved.clone();
                providers.add(BladeServiceProvider::new(move |_| {
                    entry(BladeEngine::new(), saved.clone(), "page", "1", callback)
                }));
            })
            .create()
    };
    let original = app(render_body);
    let selection = original
        .scope(async || {
            assert_eq!(mount(&view("page", ())), html("old"));
            saved.lock().unwrap().clone().unwrap()
        })
        .await;
    let selected = || {
        render_region_with_request(
            &selection,
            &RegionState::default(),
            &RequestContext::default(),
        )
    };
    app(|region| {
        assert_eq!(region.mode(), RegionMode::Inline);
        region.out().raw("other engine")
    })
    .scope(async || {
        assert_eq!(mount(&view("page", ())), html("other engine"));
        let budget = RenderBudget::new(Limits {
            expansion: 1,
            ..Limits::default()
        });
        let request = RequestContext {
            budget: Some(budget.clone()),
            ..Default::default()
        };
        let update = || render_region_with_request(&selection, &RegionState::default(), &request);
        let error = update().unwrap_err();
        assert_eq!(blade_error(&error).kind, ErrorKind::Load);
        assert_eq!(budget.remaining_expansion(), 0);
        let exhausted = update().unwrap_err();
        assert_eq!(blade_error(&exhausted).kind, ErrorKind::Limit);
    })
    .await;
    original
        .scope(async || {
            assert_eq!(selected().unwrap(), html("old"));
            fs::write(&path, "@piece(){{ 'new' }}@endpiece").unwrap();
            let stale = selected().unwrap_err();
            assert_eq!(blade_error(&stale).kind, ErrorKind::Load);
            fs::remove_file(path).unwrap();
            let missing = selected().unwrap_err();
            assert_eq!(blade_error(&missing).kind, ErrorKind::Load);
            assert_eq!(blade_error(&missing).message, "view not found");
        })
        .await;
}

#[tokio::test]
async fn charges_shared_allowance_and_respects_attached_render_state() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        "@piece()@pushOnce('scripts','key'){{ 'x' }}@endpushOnce\n@endpiece",
    );
    write(
        root.path(),
        "consume.blade.html",
        "@stack('scripts','empty')",
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body)
            }));
        })
        .create();
    app.scope(async || {
        let _ = mount(&view("page", ()));
        let selection = saved.lock().unwrap().clone().unwrap();
        let state = RegionState::default();
        let shared = SharedBudget::new(Limits {
            expansion: 6,
            ..Limits::default()
        });
        let store = RenderState::new();
        let request = || RequestContext {
            budget: Some(RenderBudget::from_shared(&shared).with_render_state(store.clone())),
            ..Default::default()
        };
        // Both invocations charge entry and body. The first also claims the
        // once key and creates the stack. A third local root has no allowance.
        for _ in 0..2 {
            assert_eq!(
                render_region_with_request(&selection, &state, &request()).unwrap(),
                html("")
            );
        }
        let error = render_region_with_request(&selection, &state, &request()).unwrap_err();
        assert_eq!(blade_error(&error).kind, ErrorKind::Limit);

        // A separate budget can read the same attachments without replenishing
        // the aggregate allowance used above.
        let consume = view("consume", ());
        let read = RequestContext {
            budget: Some(RenderBudget::new(Limits::default()).with_render_state(store)),
            ..Default::default()
        };
        assert_eq!(
            render_view_with_request(&consume, &read).unwrap(),
            html("x")
        );
        assert_eq!(view("consume", ()).render().unwrap().as_str(), "empty");
    })
    .await;
}

#[tokio::test]
async fn forwards_the_implicit_local_budget_and_applies_both_ceilings() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()@endpiece");
    write(root.path(), "child.blade.html", "X");
    let saved = Saved::default();
    // The callback spends one byte, then tries a nested render using the very
    // same allowance. One byte is available regardless of which ceiling is tighter.
    for (engine, extension) in [(2, 1), (1, 2)] {
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                let saved = saved.clone();
                providers.add(BladeServiceProvider::new(move |_| {
                    let options = |output| Options {
                        limits: Limits {
                            output,
                            ..Limits::default()
                        },
                        ..Options::default()
                    };
                    entry(
                        BladeEngine::new()
                            .options(options(engine))
                            .extend(move |builder| builder.options(options(extension))),
                        saved.clone(),
                        "page",
                        "1",
                        |region| {
                            if region.mode() == RegionMode::Inline {
                                return Ok(());
                            }
                            region.out().raw("Y")?;
                            let error =
                                render_view_with_request(&view("child", ()), region.request())
                                    .unwrap_err();
                            Err(blade_error(&error).clone())
                        },
                    )
                }));
            })
            .create();
        app.scope(async || {
            let _ = mount(&view("page", ()));
            let selection = saved.lock().unwrap().clone().unwrap();
            for budget in [None, Some(RenderBudget::new(Limits::default()))] {
                let request = RequestContext {
                    budget,
                    ..Default::default()
                };
                let error =
                    render_region_with_request(&selection, &RegionState::default(), &request)
                        .unwrap_err();
                assert_eq!(blade_error(&error).kind, ErrorKind::Limit);
                if let Some(budget) = request.budget {
                    assert_eq!(budget.remaining_output(), Limits::default().output - 1);
                }
            }
        })
        .await;
    }
}

#[tokio::test]
async fn mail_and_plain_views_keep_unbound_selections_but_only_responses_bind_them() {
    use laravel::mail::{self, Message};

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()@endpiece");
    let saved = Saved::default();
    let legacy = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            let capture = legacy.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                let capture = capture.clone();
                entry(
                    BladeEngine::new().extend(|builder| builder.bind_region_selections()),
                    saved.clone(),
                    "page",
                    "1",
                    move |region| {
                        *capture.lock().unwrap() = region.selection().cloned();
                        if region.mode() == RegionMode::Standalone {
                            assert!(region.bound_selection().is_some());
                            assert!(!region.selection().unwrap().is_plain_text());
                        }
                        region.out().raw("portable")
                    },
                )
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(view("page", ()).render().unwrap().as_str(), "portable");
        let ordinary = take_unbound(&legacy);
        assert!(saved.lock().unwrap().is_none());
        for message in [
            Message::new().text(view("page", ())),
            Message::new().html(view("page", ())),
            #[cfg(feature = "mail")]
            oxblade_laravel::markdown_mail(Message::new(), view("page", ())),
        ] {
            mail::render(message).unwrap();
            assert_eq!(take_unbound(&legacy), ordinary);
            assert!(saved.lock().unwrap().is_none());
        }

        assert_eq!(mount(&view("page", ())), html("portable"));
        assert_eq!(take_unbound(&legacy), ordinary);
        let selection = saved.lock().unwrap().take().unwrap();
        assert_ne!(selection, ordinary);
        assert_eq!(
            render_region_with_request(
                &selection,
                &RegionState::default(),
                &RequestContext::default(),
            )
            .unwrap(),
            html("portable"),
        );

        let operation =
            view("page", ()).with_html("__oxblade_view_operation", Html::raw(r#""Sections""#));
        mount(&operation);
        assert_eq!(take_unbound(&legacy), ordinary);
        assert!(saved.lock().unwrap().is_none());

        // An explicit mount must not grant a later plain render or mail permission.
        assert_eq!(view("page", ()).render().unwrap().as_str(), "portable");
        assert_eq!(take_unbound(&legacy), ordinary);
        mail::render(Message::new().html(view("page", ()))).unwrap();
        assert_eq!(take_unbound(&legacy), ordinary);
        assert!(saved.lock().unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn recorded_response_without_capture_can_mint_and_update() {
    use laravel::{http::Request, testing::MakesHttpRequests};
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()<b>ok</b>@endpiece");
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body)
            }));
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/recorded", |request: Request| async move {
                    oxblade_laravel::RecordedView::new(view("page", ()), &request)
                });
            });
        })
        .create();
    app.get("/recorded")
        .await
        .assert_ok()
        .assert_see_html("<b>ok</b>");
    let selection = saved.lock().unwrap().take().unwrap();
    app.scope(async || {
        assert_eq!(
            render_region_with_request(
                &selection,
                &RegionState::default(),
                &RequestContext::default()
            )
            .unwrap(),
            html("<b>ok</b>"),
        );
    })
    .await;
}

#[tokio::test]
async fn repeated_views_and_ordinary_pagination_keep_unbound_selections() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "partial.blade.html",
        "@piece()<b>partial</b>@endpiece",
    );
    write(root.path(), "page.blade.html", "{{ p.links('partial') }}");
    write(root.path(), "each.blade.html", "@repeat()");
    let saved = Saved::default();
    let legacy = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            let capture = legacy.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                let capture = capture.clone();
                entry(
                    BladeEngine::new().extend(|builder| {
                        builder
                            .directive_fn("repeat", |_, out, _| {
                                let rendered = oxblade_laravel::render_each(
                                    "partial",
                                    json!([1]),
                                    "item",
                                    None,
                                )
                                .map_err(|error| {
                                    Error::new(ErrorKind::Render, error.to_string(), None)
                                })?;
                                out.raw(rendered.as_str())
                            })
                            .unwrap()
                    }),
                    saved.clone(),
                    "partial",
                    "1",
                    move |region| {
                        *capture.lock().unwrap() = region.selection().cloned();
                        render_body(region)
                    },
                )
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(
            oxblade_laravel::render_each("partial", json!([1]), "item", None).unwrap().as_str(),
            "<b>partial</b>",
        );
        let repeated = take_unbound(&legacy);

        let wire = json!({
            "path": "https://example.test/places", "first_page_url": "https://example.test/places?page=1",
            "prev_page_url": null, "next_page_url": "https://example.test/places?page=2",
            "current_page": 1, "per_page": 2, "last_page": 4, "total": 8,
            "from": 1, "to": 2, "data": [1, 2]
        });
        let page = view("page", json!({"p": wire}));
        assert_eq!(page.render().unwrap().as_str(), "<b>partial</b>");
        assert_eq!(take_unbound(&legacy), repeated);

        assert_eq!(mount(&page), html("<b>partial</b>"));
        assert_eq!(take_unbound(&legacy), repeated);
        assert!(saved.lock().unwrap().is_none());

        assert_eq!(mount(&view("each", ())), html("<b>partial</b>"));
        assert_eq!(take_unbound(&legacy), repeated);
        assert!(saved.lock().unwrap().is_none());

        assert_eq!(mount(&view("partial", ())), html("<b>partial</b>"));
        assert!(saved.lock().unwrap().is_some());
    }).await;
}

#[tokio::test]
async fn leaves_the_application_namespace_and_view_names_unmodified() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "custom/notice.blade.html",
        "Owned by the application",
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().namespace("oxblade-region", "resources/views/custom")
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(
            view("oxblade-region::notice", ())
                .render()
                .unwrap()
                .as_str(),
            "Owned by the application"
        );
        assert!(!laravel::view::exists(
            "oxblade-region::dispatch.blade.html"
        ));
    })
    .await;
}

struct Reviewer(u32);
impl laravel::auth::Authorizable for Reviewer {}

struct Post(&'static str, u32);
impl laravel::url::RouteParam for Post {
    fn to_route_param(&self) -> String {
        self.0.into()
    }
}

struct PostPolicy;
#[laravel::auth::policy]
impl PostPolicy {
    pub fn edit(user: &Reviewer, post: &Post) -> bool {
        user.0 == post.1
    }
}

#[tokio::test]
async fn selected_region_uses_laravel_guards_and_subject_specific_abilities_and_dotted_old_input() {
    use oxblade_laravel::Abilities;

    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        concat!(
            "@piece()",
            "@auth('admin'){{ 'admin' }}@else{{ 'no admin' }}@endauth|",
            "@guest{{ 'guest' }}@else{{ 'signed in' }}@endguest|",
            "@can('edit', post){{ 'edit' }}@else{{ 'denied' }}@endcan|",
            "{{ old('profile.city', 'none') }}@endpiece",
        ),
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(
                    BladeEngine::new().ability_key("edit", "slug"),
                    saved.clone(),
                    "page",
                    "1",
                    |region| {
                        let body = region.render_body_plain(ValueMap::from([(
                            "post".into(),
                            Value::Map(ValueMap::from([("slug".into(), Value::string("second"))])),
                        )]))?;
                        region.out().write_body(body)
                    },
                )
            }));
        })
        .create();

    let posts = [Post("first", 1), Post("second", 2)];
    for (user, guards, expected) in [
        (
            Reviewer(2),
            json!({"admin": {"id": 2}}),
            "admin|signed in|edit|none",
        ),
        (
            Reviewer(1),
            json!({"web": {"id": 1}}),
            "no admin|signed in|denied|none",
        ),
        (Reviewer(0), json!(null), "no admin|guest|denied|none"),
    ] {
        let abilities = Abilities::for_user(&user)
            .check("edit", PostPolicy::edit, &posts)
            .await
            .unwrap()
            .finish();
        app.scope(async || {
            let mounted = render_view_with_request(
                &view(
                    "page",
                    json!({"auth_user": &guards, "abilities": &abilities}),
                ),
                &RequestContext::default(),
            )
            .unwrap();
            assert_eq!(mounted, html(expected));
            let selection = saved.lock().unwrap().clone().unwrap();
            let profile = json!({"city": "Ghent"});
            let request = RequestContext {
                user: (!guards.is_null()).then_some(Value::Json(&guards)),
                // Even an affirmative global check cannot authorize this subject.
                abilities: [("edit".into(), true)].into_iter().collect(),
                old_input: ValueMap::from([("profile".into(), Value::Json(&profile))]),

                ..Default::default()
            }
            .with_context_attachment(abilities)
            .unwrap();
            assert_eq!(
                render_region_with_request(&selection, &RegionState::default(), &request).unwrap(),
                html(&expected.replace("|none", "|Ghent")),
            );
        })
        .await;
    }
}

#[tokio::test]
async fn custom_engine_wrappers_keep_ordinary_selectors_but_cannot_bind_them() {
    struct Wrapper(BladeEngine);

    impl laravel::view::Engine for Wrapper {
        fn render(&self, template: &laravel::view::Template<'_>) -> laravel::Result<Html> {
            self.0.render(template)
        }
    }

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()@endpiece");
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                Wrapper(entry(
                    BladeEngine::new(),
                    saved.clone(),
                    "page",
                    "1",
                    |region| {
                        assert_eq!(region.mode(), RegionMode::Inline);
                        assert!(region.selection().is_some());
                        assert!(region.bound_selection().is_none());
                        Ok(())
                    },
                ))
            }));
        })
        .create();
    app.scope(async || {
        let _ = view("page", ()).render().unwrap();
        assert!(saved.lock().unwrap().is_none());
        assert_eq!(mount(&view("page", ())), html(""));
        assert!(saved.lock().unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn global_allow_does_not_override_empty_subject_denial() {
    use oxblade_laravel::Abilities;

    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        concat!(
            "@piece()@can('edit'){{ 'global allowed' }}@endcan|",
            "@can('edit', post){{ 'subject allowed' }}@else{{ 'subject denied' }}@endcan",
            "{{ '' }}@endpiece",
        ),
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(
                    BladeEngine::new().ability_key("edit", "slug"),
                    saved.clone(),
                    "page",
                    "1",
                    |region| {
                        if region.mode() == RegionMode::Inline {
                            return Ok(());
                        }
                        let body = region.render_body_plain(ValueMap::from([(
                            "post".into(),
                            Value::Map(ValueMap::from([("slug".into(), Value::string(""))])),
                        )]))?;
                        region.out().write_body(body)
                    },
                )
            }));
        })
        .create();
    let snapshot = Abilities::for_user(&Reviewer(1))
        .check("edit", PostPolicy::edit, &[Post("", 2)])
        .await
        .unwrap()
        .finish();
    app.scope(async || {
        let _ = mount(&view("page", ()));
        let selection = saved.lock().unwrap().clone().unwrap();
        let request = RequestContext {
            abilities: [("edit".into(), true)].into_iter().collect(),

            ..Default::default()
        }
        .with_context_attachment(snapshot)
        .unwrap();
        assert_eq!(
            render_region_with_request(&selection, &RegionState::default(), &request).unwrap(),
            html("global allowed|subject denied"),
        );
    })
    .await;
}

#[derive(Clone, Copy)]
enum ForwardedUpdate {
    Unchanged,
    ExtraBag,
    NoFlash,
}

#[tokio::test]
async fn ordinary_view_callback_forwards_current_feature_facts_to_a_saved_region() {
    let root = tempfile::tempdir().unwrap();
    let feature = "@feature('compact'){{ 'on' }}@else{{ 'off' }}@endfeature";
    write(
        root.path(),
        "region.blade.html",
        &format!("@piece(){feature}{{{{ '' }}}}@endpiece"),
    );
    write(
        root.path(),
        "page.blade.html",
        &format!("{feature}|@update()"),
    );

    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let updates = saved.clone();
                entry(
                    BladeEngine::new().extend(move |builder| {
                        let updates = updates.clone();
                        builder
                            .directive_fn("update", move |_, out, cx| {
                                render_update(&updates, cx.request(), out)
                            })
                            .unwrap()
                    }),
                    saved.clone(),
                    "region",
                    "1",
                    render_body,
                )
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(mount(&view("region", ())), html("off"));
        let page = view("page", json!({"features": {"compact": true}}));
        assert_eq!(mount(&page), html("on|on"));
        assert_eq!(page.render().unwrap().as_str(), "on|on");
    })
    .await;
}

#[tokio::test]
async fn forwarded_request_matches_inline_feature_route_alias_and_old_input_facts() {
    check_forwarded_update(ForwardedUpdate::Unchanged).await;
}

#[tokio::test]
async fn unrelated_error_bag_leaves_both_default_bags_distinct() {
    check_forwarded_update(ForwardedUpdate::ExtraBag).await;
}

#[tokio::test]
async fn removing_forwarded_session_flash_removes_saved_old_input() {
    check_forwarded_update(ForwardedUpdate::NoFlash).await;
}

async fn check_forwarded_update(update: ForwardedUpdate) {
    use laravel::{http::Request, testing::MakesHttpRequests};
    use oxblade_laravel::{Abilities, RouteAliases, share_route_alias};

    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        concat!(
            "@piece()@feature('invoice'){{ 'invoice' }}@endfeature|",
            "{{ route('invoice.show', [], false) }}|{{ route_is('invoice.*') }}|",
            "{{ old('profile.city') }}|{{ old('profile.postal', 'none') }}|",
            "@can('edit', 'fixture'){{ 'allowed' }}@else{{ 'denied' }}@endcan|",
            "{{ error('name') }}|{{ error('name','default') }}@endpiece",
            "<hr>@update()",
        ),
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let mut routes = RouteAliases::new();
                routes.insert(
                    "invoice.show",
                    |_| Ok("http://localhost/invoice/123".into()),
                );
                let updates = saved.clone();
                entry(
                    BladeEngine::new().routes(routes).extend(move |builder| {
                        let updates = updates.clone();
                        builder
                            .directive_fn("update", move |_, out, cx| {
                                let mut facts = cx.request().clone();
                                match update {
                                    ForwardedUpdate::Unchanged => {}
                                    ForwardedUpdate::ExtraBag => {
                                        facts.errors.insert(
                                            "unrelated".into(),
                                            Value::Map(ValueMap::new()),
                                        );
                                    }
                                    ForwardedUpdate::NoFlash => {
                                        assert!(facts.session.shift_remove("_old_input").is_some());
                                    }
                                }
                                render_update(&updates, &facts, out)
                            })
                            .unwrap()
                    }),
                    saved.clone(),
                    "page",
                    "1",
                    render_body,
                )
            }));
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.post("/preview", |request: Request| async move {
                    laravel::view::share("features", json!({"invoice": true}));
                    laravel::context::add("features", json!({"invoice": false}));
                    share_route_alias("invoice.preview");
                    request
                        .session()?
                        .flash("_old_input", json!({"profile": {"postal": "9000"}}));
                    let inherited = Abilities::for_user(&Reviewer(1))
                        .check("edit", PostPolicy::edit, &[Post("fixture", 2)])
                        .await?
                        .finish();
                    let budget = RenderBudget::new(Limits::default()).with_extension(inherited);
                    let request_context = RequestContext {
                        budget: Some(budget),
                        ..Default::default()
                    };
                    let RenderedView::Html(html) = render_view_with_request(
                        &view(
                            "page",
                            json!({
                                "abilities": {"edit": {"fixture": true}},
                                "errors": {"name": ["first"]},
                                "form_errors": {"default": {"name": ["second"]}},
                            }),
                        )
                        .with_input(&request),
                        &request_context,
                    )?
                    else {
                        unreachable!()
                    };
                    Ok::<_, laravel::Error>(html)
                });
            });
        })
        .create();
    let inline = "invoice|/invoice/123|true|Ghent|9000|allowed|first|second";
    let selected = match update {
        ForwardedUpdate::NoFlash => inline.replace("|9000|", "|none|"),
        _ => inline.to_owned(),
    };
    app.post("/preview")
        .form(json!({"profile.city": "Ghent"}))
        .await
        .assert_ok()
        .assert_see_html(&format!("{inline}<hr>{selected}"));
}

#[tokio::test]
async fn booting_a_clone_of_application_config_preserves_the_original_mount() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()<b>ok</b>@endpiece");
    let saved = Saved::default();
    let app_a = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body)
            }));
        })
        .create();
    let selection = app_a
        .scope(async || {
            let _ = mount(&view("page", ()));
            saved.lock().unwrap().clone().unwrap()
        })
        .await;
    let config = app_a.config().clone();
    let app_b = Application::configure()
        .for_testing(root.path())
        .with_config(move |target, _| *target = config)
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body)
            }));
        })
        .create();
    app_b
        .scope(async || {
            let _ = mount(&view("page", ()));
            let error = render_region_with_request(
                &selection,
                &RegionState::default(),
                &RequestContext::default(),
            )
            .unwrap_err();
            assert_eq!(blade_error(&error).kind, ErrorKind::Load);
        })
        .await;
    app_a
        .scope(async || {
            assert_eq!(
                render_region_with_request(
                    &selection,
                    &RegionState::default(),
                    &RequestContext::default()
                )
                .unwrap(),
                html("<b>ok</b>"),
            );
        })
        .await;
}

#[tokio::test]
async fn selected_preparation_failure_still_spends_the_entry_unit() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()@endpiece");
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body)
            }));
        })
        .create();
    app.scope(async || {
        let _ = mount(&view("page", ()));
        let selection = saved.lock().unwrap().clone().unwrap();
        let budget = RenderBudget::new(Limits {
            expansion: 1,
            ..Limits::default()
        });
        let request = RequestContext {
            budget: Some(budget.clone()),
            old_input: ValueMap::from([("bad".into(), Value::Float(f64::NAN))]),
            ..Default::default()
        };
        assert!(render_region_with_request(&selection, &RegionState::default(), &request).is_err());
        assert_eq!(budget.remaining_expansion(), 0);
    })
    .await;
}

#[tokio::test]
async fn selected_request_copy_and_fact_conversion_spend_inherited_work() {
    check_selected_preparation_limit(false).await;
}

#[tokio::test]
async fn selected_preparation_obeys_the_configured_environment_work_ceiling() {
    check_selected_preparation_limit(true).await;
}

async fn check_selected_preparation_limit(limit_environment: bool) {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()@endpiece");
    let saved = Saved::default();
    let updates = Arc::new(AtomicUsize::new(0));
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            let updates = updates.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                let updates = updates.clone();
                let engine = BladeEngine::new();
                let engine = if limit_environment {
                    engine.extend(|builder| builder.work_limit(2_000))
                } else {
                    engine
                };
                entry(engine, saved.clone(), "page", "1", move |region| {
                    if region.mode() == RegionMode::Standalone {
                        updates.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(())
                })
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(mount(&view("page", ())), html(""));
        let selection = saved.lock().unwrap().take().unwrap();
        let state = RegionState::default();
        assert_eq!(
            render_region_with_request(&selection, &state, &RequestContext::default()).unwrap(),
            html(""),
        );
        let large = json!({"compact": "x".repeat(4_000)});
        for (key, value) in [
            // An unconverted context field still costs work to copy.
            ("unrelated", Value::string("x".repeat(4_000))),
            // Borrowed JSON is cheap to copy, but converting the feature fact is not.
            ("features", Value::Json(&large)),
        ] {
            let base = RenderBudget::new(Limits::default());
            let budget = if limit_environment {
                base
            } else {
                base.with_work_limit(2_000)
            };
            let request = RequestContext {
                budget: Some(budget.clone()),
                context: ValueMap::from([(key.into(), value)]),
                ..Default::default()
            };
            let error = render_region_with_request(&selection, &state, &request).unwrap_err();
            let error = blade_error(&error);
            assert_eq!(error.kind, ErrorKind::Limit);
            assert_eq!(error.message, "render work limit exceeded");
            if !limit_environment {
                assert!(budget.remaining_work() < 2_000);
            }
            assert_eq!(updates.load(Ordering::Relaxed), 1, "{key}");
        }
    })
    .await;
}

#[cfg(feature = "mail")]
#[tokio::test]
async fn selected_mail_namespace_root_uses_its_original_lookup() {
    check_mail_namespace_lookup(true, [("mail::receipt", "<root/>"), ("page", "<include/>")]).await;
}

#[cfg(feature = "mail")]
#[tokio::test]
async fn cached_mail_namespace_include_updates_with_the_lookup_that_supplied_its_bytes() {
    check_mail_namespace_lookup(false, [("mail::receipt", "<root/>"), ("page", "<root/>")]).await;
    check_mail_namespace_lookup(
        false,
        [("page", "<include/>"), ("mail::receipt", "<include/>")],
    )
    .await;
}

#[cfg(feature = "mail")]
async fn check_mail_namespace_lookup(debug: bool, mounts: [(&str, &str); 2]) {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "vendor/mail/receipt.blade.html",
        "@piece()<root/>@endpiece",
    );
    write(
        root.path(),
        "vendor/mail/html/receipt.blade.html",
        "@piece()<include/>@endpiece",
    );
    write(root.path(), "page.blade.html", "@include('mail::receipt')");
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_config(move |config, _| config.app.debug = debug)
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(
                    BladeEngine::new(),
                    saved.clone(),
                    "mail::receipt",
                    "1",
                    render_body,
                )
            }));
        })
        .create();
    app.scope(async || {
        for (page, expected) in mounts {
            assert_eq!(mount(&view(page, ())), html(expected));
            let selection = saved.lock().unwrap().clone().unwrap();
            assert_eq!(
                render_region_with_request(
                    &selection,
                    &RegionState::default(),
                    &RequestContext::default()
                )
                .unwrap(),
                html(expected),
            );
        }
    })
    .await;
}

#[tokio::test]
async fn plain_mail_without_regions_preserves_the_v032_builder_override() {
    use laravel::mail::{self, Message};
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "{{ '<fixture>' }}");
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| builder.plain_text(false))
            }));
        })
        .create();
    app.scope(async || {
        let mail = mail::render(Message::new().text(view("page", ()))).unwrap();
        assert_eq!(mail.text(), Some("&lt;fixture&gt;"));
    })
    .await;
}

#[tokio::test]
async fn selected_render_rejects_reserved_context_key_collision() {
    const RESERVED: &str = "\0oxblade:context-attachments";
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        "@piece(){{ 'body' }}@endpiece",
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body)
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(mount(&view("page", ())), html("body"));
        let selection = saved.lock().unwrap().clone().unwrap();
        let request = RequestContext {
            context: ValueMap::from([(RESERVED.into(), Value::string("application value"))]),
            ..Default::default()
        };
        let error =
            render_region_with_request(&selection, &RegionState::default(), &request).unwrap_err();
        let expected = format!("collides with reserved key {RESERVED:?}");
        assert!(error.to_string().contains(&expected), "{error}");
        let attach_error = request
            .clone()
            .with_context_attachment("host data")
            .unwrap_err();
        assert!(attach_error.message.contains(&expected), "{attach_error}");
        assert_eq!(
            request.context[RESERVED].as_str(),
            Some("application value")
        );
    })
    .await;
}

#[tokio::test]
async fn missing_error_bags_do_not_authenticate_a_guest() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        "@piece()@guest{{ 'guest' }}@else{{ 'user' }}@endguest{{ '' }}@endpiece",
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(
                    BladeEngine::new().auth_user("form_errors"),
                    saved.clone(),
                    "page",
                    "1",
                    render_body,
                )
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(
            mount(&view("page", json!({"form_errors": null}))),
            html("guest")
        );
        let selection = saved.lock().unwrap().clone().unwrap();
        assert_eq!(
            render_region_with_request(
                &selection,
                &RegionState::default(),
                &RequestContext::default()
            )
            .unwrap(),
            html("guest"),
        );
    })
    .await;
}

#[derive(Clone)]
struct ReplayRegions(Saved);

impl laravel::http::Middleware for ReplayRegions {
    async fn handle(
        &self,
        mut request: laravel::http::Request,
        next: laravel::http::Next,
    ) -> laravel::Result<laravel::http::Response> {
        use oxblade_laravel::CaptureRenderRecipe;
        let plain = request.uri().path() == "/plain";
        let inline = if plain {
            RenderedView::PlainText("<plain>".into())
        } else {
            html("feature|yes|first|second")
        };
        let marker = CaptureRenderRecipe::install(&mut request)?;
        let mut response = next.run(request).await;
        let recipe = marker.take(&mut response).await?.unwrap();
        let _mount = self.0.lock().unwrap().take().unwrap();
        recipe.with_request_context(|facts| {
            let expected_replay = if plain {
                RenderedView::PlainText("<plain>".into())
            } else {
                html("feature|yes|first|second<hr>feature|yes|first|second")
            };
            assert!(!facts.context.contains_key("\0oxblade:context-attachments"));
            recipe
                .render(&facts)
                .map(|rendered| assert_eq!(rendered, expected_replay))
        })??;
        recipe.with_region_request_context(|mut facts| {
            // Take the selection minted by replay, not the one from the response.
            let replayed = self.0.lock().unwrap().take().unwrap();
            assert_eq!(replayed.is_plain_text(), plain);
            let shared = oxblade::engine::SharedBudget::new(Limits::default());
            facts.budget = Some(RenderBudget::from_shared(&shared));
            assert_eq!(
                render_region_with_request(&replayed, &RegionState::default(), &facts)?,
                inline
            );
            Ok::<_, laravel::Error>(())
        })??;
        Ok(response)
    }
}

#[tokio::test]
async fn selected_update_inside_recipe_replay_keeps_recorded_policy_and_view_facts() {
    check_replayed_region(false).await;
}

#[tokio::test]
async fn replayed_non_mail_plain_text_selection_is_updatable() {
    check_replayed_region(true).await;
}

async fn check_replayed_region(plain: bool) {
    use laravel::{http::Request, testing::MakesHttpRequests};
    use oxblade_laravel::RecordedView;
    let root = tempfile::tempdir().unwrap();
    let source = if plain {
        "@piece()@endpiece"
    } else {
        concat!(
            "@piece()@feature('invoice'){{ 'feature' }}@endfeature|",
            "@can('edit', 'fixture'){{ 'yes' }}@endcan|",
            "{{ error('name') }}|{{ error('name', 'default') }}@endpiece",
            "<hr>@update()",
        )
    };
    write(root.path(), "page.blade.html", source);
    let saved = Saved::default();
    let middleware = ReplayRegions(saved.clone());
    let route = if plain { "/plain" } else { "/html" };
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let updates = saved.clone();
                entry(
                    BladeEngine::new().extend(move |builder| {
                        let updates = updates.clone();
                        builder
                            .plain_text(plain)
                            .directive_fn("update", move |_, out, cx| {
                                render_update(&updates, cx.request(), out)
                            })
                            .unwrap()
                    }),
                    saved.clone(),
                    "page",
                    "1",
                    move |region| {
                        assert!(!region.selection().unwrap().is_plain_text());
                        assert_eq!(region.bound_selection().unwrap().is_plain_text(), plain);
                        if plain {
                            region.out().raw("<plain>")
                        } else {
                            render_body(region)
                        }
                    },
                )
            }));
        })
        .with_middleware(move |global, _| {
            global.append(middleware.clone());
        })
        .with_routing(move |routing, _| {
            routing.routes(|routes| {
                routes.get(route, |request: Request| async move {
                    RecordedView::new(
                        view(
                            "page",
                            json!({
                                "features": {"invoice": true},
                                "abilities": {"edit": {"fixture": true}},
                                "errors": {"name": ["first"]},
                                "form_errors": {"default": {"name": ["second"]}},
                            }),
                        ),
                        &request,
                    )
                });
            });
        })
        .create();
    app.get(route).await.assert_ok();
}

#[tokio::test]
async fn legacy_empty_key_is_global_only_in_selected_updates() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        "@piece()@can('edit'){{ 'global' }}@endcan|@can('edit', ''){{ 'bad' }}@else{{ 'denied' }}@endcan{{ '' }}@endpiece",
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", |region| {
                    if region.mode() == RegionMode::Inline {
                        Ok(())
                    } else {
                        render_body(region)
                    }
                })
            }));
        })
        .create();
    let model_only = oxblade_laravel::Abilities::for_user(&Reviewer(1))
        .check("edit", PostPolicy::edit, &[Post("", 1)])
        .await
        .unwrap()
        .finish();
    app.scope(async || {
        let _ = mount(&view("page", ()));
        let selection = saved.lock().unwrap().clone().unwrap();
        let request = RequestContext {
            ..Default::default()
        }
        .with_context_attachment(model_only)
        .unwrap();
        assert_eq!(
            render_region_with_request(&selection, &RegionState::default(), &request).unwrap(),
            html("global|denied"),
        );
    })
    .await;
}

#[tokio::test]
async fn clearing_a_forwarded_user_keeps_the_update_guest() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        "@piece()@guest{{ 'guest' }}@else{{ 'member' }}@endguest{{ '' }}@endpiece<hr>@update()",
    );
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let updates = saved.clone();
                entry(
                    BladeEngine::new().extend(move |builder| {
                        let updates = updates.clone();
                        builder
                            .directive_fn("update", move |_, out, cx| {
                                let mut facts = cx.request().clone();
                                facts.user = None;
                                let selection = updates.lock().unwrap().clone().unwrap();
                                let selected = render_region_with_request(
                                    &selection,
                                    &RegionState::default(),
                                    &facts,
                                )
                                .map_err(|error| {
                                    Error::new(ErrorKind::Render, error.to_string(), None)
                                })?;
                                match selected {
                                    RenderedView::Html(html) => out.raw(html.as_str()),
                                    RenderedView::PlainText(text) => out.escaped(&text),
                                }
                            })
                            .unwrap()
                    }),
                    saved.clone(),
                    "page",
                    "1",
                    render_body,
                )
            }));
        })
        .create();
    app.scope(async || {
        let page = view("page", json!({"auth_user": {"id": 1}}));
        assert_eq!(
            render_view_with_request(&page, &RequestContext::default()).unwrap(),
            html("member<hr>guest")
        );
    })
    .await;
}

#[tokio::test]
async fn selected_root_rejects_a_new_higher_priority_non_blade_match() {
    struct Alternate;
    impl laravel::view::Engine for Alternate {
        fn render(&self, _: &laravel::view::Template<'_>) -> laravel::Result<Html> {
            Ok(Html::raw("alternate"))
        }
    }

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()<b>ok</b>@endpiece");
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| config.app.debug = true)
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body)
            }));
        })
        .with_views(|views, _| {
            views.engine("alternate", Alternate);
        })
        .create();
    app.scope(async || {
        // Obtain the selection through the region callback from the same app.
        assert_eq!(mount(&view("page", ())), html("<b>ok</b>"));
        let selection = saved.lock().unwrap().clone().unwrap();
        write(root.path(), "page.alternate", "alternate");
        assert_eq!(view("page", ()).render().unwrap().as_str(), "alternate");
        let error = render_region_with_request(
            &selection,
            &RegionState::default(),
            &RequestContext::default(),
        )
        .unwrap_err();
        assert_eq!(blade_error(&error).kind, ErrorKind::Load);
    })
    .await;
}

#[tokio::test]
async fn marker_shaped_view_data_cannot_mark_a_mount_as_mail() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()<b>ok</b>@endpiece");
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body)
            }));
        })
        .create();
    app.scope(async || {
        let page = view("page", json!({"__oxblade_markdown_mail": true}))
            .with_html("__oxblade_markdown_mail", Html::raw(""));
        assert_eq!(mount(&page), html("<b>ok</b>"));
        let selection = saved.lock().unwrap().clone().unwrap();
        assert_eq!(
            render_region_with_request(
                &selection,
                &RegionState::default(),
                &RequestContext::default()
            )
            .unwrap(),
            html("<b>ok</b>")
        );
    })
    .await;
}

#[tokio::test]
async fn bound_region_stays_with_its_prepended_source_and_rejects_a_new_winner() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@include('panel')");
    write(
        root.path(),
        "panel.blade.html",
        "@piece()<b>app</b>@endpiece",
    );
    let body = "@piece()<b>theme</b>@endpiece";
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    fs::write(first.join("panel.blade.html"), body).unwrap();
    let saved = Saved::default();
    let capture = saved.clone();
    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| config.app.debug = false)
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                entry(
                    BladeEngine::new()
                        .prepend_location("first")
                        .prepend_location("second"),
                    capture.clone(),
                    "panel",
                    "1",
                    render_body,
                )
            }));
        })
        .create();
    app.scope(async || {
        assert_eq!(mount(&view("page", ())), html("<b>theme</b>"));
        let selection = saved.lock().unwrap().clone().unwrap();
        let update = || {
            render_region_with_request(
                &selection,
                &RegionState::default(),
                &RequestContext::default(),
            )
        };
        assert_eq!(update().unwrap(), html("<b>theme</b>"));
        // Even identical bytes at a new path are not the source the mount bound.
        fs::write(second.join("panel.blade.html"), body).unwrap();
        let error = update().unwrap_err();
        assert!(
            blade_error(&error)
                .message
                .contains("stale region selection")
        );
    })
    .await;
}

#[tokio::test]
async fn structural_markers_only_on_explicit_response_boundary() {
    use laravel::{
        http::{IntoResponse, Request},
        testing::MakesHttpRequests,
    };
    use oxblade::extend::{StructuralInstrumentation, StructuralRender};
    use oxblade_laravel::{RecordedView, render_region_response_with_request};
    const OPEN: &str = "<!--[if BLOCK]><![endif]-->";
    const CLOSE: &str = "<!--[if ENDBLOCK]><![endif]-->";
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        "@if(true)Page @endif|@piece()@if(true)Island @endif @endpiece",
    );
    write(root.path(), "mail-probe.blade.html", "@if(true)Page @endif");
    let saved = Saved::default();
    let flags = || StructuralRender::new().markers(true);
    let value_request = move || RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_extension(flags())),
        ..RequestContext::default()
    };
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", render_body).extend(
                    |builder| {
                        builder
                            .structural_instrumentation(
                                StructuralInstrumentation::new(Registration::new(
                                    "test.response",
                                    "1",
                                ))
                                .markers(OPEN, CLOSE),
                            )
                            .unwrap()
                    },
                )
            }));
        })
        .with_routing(move |routing, _| {
            routing.routes(move |routes| {
                routes.get("/recorded", move |mut request: Request| async move {
                    request.extensions_mut().insert(flags());
                    RecordedView::new(view("page", ()), &request)
                });
                routes.get("/plain", move |mut request: Request| async move {
                    request.extensions_mut().insert(flags());
                    let page = view("page", ());
                    assert_eq!(page.render().unwrap().as_str(), "Page |Island  ");
                    assert_eq!(
                        render_view_with_request(&page, &value_request()).unwrap(),
                        html("Page |Island  ")
                    );
                    use laravel::mail::{self, Message};
                    for message in [
                        Message::new().html(view("mail-probe", ())),
                        Message::new().text(view("mail-probe", ())),
                        #[cfg(feature = "mail")]
                        oxblade_laravel::markdown_mail(Message::new(), view("mail-probe", ())),
                    ] {
                        let email = mail::render(message).unwrap();
                        for rendered in email.html().into_iter().chain(email.text()) {
                            assert!(rendered.contains("Page") && !rendered.contains(OPEN));
                        }
                    }
                    page.into_response()
                });
                let saved = saved.clone();
                routes.get("/island", move || {
                    let selection = saved.lock().unwrap().clone().unwrap();
                    async move {
                        let request = value_request();
                        assert_eq!(
                            render_region_with_request(
                                &selection,
                                &RegionState::default(),
                                &request
                            )
                            .unwrap(),
                            html("Island  ")
                        );
                        render_region_response_with_request(
                            &selection,
                            &RegionState::default(),
                            &request,
                        )
                        .unwrap()
                    }
                });
            });
        })
        .create();
    assert_eq!(app.get("/plain").await.assert_ok().text(), "Page |Island  ");
    assert_eq!(
        app.get("/recorded").await.assert_ok().text(),
        format!("{OPEN}Page {CLOSE}|Island  ")
    );
    // A selected body still passes through a capture. PR 1a will forward
    // its sites explicitly, while preserving these same clean value bytes.
    assert_eq!(app.get("/island").await.assert_ok().text(), "Island  ");
}
