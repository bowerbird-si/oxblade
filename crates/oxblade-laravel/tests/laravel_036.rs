#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::{
    fs,
    panic::{AssertUnwindSafe, RefUnwindSafe, UnwindSafe, catch_unwind},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use laravel::{
    Application,
    config::{Config, Env},
    container::Container,
    foundation::ServiceProvider,
    http::{Middleware, Next, Request, Response},
    testing::MakesHttpRequests,
    view::{Html, view},
};
use oxblade::{
    attributes::{AttributeBag, AttributeValue, Attributes},
    engine::{Environment, Limits, Options, RenderBudget, RenderState, RequestContext},
    extend::PrefixComponentRender,
    loader::MemoryLoader,
    value::{Arg, Object, Value, ValueMap},
};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider, CaptureRenderRecipe, InjectedServices, RecordedView,
    RenderRecipe, RenderedView, RouteAliases, current_route_alias, effective_locale,
    register_blade_extensions, render_view_with_request, render_view_with_request_and_values,
    share_route_alias,
    translation::{TranslationConfig, set_locale},
};
use serde_json::json;

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn blade_error(error: laravel::Error) -> oxblade::error::Error {
    oxblade::error::Error::new(oxblade::error::ErrorKind::Render, error.to_string(), None)
}

fn write_directive(
    rendered: &RenderedView,
    out: &mut oxblade::extend::DirectiveOutput<'_>,
) -> oxblade::error::Result<()> {
    match rendered {
        RenderedView::Html(html) => out.raw(html.as_str()),
        RenderedView::PlainText(text) => out.escaped(text),
    }
}

// ============================================================================
// Issue #118: Direct laravel-rust-core isolation and single-version check
// ============================================================================

#[test]
fn laravel_core_is_isolated_to_core_compat_and_single_version_in_lockfile() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut pending = vec![manifest_dir.join("src"), manifest_dir.join("tests")];
    let mut references = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let relative = path
                    .strip_prefix(manifest_dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if relative == "tests/laravel_036.rs" {
                    continue;
                }
                let content = fs::read_to_string(&path).unwrap();
                if content.contains("laravel_core") {
                    references.push(relative);
                }
            }
        }
    }
    assert_eq!(
        references,
        vec!["src/core_compat.rs"],
        "only src/core_compat.rs may reference laravel_core"
    );

    let lockfile = fs::read_to_string(manifest_dir.join("../../Cargo.lock")).unwrap();
    let core_versions: Vec<&str> = lockfile
        .split("\n[[package]]\n")
        .filter_map(|block| {
            let mut name = None;
            let mut version = None;
            for line in block.lines() {
                if let Some(value) = line.strip_prefix("name = \"") {
                    name = value.strip_suffix('"');
                } else if let Some(value) = line.strip_prefix("version = \"") {
                    version = value.strip_suffix('"');
                }
            }
            (name == Some("laravel-rust-core")).then_some(version?)
        })
        .collect();
    assert_eq!(
        core_versions.len(),
        1,
        "expected exactly one laravel-rust-core version in Cargo.lock, found {core_versions:?}"
    );
}

// ============================================================================
// Issue #121: Bind Arc<BladeEngine> in container from BladeServiceProvider
// ============================================================================

#[derive(Clone)]
struct GreetingService(&'static str);

struct CompanionProvider {
    resolved: Arc<Mutex<Option<Arc<BladeEngine>>>>,
}

impl ServiceProvider for CompanionProvider {
    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let engine = app.resolve::<BladeEngine>().await?;
        *self.resolved.lock().unwrap() = Some(engine);
        Ok(())
    }
}

#[tokio::test]
async fn companion_service_provider_boot_resolves_configured_blade_engine() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/home.blade.html",
        "@inject(greeter: Greeter){{ shout(greeter) }}|@badge()",
    );

    let resolved = Arc::new(Mutex::new(None));
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers({
            let resolved = Arc::clone(&resolved);
            move |providers| {
                struct ServiceRegistrar;
                impl ServiceProvider for ServiceRegistrar {
                    fn register(&self, app: &mut laravel::container::Registrar) {
                        app.instance(GreetingService("hello"));
                    }
                }
                providers.add(ServiceRegistrar);
                providers.add(
                    BladeServiceProvider::new(|services| {
                        BladeEngine::new()
                            .options(Options {
                                limits: Limits {
                                    output: 4096,
                                    ..Limits::default()
                                },
                                ..Options::default()
                            })
                            .inject::<GreetingService, _>(services, "Greeter", |service| service.0)
                            .helper(
                                "shout",
                                Arc::new(|args| {
                                    let text = args[0].as_str().unwrap_or_default();
                                    Ok(Value::string(text.to_uppercase()))
                                }),
                            )
                            .extend(|builder| builder.directive("badge", "OK").unwrap())
                    })
                    .inject::<GreetingService>("Greeter"),
                );
                providers.add(CompanionProvider {
                    resolved: Arc::clone(&resolved),
                });
            }
        })
        .create();

    app.boot().await.unwrap();
    let engine = resolved
        .lock()
        .unwrap()
        .clone()
        .expect("companion provider resolved BladeEngine in boot");
    assert_eq!(
        RenderBudget::from_shared(&engine.shared_budget()).remaining_output(),
        4096
    );
    assert_eq!(engine.warm(&app).await.unwrap(), 1);
    app.scope(async || {
        assert_eq!(view("home", ()).render().unwrap().as_str(), "HELLO|OK");
    })
    .await;
}

// ============================================================================
// Issue #126: Expose effective locale via oxblade_laravel::effective_locale
// ============================================================================

#[tokio::test]
async fn effective_locale_handles_override_default_fallback_and_nested_callbacks() {
    // Outside any framework context: override wins, otherwise "en".
    let override_req = RequestContext {
        locale: Some("fr".into()),
        ..Default::default()
    };
    assert_eq!(effective_locale(&override_req), "fr");
    assert_eq!(effective_locale(&RequestContext::default()), "en");

    // Case 2: configured default locale with no override, plus nested directive & component callbacks.
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/parent.blade.html",
        "dir=@nested_dir()|comp=<ui:nested />",
    );
    write(
        root.path(),
        "resources/views/child.blade.html",
        "@leaf_dir()|<ui:leaf />",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.set(TranslationConfig {
                locale: "nl".into(),
                fallback_locale: "de".into(),
            });
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new()
                    .extend(|builder| {
                        builder
                            .directive_fn("nested_dir", |_, out, cx| {
                                let outer = effective_locale(cx.request());
                                out.escaped(&outer)?;
                                out.raw(">")?;
                                let rendered =
                                    render_view_with_request(&view("child", ()), cx.request())
                                        .map_err(blade_error)?;
                                write_directive(&rendered, out)
                            })
                            .unwrap()
                            .directive_fn("leaf_dir", |_, out, cx| {
                                out.escaped(&effective_locale(cx.request()))
                            })
                            .unwrap()
                    })
                    .component_prefix("ui", |_, suffix, cx, out| {
                        if suffix == "nested" {
                            out.escaped(&effective_locale(cx.request()))?;
                            out.raw(">")?;
                            render_view_with_request(&view("child", ()), cx.request())
                                .map_err(blade_error)?
                                .write_to(out)?;
                        } else {
                            out.escaped(&effective_locale(cx.request()))?;
                        }
                        Ok(PrefixComponentRender::Direct)
                    })
                    .tag_namespace("ui", "ui")
                    .unwrap()
            }));
        })
        .create();

    app.scope(async || {
        assert_eq!(effective_locale(&RequestContext::default()), "nl");
        assert_eq!(effective_locale(&override_req), "fr");
        assert_eq!(
            view("parent", ()).render().unwrap().as_str(),
            "dir=nl>nl|nl|comp=nl>nl|nl"
        );

        // Explicit per-request override via set_locale propagates to nested callbacks.
        set_locale("pt").unwrap();
        assert_eq!(
            view("parent", ()).render().unwrap().as_str(),
            "dir=pt>pt|pt|comp=pt>pt|pt"
        );
    })
    .await;

    // Case 3: configured fallback locale when default locale is empty.
    let fallback_app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.set(TranslationConfig {
                locale: String::new(),
                fallback_locale: "de".into(),
            });
        })
        .create();
    fallback_app
        .scope(async || {
            assert_eq!(effective_locale(&RequestContext::default()), "de");
            assert_eq!(effective_locale(&override_req), "fr");
        })
        .await;

    // Case 3b: no TranslationConfig set at all falls back safely to "en".
    let default_app = Application::configure().for_testing(root.path()).create();
    default_app
        .scope(async || {
            assert_eq!(effective_locale(&RequestContext::default()), "en");
        })
        .await;

    // Case 4: empty ("") and PHP-falsy ("0") overrides and config values fall back identically.
    let empty_override = RequestContext {
        locale: Some(String::new()),
        ..Default::default()
    };
    let zero_override = RequestContext {
        locale: Some("0".into()),
        ..Default::default()
    };
    assert_eq!(effective_locale(&empty_override), "en");
    assert_eq!(effective_locale(&zero_override), "en");

    app.scope(async || {
        assert_eq!(effective_locale(&empty_override), "nl");
        assert_eq!(effective_locale(&zero_override), "nl");
    })
    .await;

    fallback_app
        .scope(async || {
            assert_eq!(effective_locale(&empty_override), "de");
            assert_eq!(effective_locale(&zero_override), "de");
        })
        .await;

    let zero_config_app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.set(TranslationConfig {
                locale: "0".into(),
                fallback_locale: "de".into(),
            });
        })
        .create();
    zero_config_app
        .scope(async || {
            assert_eq!(effective_locale(&RequestContext::default()), "de");
            assert_eq!(effective_locale(&empty_override), "de");
            assert_eq!(effective_locale(&zero_override), "de");
        })
        .await;

    let both_zero_app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.set(TranslationConfig {
                locale: "0".into(),
                fallback_locale: "0".into(),
            });
        })
        .create();
    both_zero_app
        .scope(async || {
            assert_eq!(effective_locale(&RequestContext::default()), "en");
            assert_eq!(effective_locale(&empty_override), "en");
            assert_eq!(effective_locale(&zero_override), "en");
        })
        .await;
}

// ============================================================================
// Issue #120: Expose current route alias for packages
// ============================================================================

fn fnmatch(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let mut dp = vec![vec![false; t.len() + 1]; p.len() + 1];
    dp[0][0] = true;
    for i in 1..=p.len() {
        if p[i - 1] == '*' {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=p.len() {
        for j in 1..=t.len() {
            dp[i][j] = match p[i - 1] {
                '*' => dp[i - 1][j] || dp[i][j - 1],
                '?' => dp[i - 1][j - 1],
                c => c == t[j - 1] && dp[i - 1][j - 1],
            };
        }
    }
    dp[p.len()][t.len()]
}

struct RoutePackage;

impl ServiceProvider for RoutePackage {
    fn config(&self, config: &mut Config, _: &Env) {
        register_blade_extensions(config, |builder, _| {
            builder
                .helper(
                    "pkg_route_alias",
                    Arc::new(|_| Ok(current_route_alias().map_or(Value::Null, Value::string))),
                )
                .helper(
                    "pkg_route_fnmatch",
                    Arc::new(|args| {
                        let pattern = args[0].as_str().unwrap_or_default();
                        let matched = current_route_alias()
                            .as_deref()
                            .is_some_and(|alias| fnmatch(pattern, alias));
                        Ok(Value::Bool(matched))
                    }),
                )
                .directive_fn("pkg_route", |_, out, _| {
                    let alias = current_route_alias().unwrap_or_else(|| "none".into());
                    out.escaped(&alias)
                })
                .unwrap()
                .directive_fn("pkg_nested_route", |_, out, cx| {
                    let rendered =
                        render_view_with_request(&view("nested_route", ()), cx.request())
                            .map_err(blade_error)?;
                    write_directive(&rendered, out)
                })
                .unwrap()
                .condition("route_glob", |pattern: &str| {
                    current_route_alias()
                        .as_deref()
                        .is_some_and(|alias| fnmatch(pattern, alias))
                })
                .unwrap()
        });
    }
}

#[derive(Clone, Copy)]
struct ReplayRouteMiddleware;

impl Middleware for ReplayRouteMiddleware {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let marker = CaptureRenderRecipe::install(&mut request)?;
        share_route_alias("orders.v1.show");
        let mut response = next.run(request).await;
        let recipe = marker.take(&mut response).await?.expect("recorded recipe");
        // Mutate the active context alias after initial render; replay must still see original.
        share_route_alias("mutated.after");
        assert_eq!(current_route_alias().as_deref(), Some("mutated.after"));
        let replayed = recipe.with_request_context(|req| recipe.render(&req))??;
        // Replayed view and its @include see the recorded alias; a fresh nested View::render
        // sees Laravel's live request shares (matching route_is() identically).
        assert_eq!(
            replayed,
            RenderedView::Html(Html::raw(
                "orders.v1.show|orders.v1.show|yes|yes|orders.v1.show|mutated.after:true"
            ))
        );
        // After replay ends, ambient alias is restored.
        assert_eq!(current_route_alias().as_deref(), Some("mutated.after"));
        Ok(response)
    }
}

#[tokio::test]
async fn current_route_alias_works_across_helpers_directives_conditions_nested_and_replays() {
    assert_eq!(current_route_alias(), None);

    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "{{ pkg_route_alias() ?? 'none' }}|@pkg_route()|@route_glob('orders.v?.show'){{ 'yes' }}@else{{ 'no' }}@endroute_glob|{{ if pkg_route_fnmatch('orders.v?.*') { 'yes' } else { 'no' } }}|@include('included_route')|@pkg_nested_route()",
    );
    write(
        root.path(),
        "resources/views/included_route.blade.html",
        "@pkg_route()",
    );
    write(
        root.path(),
        "resources/views/nested_route.blade.html",
        "@pkg_route():{{ if route_is(pkg_route_alias() ?? '') { 'true' } else { 'false' } }}",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_middleware(|global, _| {
            global.append(ReplayRouteMiddleware);
        })
        .with_providers(|providers| {
            providers.add(RoutePackage);
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/recorded", |request: Request| async move {
                    RecordedView::new(view("page", ()), &request)
                });
            });
        })
        .create();

    // Absent route alias.
    app.scope(async || {
        assert_eq!(current_route_alias(), None);
        assert_eq!(
            view("page", ()).render().unwrap().as_str(),
            "none|none|no|no|none|none:false"
        );
    })
    .await;

    // Present route alias in scope.
    app.scope(async || {
        share_route_alias("orders.v2.show");
        assert_eq!(current_route_alias().as_deref(), Some("orders.v2.show"));
        assert_eq!(
            view("page", ()).render().unwrap().as_str(),
            "orders.v2.show|orders.v2.show|yes|yes|orders.v2.show|orders.v2.show:true"
        );
    })
    .await;

    // Recorded view + replay after post-render mutation.
    let response = app.get("/recorded").await;
    response.assert_ok();
    assert_eq!(
        response.text(),
        "orders.v1.show|orders.v1.show|yes|yes|orders.v1.show|orders.v1.show:true"
    );
}

// ============================================================================
// Issue #100: Pass engine-native values (AttributeBag, etc.) to explicit render
// ============================================================================

#[tokio::test]
async fn render_view_with_request_and_values_supports_attribute_bag_and_leaves_view_unchanged() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/button.blade.html",
        "<button {{ attributes.merge({ 'type': 'button', 'class': 'extra' }).class({ 'active': true, 'hidden': false }) }}>{{ label }}|{{ attributes.get('data-raw') }}|{{ title }}</button>",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();

    app.scope(async || {
        let mut attrs = Attributes::new();
        attrs.insert("class".into(), AttributeValue::Text("base".into()));
        attrs.insert(
            "data-raw".into(),
            AttributeValue::Text("<script>alert(1)</script>".into()),
        );
        let bag = AttributeBag::new(attrs);

        let mut values = ValueMap::new();
        values.insert("attributes".into(), Value::object(bag));
        values.insert("title".into(), Value::string("native-title"));

        let button = view(
            "button",
            json!({
                "label": "Save",
                "title": "json-title",
            }),
        );
        let rendered = render_view_with_request_and_values(
            &button,
            &RequestContext::default(),
            values,
        )
        .unwrap();

        assert_eq!(
            rendered,
            RenderedView::Html(Html::raw(
                r#"<button class="active extra base" type="button" data-raw="&lt;script&gt;alert(1)&lt;/script&gt;">Save|&lt;script&gt;alert(1)&lt;/script&gt;|native-title</button>"#
            ))
        );
        // The View's JSON data is completely unchanged.
        let data: serde_json::Map<String, serde_json::Value> = button
            .data()
            .iter()
            .map(|(k, v)| (k.to_owned(), v.clone()))
            .collect();
        assert_eq!(data.get("label"), Some(&json!("Save")));
        assert_eq!(data.get("title"), Some(&json!("json-title")));
        assert!(!data.contains_key("attributes"));
    })
    .await;
}

#[tokio::test]
async fn render_view_with_request_and_values_isolates_native_values_from_includes_and_components() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        concat!(
            "top=<div {{ attributes.class({ 'top': true }) }}>{{ shared_name }}</div>",
            "|inc_implicit=@include('inc_implicit')",
            "|inc_explicit=@include('inc_explicit', { attributes: attributes })",
            "|comp_implicit=<x-comp-implicit />",
            "|comp_explicit=<x-comp-explicit :bag=\"attributes\" />",
            "|nested=@render_nested()",
        ),
    );
    write(
        root.path(),
        "resources/views/inc_implicit.blade.html",
        "{{ attributes ?? 'no-attrs' }}:{{ native_only ?? 'no-native' }}:{{ shared_name }}",
    );
    write(
        root.path(),
        "resources/views/inc_explicit.blade.html",
        "<span {{ attributes.merge({ 'data-passed': 'yes' }) }}>{{ native_only ?? 'no-native' }}</span>",
    );
    write(
        root.path(),
        "resources/views/components/comp-implicit.blade.html",
        "<i {{ attributes }}>{{ native_only ?? 'no-native' }}:{{ shared_name ?? 'no-shared' }}</i>",
    );
    write(
        root.path(),
        "resources/views/components/comp-explicit.blade.html",
        "@props(bag)<em {{ bag.merge({ 'data-comp': 'ok' }) }}>ok</em>",
    );
    write(
        root.path(),
        "resources/views/nested_child.blade.html",
        "{{ attributes ?? 'no-attrs' }}:{{ native_only ?? 'no-native' }}",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder
                        .directive_fn("render_nested", |_, out, cx| {
                            let rendered =
                                render_view_with_request(&view("nested_child", ()), cx.request())
                                    .map_err(blade_error)?;
                            write_directive(&rendered, out)
                        })
                        .unwrap()
                })
            }));
        })
        .create();

    app.scope(async || {
        let mut attrs = Attributes::new();
        attrs.insert("class".into(), AttributeValue::Text("card".into()));
        let mut values = ValueMap::new();
        values.insert("attributes".into(), Value::object(AttributeBag::new(attrs)));
        values.insert("native_only".into(), Value::string("secret-native"));
        values.insert("shared_name".into(), Value::string("native-override"));

        let page = view("page", json!({"shared_name": "json-base"}));
        let rendered =
            render_view_with_request_and_values(&page, &RequestContext::default(), values).unwrap();

        assert_eq!(
            rendered,
            RenderedView::Html(Html::raw(concat!(
                r#"top=<div class="top card">native-override</div>"#,
                "|inc_implicit=no-attrs:no-native:json-base",
                r#"|inc_explicit=<span data-passed="yes" class="card">no-native</span>"#,
                "|comp_implicit=<i >no-native:no-shared</i>",
                r#"|comp_explicit=<em data-comp="ok" class="card">ok</em>"#,
                "|nested=no-attrs:no-native",
            )))
        );
    })
    .await;
}

#[tokio::test]
async fn render_view_with_request_and_values_preserves_budget_and_stack_sharing() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/outer.blade.html",
        "@push('scripts'){{ 'outer' }}@endpush\n@child_with_bag()|@stack('scripts')",
    );
    write(
        root.path(),
        "resources/views/inner.blade.html",
        "@push('scripts'){{ 'inner' }}@endpush\n<div {{ attributes }}></div>",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder
                        .directive_fn("child_with_bag", |_, out, cx| {
                            let mut attrs = Attributes::new();
                            attrs.insert("id".into(), AttributeValue::Text("box".into()));
                            let mut values = ValueMap::new();
                            values.insert(
                                "attributes".into(),
                                Value::object(AttributeBag::new(attrs)),
                            );
                            let rendered = render_view_with_request_and_values(
                                &view("inner", ()),
                                cx.request(),
                                values,
                            )
                            .map_err(blade_error)?;
                            write_directive(&rendered, out)
                        })
                        .unwrap()
                })
            }));
        })
        .create();

    app.scope(async || {
        let budget = RenderBudget::new(Limits {
            output: 256,
            ..Limits::default()
        })
        .with_render_state(RenderState::new());
        let request = RequestContext {
            budget: Some(budget.clone()),
            ..Default::default()
        };
        let rendered = render_view_with_request(&view("outer", ()), &request).unwrap();
        assert_eq!(
            rendered,
            RenderedView::Html(Html::raw(r#"<div id="box"></div>|outerinner"#))
        );
        assert!(budget.remaining_output() < 256);

        // Tight budget rejects oversized native-value render.
        let tight = RequestContext {
            budget: Some(RenderBudget::new(Limits {
                output: 4,
                ..Limits::default()
            })),
            ..Default::default()
        };
        let mut attrs = Attributes::new();
        attrs.insert("id".into(), AttributeValue::Text("box".into()));
        let mut values = ValueMap::new();
        values.insert("attributes".into(), Value::object(AttributeBag::new(attrs)));
        assert!(render_view_with_request_and_values(&view("inner", ()), &tight, values).is_err());
    })
    .await;
}

#[test]
fn public_types_preserve_send_sync_and_unwind_safety() {
    fn assert_send<T: Send>() {}
    fn assert_sync<T: Sync>() {}
    fn assert_unwind<T: UnwindSafe + RefUnwindSafe>() {}

    assert_send::<BladeEngine>();
    assert_sync::<BladeEngine>();

    assert_send::<RenderedView>();
    assert_sync::<RenderedView>();
    assert_unwind::<RenderedView>();

    assert_send::<CaptureRenderRecipe>();
    assert_sync::<CaptureRenderRecipe>();

    assert_send::<RenderRecipe>();
    assert_sync::<RenderRecipe>();

    assert_send::<RecordedView>();
    assert_sync::<RecordedView>();

    assert_send::<RouteAliases>();
    assert_sync::<RouteAliases>();
    #[cfg(not(feature = "route-named"))]
    assert_unwind::<RouteAliases>();

    assert_send::<InjectedServices>();
    assert_sync::<InjectedServices>();

    assert_send::<TranslationConfig>();
    assert_sync::<TranslationConfig>();
    assert_unwind::<TranslationConfig>();

    assert_send::<AttributeBag>();
    assert_sync::<AttributeBag>();
    assert_unwind::<AttributeBag>();
}

#[tokio::test]
async fn route_alias_scope_restores_on_panic_and_absent_nested_alias_shadows_outer() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/panicking.blade.html",
        "@explode()",
    );
    write(
        root.path(),
        "resources/views/outer_shadow.blade.html",
        "before=@alias_now()|inner=@run_absent_nested()|after=@alias_now()",
    );
    write(
        root.path(),
        "resources/views/inner_absent.blade.html",
        "@alias_now()",
    );

    let absent_recipe: Arc<Mutex<Option<RenderRecipe>>> = Arc::new(Mutex::new(None));
    let nested_output: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    #[derive(Clone)]
    struct ReplayAbsentShadowMiddleware {
        slot: Arc<Mutex<Option<RenderRecipe>>>,
        output: Arc<Mutex<Option<String>>>,
    }

    impl Middleware for ReplayAbsentShadowMiddleware {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            let marker = CaptureRenderRecipe::install(&mut request)?;
            let mut response = next.run(request).await;
            if let Some(recipe) = marker.take(&mut response).await? {
                *self.slot.lock().unwrap() = Some(recipe);
                share_route_alias("outer.route");
                let rendered = view("outer_shadow", ()).render()?;
                assert_eq!(current_route_alias().as_deref(), Some("outer.route"));
                *self.output.lock().unwrap() = Some(rendered.as_str().to_owned());
            }
            Ok(response)
        }
    }

    let app = Application::configure()
        .for_testing(root.path())
        .with_middleware({
            let absent_recipe = Arc::clone(&absent_recipe);
            let nested_output = Arc::clone(&nested_output);
            move |global, _| {
                global.append(ReplayAbsentShadowMiddleware {
                    slot: Arc::clone(&absent_recipe),
                    output: Arc::clone(&nested_output),
                });
            }
        })
        .with_providers({
            let absent_recipe = Arc::clone(&absent_recipe);
            move |providers| {
                providers.add(BladeServiceProvider::new({
                    let absent_recipe = Arc::clone(&absent_recipe);
                    move |_| {
                        let absent_recipe = Arc::clone(&absent_recipe);
                        BladeEngine::new().extend(move |builder| {
                            let absent_recipe = Arc::clone(&absent_recipe);
                            builder
                                .directive_fn("explode", |_, _, _| {
                                    assert_eq!(
                                        current_route_alias().as_deref(),
                                        Some("panic.route")
                                    );
                                    panic!("intentional directive panic");
                                })
                                .unwrap()
                                .directive_fn("alias_now", |_, out, _| {
                                    out.escaped(current_route_alias().as_deref().unwrap_or("none"))
                                })
                                .unwrap()
                                .directive_fn("run_absent_nested", move |_, out, _| {
                                    let guard = absent_recipe.lock().unwrap();
                                    let recipe =
                                        guard.as_ref().expect("captured absent-alias recipe");
                                    let rendered = recipe
                                        .with_request_context(|req| recipe.render(&req))
                                        .map_err(blade_error)?
                                        .map_err(blade_error)?;
                                    drop(guard);
                                    write_directive(&rendered, out)
                                })
                                .unwrap()
                        })
                    }
                }));
            }
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/capture-absent", |request: Request| async move {
                    RecordedView::new(view("inner_absent", ()), &request)
                });
            });
        })
        .create();

    // 1. Panic unwinding inside a render must restore RouteAliasScope.
    app.scope(async || {
        share_route_alias("panic.route");
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            let _ = view("panicking", ()).render();
        }));
        assert!(panicked.is_err());
        // Ambient alias from Laravel context is still readable, and outside scope it is None.
        assert_eq!(current_route_alias().as_deref(), Some("panic.route"));
    })
    .await;
    assert_eq!(current_route_alias(), None);

    // 2. Capture a recipe with NO route alias, then replay it inside a render that HAS an alias
    //    within the same request; the absent nested alias must shadow the outer alias and restore it.
    let response = app.get("/capture-absent").await;
    response.assert_ok();
    assert_eq!(response.text(), "none");
    assert_eq!(
        nested_output.lock().unwrap().as_deref(),
        Some("before=outer.route|inner=none|after=outer.route")
    );
    assert_eq!(current_route_alias(), None);
}

#[tokio::test]
async fn render_view_with_request_and_values_scopes_extends_each_and_trust_enforcement() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/layout.blade.html",
        "layout={{ attributes ?? 'no-layout-attrs' }}|content=@yield('content')",
    );
    write(
        root.path(),
        "resources/views/layout_explicit.blade.html",
        "layout=<header {{ attributes }}></header>|content=@yield('content')",
    );
    write(
        root.path(),
        "resources/views/child_implicit_layout.blade.html",
        "@extends('layout')@section('content')<main {{ attributes.class({ 'page': true }) }}>body</main>@endsection",
    );
    write(
        root.path(),
        "resources/views/child_explicit_layout.blade.html",
        "@extends('layout_explicit', { attributes: attributes })@section('content')<main {{ attributes }}>body</main>@endsection",
    );
    write(
        root.path(),
        "resources/views/each_host.blade.html",
        "top=<div {{ attributes }}></div>|items=@each('each_row', items, 'item')|empty=@each('each_row', empty_items, 'item', 'each_empty')",
    );
    write(
        root.path(),
        "resources/views/each_row.blade.html",
        "[{{ item }}:{{ attributes ?? 'no-attrs' }}:{{ native_only ?? 'no-native' }}]",
    );
    write(
        root.path(),
        "resources/views/each_empty.blade.html",
        "empty:{{ attributes ?? 'no-attrs' }}:{{ native_only ?? 'no-native' }}",
    );
    write(
        root.path(),
        "resources/views/raw_bag.blade.html",
        "<div {!! attributes !!}>ok</div>",
    );
    write(
        root.path(),
        "resources/views/raw_get.blade.html",
        "{!! attributes.get('data-raw') !!}",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();

    app.scope(async || {
        let make_values = || {
            let mut attrs = Attributes::new();
            attrs.insert("class".into(), AttributeValue::Text("card".into()));
            attrs.insert(
                "data-raw".into(),
                AttributeValue::Text("<script>alert(1)</script>".into()),
            );
            let mut values = ValueMap::new();
            values.insert("attributes".into(), Value::object(AttributeBag::new(attrs)));
            values.insert("native_only".into(), Value::string("secret"));
            values
        };

        // @extends('layout') + @section('content'): section sees attributes, layout does not.
        let rendered = render_view_with_request_and_values(
            &view("child_implicit_layout", ()),
            &RequestContext::default(),
            make_values(),
        )
        .unwrap();
        assert_eq!(
            rendered,
            RenderedView::Html(Html::raw(
                r#"layout=no-layout-attrs|content=<main class="page card" data-raw="&lt;script&gt;alert(1)&lt;/script&gt;">body</main>"#
            ))
        );

        // Passing attributes explicitly to @extends makes it visible in the layout.
        let rendered = render_view_with_request_and_values(
            &view("child_explicit_layout", ()),
            &RequestContext::default(),
            make_values(),
        )
        .unwrap();
        assert_eq!(
            rendered,
            RenderedView::Html(Html::raw(
                r#"layout=<header class="card" data-raw="&lt;script&gt;alert(1)&lt;/script&gt;"></header>|content=<main class="card" data-raw="&lt;script&gt;alert(1)&lt;/script&gt;">body</main>"#
            ))
        );

        // @each isolates both item views and empty fallback views from top-level native values.
        let rendered = render_view_with_request_and_values(
            &view(
                "each_host",
                json!({ "items": ["a", "b"], "empty_items": [] }),
            ),
            &RequestContext::default(),
            make_values(),
        )
        .unwrap();
        assert_eq!(
            rendered,
            RenderedView::Html(Html::raw(
                r#"top=<div class="card" data-raw="&lt;script&gt;alert(1)&lt;/script&gt;"></div>|items=[a:no-attrs:no-native][b:no-attrs:no-native]|empty=empty:no-attrs:no-native"#
            ))
        );

        // Trust enforcement: {!! attributes !!} succeeds as trusted HTML with escaped attribute values,
        // while {!! attributes.get('data-raw') !!} fails because Text values are untrusted strings.
        let raw_bag = render_view_with_request_and_values(
            &view("raw_bag", ()),
            &RequestContext::default(),
            make_values(),
        )
        .unwrap();
        assert_eq!(
            raw_bag,
            RenderedView::Html(Html::raw(
                r#"<div class="card" data-raw="&lt;script&gt;alert(1)&lt;/script&gt;">ok</div>"#
            ))
        );
        let raw_get_err = render_view_with_request_and_values(
            &view("raw_get", ()),
            &RequestContext::default(),
            make_values(),
        )
        .unwrap_err();
        assert!(
            raw_get_err
                .to_string()
                .contains("raw echo requires trusted HTML"),
            "unexpected error: {raw_get_err}"
        );
    })
    .await;
}

#[derive(Debug)]
struct StaticWidget {
    saw_public_bag: Arc<AtomicBool>,
    saw_method_with_limits: Arc<AtomicBool>,
    return_bag_entries: usize,
}

impl Object<'static> for StaticWidget {
    fn type_name(&self) -> &'static str {
        "static widget"
    }

    fn field(&self, name: &str) -> Option<Value<'static>> {
        match name {
            "label" => Some(Value::string("widget-ok")),
            "bag" | "attributes" => {
                let mut attrs = Attributes::new();
                for index in 0..self.return_bag_entries {
                    attrs.insert(
                        format!("data-f{index}"),
                        AttributeValue::Text(format!("v{index}")),
                    );
                }
                Some(Value::object(AttributeBag::new(attrs)))
            }
            "too_deep" => Some(deep_value_map(200)),
            _ => None,
        }
    }

    fn method(
        &self,
        name: &str,
        args: Vec<Arg<'static, '_>>,
    ) -> Option<oxblade::error::Result<Value<'static>>> {
        match name {
            "inspect_bag" => {
                let [Arg::Value(Value::Object(obj))] = args.as_slice() else {
                    return Some(Ok(Value::string("not-object")));
                };
                let is_public = obj
                    .as_any()
                    .and_then(|any| any.downcast_ref::<AttributeBag>())
                    .is_some();
                self.saw_public_bag.store(is_public, Ordering::SeqCst);
                let id = obj
                    .as_any()
                    .and_then(|any| any.downcast_ref::<AttributeBag>())
                    .and_then(|bag| bag.get("id"))
                    .and_then(|v| match v {
                        AttributeValue::Text(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .unwrap_or("missing");
                Some(Ok(Value::string(format!("public={is_public}:{id}"))))
            }
            "echo_len" => {
                let len = match args.as_slice() {
                    [Arg::Value(Value::List(items))] => items.len(),
                    [Arg::Value(Value::Map(items))] => items.len(),
                    _ => 0,
                };
                Some(Ok(Value::Int(len as i64)))
            }
            "make_bag" => Some(Ok(self.field("bag").unwrap())),
            _ => None,
        }
    }

    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'static, '_>>,
        _limits: oxblade::library::CallLimits<'_>,
    ) -> Option<oxblade::error::Result<Value<'static>>> {
        self.saw_method_with_limits.store(true, Ordering::SeqCst);
        self.method(name, args)
    }

    fn is_callable(&self) -> bool {
        true
    }

    fn call(&self, args: &[Value<'static>]) -> Option<oxblade::error::Result<Value<'static>>> {
        let prefix = args.first().and_then(Value::as_str).unwrap_or("call");
        Some(Ok(Value::string(format!("{prefix}:called"))))
    }

    fn entries(
        &self,
        limit: usize,
    ) -> oxblade::error::Result<Vec<(Value<'static>, Value<'static>)>> {
        if 1 > limit {
            return Ok(Vec::new());
        }
        Ok(vec![(Value::string("first"), self.field("bag").unwrap())])
    }
}

fn deep_value_map<'a>(depth: usize) -> Value<'a> {
    let mut current = Value::Int(1);
    for _ in 0..depth {
        let mut map = ValueMap::new();
        map.insert("n".into(), current);
        current = Value::Map(map);
    }
    current
}

fn deep_attribute_bag(depth: usize) -> AttributeBag {
    let mut current = AttributeValue::Text("leaf".into());
    for _ in 0..depth {
        let mut nested = Attributes::new();
        nested.insert("n".into(), current);
        current = AttributeValue::Array(nested);
    }
    let mut attrs = Attributes::new();
    attrs.insert("deep".into(), current);
    AttributeBag::new(attrs)
}

#[tokio::test]
async fn static_object_depth_rejection_and_budget_enforcement() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/widget.blade.html",
        "{{ widget.label }}|{{ widget.inspect_bag(attributes) }}|{{ widget('hi') }}|<b {{ widget.make_bag() }}></b>|@foreach((k, b) in widget)<i {{ b }}>{{ k }}</i>@endforeach",
    );
    write(
        root.path(),
        "resources/views/widget_deep_field.blade.html",
        "{{ widget.too_deep }}",
    );
    write(
        root.path(),
        "resources/views/widget_deep_optional.blade.html",
        "{{ widget?.too_deep ?? 'swallowed' }}",
    );
    write(
        root.path(),
        "resources/views/widget_args.blade.html",
        "{{ widget.echo_len(items) }}",
    );
    write(
        root.path(),
        "resources/views/widget_field_bag.blade.html",
        "<span {{ widget.bag }}></span>",
    );
    write(
        root.path(),
        "resources/views/plain.blade.html",
        "{{ payload }}",
    );
    write(
        root.path(),
        "resources/views/bag_all.blade.html",
        "{{ attributes.all().len() }}",
    );
    write(
        root.path(),
        "resources/views/bag_html.blade.html",
        "<div {{ attributes }}></div>",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();

    app.scope(async || {
        // 1. StaticObject forwards method_with_limits, unwraps private Bag to public AttributeBag,
        //    supports field/call/entries, and binds returned AttributeBags.
        let saw_public = Arc::new(AtomicBool::new(false));
        let saw_limits = Arc::new(AtomicBool::new(false));
        let mut attrs = Attributes::new();
        attrs.insert("id".into(), AttributeValue::Text("btn".into()));
        let mut values = ValueMap::new();
        values.insert("attributes".into(), Value::object(AttributeBag::new(attrs)));
        values.insert(
            "widget".into(),
            Value::object(StaticWidget {
                saw_public_bag: Arc::clone(&saw_public),
                saw_method_with_limits: Arc::clone(&saw_limits),
                return_bag_entries: 1,
            }),
        );
        let rendered = render_view_with_request_and_values(
            &view("widget", ()),
            &RequestContext::default(),
            values,
        )
        .unwrap();
        assert_eq!(
            rendered,
            RenderedView::Html(Html::raw(
                r#"widget-ok|public=true:btn|hi:called|<b data-f0="v0"></b>|<i data-f0="v0">first</i>"#
            ))
        );
        assert!(saw_public.load(Ordering::SeqCst));
        assert!(saw_limits.load(Ordering::SeqCst));

        // 2. StaticObject::field must NOT swallow depth errors (even with optional chaining).
        for view_name in ["widget_deep_field", "widget_deep_optional"] {
            let mut values = ValueMap::new();
            values.insert(
                "widget".into(),
                Value::object(StaticWidget {
                    saw_public_bag: Arc::new(AtomicBool::new(false)),
                    saw_method_with_limits: Arc::new(AtomicBool::new(false)),
                    return_bag_entries: 1,
                }),
            );
            assert!(
                render_view_with_request_and_values(
                    &view(view_name, ()),
                    &RequestContext::default(),
                    values,
                )
                .is_err(),
                "{view_name} should reject deep field instead of swallowing"
            );
        }

        // 3. StaticObject::method_with_limits meters argument detaching against expansion limits,
        //    and StaticObject::field binds returned AttributeBag to the active budget.
        let tight_expansion = RequestContext {
            budget: Some(RenderBudget::new(Limits {
                expansion: 3,
                ..Limits::default()
            })),
            ..Default::default()
        };
        let mut values = ValueMap::new();
        values.insert(
            "widget".into(),
            Value::object(StaticWidget {
                saw_public_bag: Arc::new(AtomicBool::new(false)),
                saw_method_with_limits: Arc::new(AtomicBool::new(false)),
                return_bag_entries: 1,
            }),
        );
        assert!(
            render_view_with_request_and_values(
                &view("widget_args", json!({ "items": [1, 2, 3, 4, 5] })),
                &tight_expansion,
                values,
            )
            .is_err()
        );

        let mut values = ValueMap::new();
        values.insert(
            "widget".into(),
            Value::object(StaticWidget {
                saw_public_bag: Arc::new(AtomicBool::new(false)),
                saw_method_with_limits: Arc::new(AtomicBool::new(false)),
                return_bag_entries: 5,
            }),
        );
        assert!(
            render_view_with_request_and_values(
                &view("widget_field_bag", ()),
                &tight_expansion,
                values,
            )
            .is_err()
        );

        // 4. Depth > 128 rejection for ValueMap and AttributeBag (deep enough to verify iterative drop).
        let mut deep_map_values = ValueMap::new();
        deep_map_values.insert("payload".into(), deep_value_map(500));
        assert!(
            render_view_with_request_and_values(
                &view("plain", ()),
                &RequestContext::default(),
                deep_map_values,
            )
            .is_err()
        );

        let mut deep_bag_values = ValueMap::new();
        deep_bag_values.insert(
            "attributes".into(),
            Value::object(deep_attribute_bag(500)),
        );
        assert!(
            render_view_with_request_and_values(
                &view("bag_html", ()),
                &RequestContext::default(),
                deep_bag_values,
            )
            .is_err()
        );

        // 5. Oversized top-level AttributeBag (even all Null/Bool(false) entries) is pre-bounded.
        let mut null_attrs = Attributes::new();
        for index in 0..20 {
            null_attrs.insert(
                format!("data-n{index}"),
                if index % 2 == 0 {
                    AttributeValue::Null
                } else {
                    AttributeValue::Bool(false)
                },
            );
        }
        let mut oversized_values = ValueMap::new();
        oversized_values.insert(
            "attributes".into(),
            Value::object(AttributeBag::new(null_attrs)),
        );
        assert!(
            render_view_with_request_and_values(&view("bag_html", ()), &tight_expansion, oversized_values)
                .is_err()
        );
    })
    .await;

    // 6. Evaluator::configured binds AttributeBag in direct Environment::render and meters
    //    to_html_bounded / attributes_map even for Null/Bool(false) entries and local budgets.
    let loader = MemoryLoader::new()
        .view("bag_html", "<div {{ attributes }}></div>")
        .view("bag_all", "{{ attributes.all().len() }}")
        .view("helper_bag", "<div {{ make_bag().merge({}) }}></div>")
        .view(
            "repeat_all",
            "@foreach(_ in [1, 2, 3]){{ attributes.all().len() }}@endforeach",
        );
    let env = Environment::builder(loader)
        .options(Options {
            limits: Limits {
                expansion: 4,
                ..Limits::default()
            },
            ..Options::default()
        })
        .helper(
            "make_bag",
            Arc::new(|_| {
                let mut attrs = Attributes::new();
                for index in 0..6 {
                    attrs.insert(format!("data-h{index}"), AttributeValue::Bool(false));
                }
                Ok(Value::object(AttributeBag::new(attrs)))
            }),
        )
        .build();

    let mut null_attrs = Attributes::new();
    for index in 0..6 {
        null_attrs.insert(format!("data-k{index}"), AttributeValue::Null);
    }
    let mut data = ValueMap::new();
    data.insert(
        "attributes".into(),
        Value::object(AttributeBag::new(null_attrs)),
    );
    assert!(env.render("bag_html", data.clone()).is_err());
    assert!(env.render("bag_all", data).is_err());
    assert!(env.render("helper_bag", ValueMap::new()).is_err());

    // Local (non-shared) budget allows repeating a 3-entry bag.all() under expansion=4,
    // whereas an explicit shared budget accumulates expansion across calls and rejects it.
    let mut small_attrs = Attributes::new();
    for index in 0..3 {
        small_attrs.insert(format!("data-s{index}"), AttributeValue::Text("ok".into()));
    }
    let mut small_data = ValueMap::new();
    small_data.insert(
        "attributes".into(),
        Value::object(AttributeBag::new(small_attrs)),
    );
    assert_eq!(env.render("repeat_all", small_data.clone()).unwrap(), "333");
    let shared_req = RequestContext {
        budget: Some(RenderBudget::new(Limits {
            expansion: 4,
            ..Limits::default()
        })),
        ..Default::default()
    };
    assert!(
        env.render_layers("repeat_all", [small_data], &shared_req, None)
            .is_err()
    );
}

#[test]
fn render_read_only_binds_attribute_bags_and_static_objects_to_active_limits() {
    // 1. Tight work limit with a 50,000-byte Bool(false) key on read-only "<div {{ attributes }}></div>".
    let loader = MemoryLoader::new().view("bag_html", "<div {{ attributes }}></div>");
    let work_env = Environment::builder(loader).work_limit(1_000).build();
    let mut big_false_key = Attributes::new();
    big_false_key.insert("a".repeat(50_000), AttributeValue::Bool(false));
    let mut data = ValueMap::new();
    data.insert(
        "attributes".into(),
        Value::object(AttributeBag::new(big_false_key)),
    );
    let err = work_env.render("bag_html", data).unwrap_err();
    assert!(
        err.message.contains("render work limit exceeded"),
        "expected work limit error, got: {err}"
    );

    // 2. Limits { output: 16 } with a 4 MiB attribute value fails in attribute HTML writer
    //    before allocating the full 4 MiB HTML string.
    let loader = MemoryLoader::new().view("bag_html", "<div {{ attributes }}></div>");
    let output_env = Environment::builder(loader)
        .options(Options {
            limits: Limits {
                output: 16,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let mut huge_value = Attributes::new();
    huge_value.insert(
        "data-big".into(),
        AttributeValue::Text("x".repeat(4 * 1024 * 1024)),
    );
    let mut data = ValueMap::new();
    data.insert(
        "attributes".into(),
        Value::object(AttributeBag::new(huge_value)),
    );
    let err = output_env.render("bag_html", data).unwrap_err();
    assert!(
        err.message
            .contains("render output limit exceeded while writing attributes"),
        "expected AttributeOutput error, got: {err}"
    );

    // 3. Limits { expansion: 4 } on read-only "{{ attributes.nested }}" with 1,000 nested entries.
    let loader = MemoryLoader::new().view("nested", "{{ attributes.nested }}");
    let expansion_env = Environment::builder(loader)
        .options(Options {
            limits: Limits {
                expansion: 4,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let mut inner = Attributes::new();
    for index in 0..1_000 {
        inner.insert(format!("k{index}"), AttributeValue::Integer(index));
    }
    let mut outer = Attributes::new();
    outer.insert("nested".into(), AttributeValue::Array(inner));
    let mut data = ValueMap::new();
    data.insert("attributes".into(), Value::object(AttributeBag::new(outer)));
    let err = expansion_env.render("nested", data).unwrap_err();
    assert!(
        err.message.contains("collection expansion limit exceeded"),
        "expected expansion limit error, got: {err}"
    );

    // 4. Read-only "{{ widget.bag }}" via StaticObject enforces expansion and output limits.
    let loader = MemoryLoader::new().view("widget_bag", "{{ widget.bag }}");
    let widget_expansion_env = Environment::builder(loader.clone())
        .options(Options {
            limits: Limits {
                expansion: 4,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let widget_value = oxblade::value::__rebind_static_value(Value::object(StaticWidget {
        saw_public_bag: Arc::new(AtomicBool::new(false)),
        saw_method_with_limits: Arc::new(AtomicBool::new(false)),
        return_bag_entries: 5,
    }))
    .unwrap();
    let mut data = ValueMap::new();
    data.insert("widget".into(), widget_value);
    let err = widget_expansion_env.render("widget_bag", data).unwrap_err();
    assert!(
        err.message.contains("collection expansion limit exceeded"),
        "expected expansion limit error via StaticObject, got: {err}"
    );

    let widget_output_env = Environment::builder(loader)
        .options(Options {
            limits: Limits {
                output: 16,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let widget_value = oxblade::value::__rebind_static_value(Value::object(StaticWidget {
        saw_public_bag: Arc::new(AtomicBool::new(false)),
        saw_method_with_limits: Arc::new(AtomicBool::new(false)),
        return_bag_entries: 4,
    }))
    .unwrap();
    let mut data = ValueMap::new();
    data.insert("widget".into(), widget_value);
    let err = widget_output_env.render("widget_bag", data).unwrap_err();
    assert!(
        err.message
            .contains("render output limit exceeded while writing attributes"),
        "expected AttributeOutput error via StaticObject, got: {err}"
    );
}

#[derive(Debug)]
struct StaticRecord {
    return_bag_entries: usize,
}

impl Object<'static> for StaticRecord {
    fn type_name(&self) -> &'static str {
        "static record"
    }

    fn field(&self, name: &str) -> Option<Value<'static>> {
        match name {
            "too_deep" => Some(deep_value_map(200)),
            "attributes" => {
                let mut attrs = Attributes::new();
                for index in 0..self.return_bag_entries {
                    attrs.insert(
                        format!("data-r{index}"),
                        AttributeValue::Text(format!("v{index}")),
                    );
                }
                Some(Value::object(AttributeBag::new(attrs)))
            }
            _ => None,
        }
    }
}

#[tokio::test]
async fn rejected_owned_data_propagates_without_swallowing_or_null_coercion() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/data_get_deep.blade.html",
        "{{ php::data_get(widget, 'too_deep.child', 'swallowed') }}",
    );
    write(
        root.path(),
        "resources/views/pluck_deep.blade.html",
        "{{ json([widget].pluck('too_deep')) }}",
    );
    write(
        root.path(),
        "resources/views/array_column_deep.blade.html",
        "{{ json(php::array_column([widget], 'too_deep')) }}",
    );
    write(
        root.path(),
        "resources/views/where_deep.blade.html",
        "{{ [widget].where('too_deep', '!=', 1).len() }}",
    );
    write(
        root.path(),
        "resources/views/set_attrs_rejected.blade.html",
        "<div {{ attributes.set_attributes(widget) }}></div>",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();

    app.scope(async || {
        for view_name in [
            "data_get_deep",
            "pluck_deep",
            "array_column_deep",
            "where_deep",
        ] {
            let mut values = ValueMap::new();
            values.insert(
                "widget".into(),
                Value::object(StaticRecord {
                    return_bag_entries: 1,
                }),
            );
            let err = render_view_with_request_and_values(
                &view(view_name, ()),
                &RequestContext::default(),
                values,
            )
            .unwrap_err();
            assert!(
                err.to_string()
                    .contains("owned render data depth limit exceeded"),
                "{view_name} should propagate owned depth error, got: {err}"
            );
        }

        // attributes.set_attributes(widget) with a rejected `attributes` field propagates expansion error.
        let tight_expansion = RequestContext {
            budget: Some(RenderBudget::new(Limits {
                expansion: 4,
                ..Limits::default()
            })),
            ..Default::default()
        };
        let mut values = ValueMap::new();
        values.insert("attributes".into(), Value::object(AttributeBag::default()));
        values.insert(
            "widget".into(),
            Value::object(StaticRecord {
                return_bag_entries: 5,
            }),
        );
        let err = render_view_with_request_and_values(
            &view("set_attrs_rejected", ()),
            &tight_expansion,
            values,
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("collection expansion limit exceeded"),
            "set_attributes should propagate rejected attributes field error, got: {err}"
        );
    })
    .await;

    // json(items) with an oversized AttributeBag inside a list must propagate expansion error,
    // not coerce the rejected element to JSON null.
    let loader = MemoryLoader::new().view("json_items", "{{ json(items) }}");
    let env = Environment::builder(loader)
        .options(Options {
            limits: Limits {
                expansion: 3,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let mut big_attrs = Attributes::new();
    for index in 0..5 {
        big_attrs.insert(
            format!("data-i{index}"),
            AttributeValue::Text(format!("v{index}")),
        );
    }
    let mut data = ValueMap::new();
    data.insert(
        "items".into(),
        Value::List(vec![Value::object(AttributeBag::new(big_attrs))]),
    );
    let err = env.render("json_items", data).unwrap_err();
    assert!(
        err.message.contains("collection expansion limit exceeded"),
        "json(items) should propagate expansion error for oversized bag, got: {err}"
    );

    // Direct library::function("php::data_get", ...) uses CallLimits::default() (work: None)
    // and must still propagate RejectedOwnedData instead of returning the default.
    let static_record = oxblade::value::__rebind_static_value(Value::object(StaticRecord {
        return_bag_entries: 1,
    }))
    .unwrap();
    let err = oxblade::library::function(
        "php::data_get",
        vec![
            Arg::Value(static_record),
            Arg::Value(Value::string("too_deep.child")),
            Arg::Value(Value::string("swallowed")),
        ],
    )
    .expect("php::data_get is registered")
    .unwrap_err();
    assert!(
        err.message
            .contains("owned render data depth limit exceeded"),
        "direct php::data_get should propagate owned depth error, got: {err}"
    );
}

#[test]
fn deep_values_discard_iteratively_on_2mib_stack_for_early_errors_and_helpers() {
    let handle = std::thread::Builder::new()
        .name("deep-value-2mib".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            const DEPTH: usize = 100_000;

            // 1. Outside an app context: early error before dispatch must not overflow on drop.
            let mut outside_values = ValueMap::new();
            outside_values.insert("payload".into(), deep_value_map(DEPTH));
            let err = render_view_with_request_and_values(
                &view("missing", ()),
                &RequestContext::default(),
                outside_values,
            )
            .unwrap_err();
            assert!(
                err.to_string()
                    .contains("owned render data depth limit exceeded"),
                "unexpected error outside app context: {err}"
            );

            // 2. Inside an app context: missing view, syntax error, existing view, deep bag,
            //    and custom helper returning a 100,000-deep Value.
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let root = tempfile::tempdir().unwrap();
                write(
                    root.path(),
                    "resources/views/plain.blade.html",
                    "{{ payload }}",
                );
                write(
                    root.path(),
                    "resources/views/broken.blade.html",
                    "{{ @if( }}",
                );
                write(
                    root.path(),
                    "resources/views/helper_deep.blade.html",
                    "{{ make_deep() }}",
                );
                write(
                    root.path(),
                    "resources/views/bag_html.blade.html",
                    "<div {{ attributes }}></div>",
                );

                let app = Application::configure()
                    .for_testing(root.path())
                    .with_providers(|providers| {
                        providers.add(BladeServiceProvider::new(|_| {
                            BladeEngine::new()
                                .helper("make_deep", Arc::new(|_| Ok(deep_value_map(DEPTH))))
                        }));
                    })
                    .create();

                app.scope(async || {
                    for view_name in ["does_not_exist", "broken", "plain"] {
                        let mut values = ValueMap::new();
                        values.insert("payload".into(), deep_value_map(DEPTH));
                        assert!(
                            render_view_with_request_and_values(
                                &view(view_name, ()),
                                &RequestContext::default(),
                                values,
                            )
                            .is_err(),
                            "{view_name} must reject 100,000-deep value without stack overflow"
                        );
                    }

                    let mut bag_values = ValueMap::new();
                    bag_values.insert(
                        "attributes".into(),
                        Value::object(deep_attribute_bag(DEPTH)),
                    );
                    assert!(
                        render_view_with_request_and_values(
                            &view("bag_html", ()),
                            &RequestContext::default(),
                            bag_values,
                        )
                        .is_err(),
                        "100,000-deep AttributeBag must be rejected without stack overflow"
                    );

                    // Custom helper returning a 100,000-deep Value must iteratively discard on error.
                    let err = render_view_with_request(
                        &view("helper_deep", ()),
                        &RequestContext::default(),
                    )
                    .unwrap_err();
                    assert!(
                        err.to_string()
                            .contains("owned render data depth limit exceeded"),
                        "helper returning deep value should fail cleanly, got: {err}"
                    );
                })
                .await;
            });
        })
        .unwrap();
    handle.join().unwrap();
}
