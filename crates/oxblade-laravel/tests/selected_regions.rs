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
    extend::PrefixComponentRender,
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

fn blade_error(error: &laravel::Error) -> &Error {
    error
        .downcast_ref::<TemplateError>()
        .unwrap()
        .source()
        .unwrap()
        .downcast_ref::<Error>()
        .unwrap()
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
                    *saved.lock().unwrap() = region.selection().cloned();
                }
                render(region)
            },
        )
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
        let _ = view("page", ()).render().unwrap();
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
            view("page", ()).render().unwrap().as_str(),
            "<main><article><b>inside</b></article></main>",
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
async fn stale_missing_and_foreign_application_selections_are_core_load_errors() {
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
            assert_eq!(view("page", ()).render().unwrap().as_str(), "old");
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
        assert_eq!(view("page", ()).render().unwrap().as_str(), "other engine");
        let error = selected().unwrap_err();
        assert_eq!(blade_error(&error).kind, ErrorKind::Load);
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
        let _ = view("page", ()).render().unwrap();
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
            let _ = view("page", ()).render().unwrap();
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
async fn selected_regions_preserve_mail_mount_trust_in_both_directions() {
    use laravel::mail::{self, Message};

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()@endpiece");
    let saved = Saved::default();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let saved = saved.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                entry(BladeEngine::new(), saved.clone(), "page", "1", |region| {
                    region.out().raw("<literal>")
                })
            }));
        })
        .create();
    app.scope(async || {
        let _ = mail::render(Message::new().text(view("page", ()))).unwrap();
        let plain = saved.lock().unwrap().clone().unwrap();
        assert!(plain.is_plain_text());
        let _ = view("page", ()).render().unwrap();
        let markup = saved.lock().unwrap().clone().unwrap();
        assert!(!markup.is_plain_text());

        for _ in 0..2 {
            let update = |selection| {
                render_region_with_request(
                    selection,
                    &RegionState::default(),
                    &RequestContext::default(),
                )
                .unwrap()
            };
            assert_eq!(update(&markup), html("<literal>"));
            let text = update(&plain);
            assert_eq!(text, RenderedView::PlainText("<literal>".into()));
            let env = oxblade::engine::Environment::builder(
                oxblade::loader::MemoryLoader::new().view("page", "<x-widget-selected/>"),
            )
            .component_prefix("widget", move |_, _, _, output| {
                text.write_to(output)?;
                Ok(PrefixComponentRender::Direct)
            })
            .build();
            assert_eq!(
                env.render("page", ValueMap::new()).unwrap(),
                "&lt;literal&gt;"
            );
        }
    })
    .await;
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
                budget: Some(RenderBudget::new(Limits::default()).with_extension(abilities)),
                ..Default::default()
            };
            assert_eq!(
                render_region_with_request(&selection, &RegionState::default(), &request).unwrap(),
                html(&expected.replace("|none", "|Ghent")),
            );
        })
        .await;
    }
}

#[tokio::test]
async fn selected_region_does_not_bypass_a_custom_engine_wrapper() {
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
                        Ok(())
                    },
                ))
            }));
        })
        .create();
    app.scope(async || {
        let _ = view("page", ()).render().unwrap();
        let selection = saved.lock().unwrap().clone().unwrap();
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
