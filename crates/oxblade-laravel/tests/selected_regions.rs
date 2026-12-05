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
    view::{Engine, Html, Template, TemplateError, view},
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
async fn stale_missing_and_incompatible_selections_are_core_load_errors() {
    let root = tempfile::tempdir().unwrap();
    let path = write(
        root.path(),
        "page.blade.html",
        "@piece(){{ 'old' }}@endpiece",
    );
    let saved = Saved::default();
    let app = |version| {
        Application::configure()
            .for_testing(root.path())
            .with_config(|config, _| config.app.debug = false)
            .with_providers(|providers| {
                let saved = saved.clone();
                providers.add(BladeServiceProvider::new(move |_| {
                    entry(
                        BladeEngine::new(),
                        saved.clone(),
                        "page",
                        version,
                        render_body,
                    )
                }));
            })
            .create()
    };
    let original = app("1");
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
    app("2")
        .scope(async || {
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

struct Wrapper {
    blade: BladeEngine,
    replace: bool,
    reentered: AtomicUsize,
}

impl Engine for Wrapper {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        if template.name().ends_with("::dispatch.blade.html")
            && self.reentered.fetch_add(1, Ordering::Relaxed) == 0
        {
            // Same text, different live View. This render must not claim the handoff.
            assert_eq!(view(template.name(), ()).render()?.as_str(), "");
            let result = self.blade.render(template)?;
            if self.replace {
                return Ok(Html::raw("<replacement/>"));
            }
            return Ok(result);
        }
        self.blade.render(template)
    }
}

#[tokio::test]
async fn plain_text_is_escaped_on_write_and_the_engine_must_forward_the_exact_carrier() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "@piece()@endpiece");
    let saved = Saved::default();
    for replace in [false, true] {
        let calls = Arc::new(AtomicUsize::new(0));
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                let saved = saved.clone();
                let calls = calls.clone();
                providers.add(BladeServiceProvider::new(move |_| {
                    let calls = calls.clone();
                    Wrapper {
                        blade: entry(
                            BladeEngine::new().extend(|builder| builder.plain_text(true)),
                            saved.clone(),
                            "page",
                            "1",
                            move |region| {
                                if region.mode() == RegionMode::Standalone {
                                    calls.fetch_add(1, Ordering::Relaxed);
                                    region.out().raw("<text>")?;
                                }
                                Ok(())
                            },
                        ),
                        replace,
                        reentered: AtomicUsize::new(0),
                    }
                }));
            })
            .create();
        app.scope(async || {
            let _ = view("page", ()).render().unwrap();
            let selection = saved.lock().unwrap().clone().unwrap();
            let result = render_region_with_request(
                &selection,
                &RegionState::default(),
                &RequestContext::default(),
            );
            if replace {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("replaced the explicit Blade render result")
                );
                assert_eq!(calls.load(Ordering::Relaxed), 0);
            } else {
                let result = result.unwrap();
                assert_eq!(result, RenderedView::PlainText("<text>".into()));
                assert_eq!(calls.load(Ordering::Relaxed), 1);
                let env = oxblade::engine::Environment::builder(
                    oxblade::loader::MemoryLoader::new().view("page", "<x-widget-selected/>"),
                )
                .component_prefix("widget", move |_, _, _, output| {
                    result.write_to(output)?;
                    Ok(PrefixComponentRender::Direct)
                })
                .build();
                assert_eq!(env.render("page", ValueMap::new()).unwrap(), "&lt;text&gt;");
            }
        })
        .await;
    }
}
