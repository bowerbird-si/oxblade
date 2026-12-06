#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use laravel::{Application, testing::MakesConsoleRequests, view::view};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider, EachFallback, exists, first, fragments, fragments_if, nest,
    render_each, render_sections, render_unless, render_when, routes,
};
use serde::Serialize;
use serde_json::json;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("article")]
struct Article {
    heading: String,
}

#[derive(Serialize, oxblade::Shape)]
struct Created {
    created: String,
}

#[derive(Serialize, oxblade::Shape)]
struct Composed {
    summary: String,
}

struct Nested(usize);

impl Serialize for Nested {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0.checked_sub(1) {
            Some(child) => [Self(child)].serialize(serializer),
            None => "<First>".serialize(serializer),
        }
    }
}

#[test]
fn typed_view_model_and_override_preserve_their_contextual_limit() {
    #[derive(Serialize, oxblade::Shape)]
    struct DepthView {
        value: serde_json::Value,
    }

    // Do not register this test-only model with the workspace view checker.
    impl oxblade::View for DepthView {
        const NAME: &'static str = "typed-depth";
    }

    let deep = || {
        (0..129).fold(serde_json::Value::Null, |value, _| {
            serde_json::Value::Array(vec![value])
        })
    };
    let assert_depth = |error: laravel::Error, expected| {
        let error = error.downcast_ref::<oxblade::error::Error>().unwrap();
        assert_eq!(error.kind, oxblade::error::ErrorKind::Limit);
        assert_eq!(
            error.limit_kind(),
            Some(oxblade::error::LimitKind::NestingDepth)
        );
        assert_eq!(error.message, expected);
    };
    assert_depth(
        oxblade_laravel::prepare_view(DepthView { value: deep() })
            .err()
            .unwrap(),
        "view 'typed-depth': could not serialize model: view JSON data depth limit exceeded",
    );
    assert_depth(
        oxblade_laravel::prepare_view(DepthView {
            value: serde_json::Value::Null,
        })
        .unwrap()
        .with("field at stage:alt", deep())
        .err()
        .unwrap(),
        "view 'typed-depth': could not serialize override 'field at stage:alt': view JSON data depth limit exceeded",
    );
}

#[tokio::test]
async fn adapter_uses_finder_layers_and_request_facts_for_view_operations() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "before:@section('title', title)@fragment('one'){{ title }}@endfragment/@fragment('two'){{ shared }}-{{ auth().id() }}@endfragment:after",
    );
    write(
        root.path(),
        "extra/views/item.blade.html",
        "second location",
    );
    write(
        root.path(),
        "extra/priority/item.blade.html",
        "{{ shared }}@context('tenant')/{{ value }}@endcontext",
    );
    write(
        root.path(),
        "resources/views/finder.blade.html",
        "@include('item')",
    );
    write(
        root.path(),
        "resources/views/row.blade.html",
        "{{ key }}={{ item }}:{{ shared }};",
    );
    write(
        root.path(),
        "resources/views/parent.blade.html",
        "<main>{{ child }}</main>",
    );
    write(root.path(), "resources/views/plain.html", "plain HTML");
    write(
        root.path(),
        "resources/views/article.blade.html",
        "{{ heading }}",
    );
    write(root.path(), "outside/external.blade.html", "Outside");
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new()
                    .location("extra/priority")
                    .location("extra/views")
                    .catalogue_view("external::external", "Outside")
            }));
        })
        .with_views(|views, _| {
            views
                .share("shared", "default")
                .namespace("external", "outside");
        })
        .create();
    app.scope(async || {
        laravel::view::share("shared", "request");
        laravel::view::share("auth_user", json!({"id": 29}));
        laravel::context::add("tenant", "app");
        assert!(exists("external::external"));
        assert!(!exists("absent"));
        let error = fragments(&view("plain.html", ()), Some(&["part"])).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not rendered by the Blade engine")
        );
        #[derive(Serialize)]
        struct FirstData {
            title: Nested,
        }

        let page = first(&["absent", "page"], FirstData { title: Nested(0) }).unwrap();
        let error = first(&["page"], FirstData { title: Nested(140) }).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("view JSON data depth limit exceeded"),
            "{error}"
        );
        let error = error.downcast_ref::<oxblade::error::Error>().unwrap();
        assert_eq!(
            error.limit_kind(),
            Some(oxblade::error::LimitKind::NestingDepth)
        );
        assert_eq!(
            fragments(&page, Some(&["two", "one", "one"]))
                .unwrap()
                .as_str(),
            "request-29&lt;First&gt;&lt;First&gt;"
        );
        assert_eq!(
            fragments(&page, None).unwrap().as_str(),
            "&lt;First&gt;request-29"
        );
        assert_eq!(
            fragments_if(false, &page, Some(&["two"])).unwrap().as_str(),
            "before:&lt;First&gt;/request-29:after"
        );
        let sections = render_sections(&page).unwrap();
        assert_eq!(sections[0].0, "title");
        assert_eq!(sections[0].1.as_str(), "&lt;First&gt;");
        assert!(
            render_when(false, &view("missing", ()))
                .unwrap()
                .as_str()
                .is_empty()
        );
        assert_eq!(
            render_unless(false, &view("finder", ())).unwrap().as_str(),
            "request/app"
        );
        let child = view("row", json!({"key": "x", "item": "<one>"}));
        let parent = nest(view("parent", ()), "child", &child).unwrap();
        assert_eq!(
            parent.render().unwrap().as_str(),
            "<main>x=&lt;one&gt;:request;</main>"
        );
        assert_eq!(
            render_each("row", json!([4, 5]), "item", None)
                .unwrap()
                .as_str(),
            "0=4:request;1=5:request;"
        );
        assert_eq!(
            render_each(
                "row",
                json!([]),
                "item",
                Some(EachFallback::Html(laravel::view::Html::raw(
                    "<em>empty</em>"
                )))
            )
            .unwrap()
            .as_str(),
            "<em>empty</em>"
        );
    })
    .await;
    app.command("blade:cache").await.assert_successful();
    app.command("blade:check").await.assert_successful();
}

#[tokio::test]
async fn registered_creators_composers_and_directives_are_reused_by_the_checker() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/article.blade.html",
        "@article",
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let provider_count = Arc::clone(&calls);
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(move |providers| {
            let count = Arc::clone(&provider_count);
            providers.add(BladeServiceProvider::new(move |_| {
                let count = Arc::clone(&count);
                BladeEngine::new().extend(move |builder| {
                    let count = Arc::clone(&count);
                    builder
                        .directive("article", "{{ heading }}:{{ summary }}")
                        .unwrap()
                        .creator(["article"], |data| Created {
                            created: format!(
                                "{} created",
                                data.get("heading")
                                    .and_then(|value| value.display().ok())
                                    .unwrap_or_default()
                            ),
                        })
                        .composer(["article"], move |data| Composed {
                            summary: format!(
                                "{} composed {}",
                                data.get("created")
                                    .and_then(|value| value.display().ok())
                                    .unwrap_or_default(),
                                count.fetch_add(1, Ordering::SeqCst)
                            ),
                        })
                })
            }));
        })
        .create();
    app.scope(async || {
        let view = oxblade_laravel::view(Article {
            heading: "Story".into(),
        })
        .unwrap();
        assert_eq!(
            view.render().unwrap().as_str(),
            "Story:Story created composed 0"
        );
        assert_eq!(
            view.render().unwrap().as_str(),
            "Story:Story created composed 1"
        );
    })
    .await;
    app.command("blade:check").await.assert_successful();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

async fn destination() -> &'static str {
    "ok"
}

#[tokio::test]
async fn adapter_urls_auth_and_vite_use_framework_context() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/article.blade.html",
        "{{ heading }}",
    );
    write(
        root.path(),
        "resources/views/urls.blade.html",
        "{{ secure_url('/topics?sort=recent', ['Å /']) }}|{{ secure_url('http://elsewhere.test/') }}|{{ action('destination', {page: 2}, false) }}|{{ auth('staff').user().name }}|{{ auth('absent').guest() }}",
    );
    write(
        root.path(),
        "resources/views/url-parity.blade.html",
        include_str!("../../../conformance/cases/wp23/urls-auth/template.blade.html"),
    );
    write(
        root.path(),
        "resources/views/vite.blade.html",
        "@vite('app.js')\n@vite(['app.js'], 'custom')\n@vite('app.js', 'custom')\n@viteReactRefresh",
    );
    write(
        root.path(),
        "public/build/manifest.json",
        r#"{"app.js": {"file":"assets/app.js","integrity":"sha256-example"}}"#,
    );
    write(
        root.path(),
        "public/custom/manifest.json",
        r#"{"app.js": {"file":"custom-app.js","css":["custom.css"]}}"#,
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.app.url = "http://example.test:8090".into();
            config.app.debug = true;
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/destination", destination);
            });
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().routes(routes! { "destination.show" => destination })
            }));
        })
        .create();
    app.scope(async || {
        laravel::view::share("auth_user", json!({"staff": {"name": "Member"}}));
        assert_eq!(view("urls", ()).render().unwrap().as_str(),
            "https://example.test:8090/topics/%C3%85%20%2F?sort=recent|http://elsewhere.test/|/destination?page=2|Member|true");
        laravel::view::share("auth_user", json!({"id": 29}));
        assert_eq!(
            view("url-parity", ()).render().unwrap().as_str(),
            include_str!("../../../conformance/cases/wp23/urls-auth/expected.html"),
        );
        laravel::view::use_csp_nonce("nonce-value");
        let assets = view("vite", ()).render().unwrap().into_string();
        assert!(assets.contains("/build/assets/app.js"), "{assets}");
        assert!(assets.contains("integrity=\"sha256-example\""), "{assets}");
        assert!(assets.contains("/custom/custom.css"), "{assets}");
        assert_eq!(assets.matches("src=\"/custom/custom-app.js\"").count(), 2, "{assets}");
        assert!(assets.contains("nonce=\"nonce-value\""), "{assets}");
        assert!(!assets.contains("RefreshRuntime"), "{assets}");
        write(root.path(), "public/hot", "http://localhost:5173\n");
        let hot = view("vite", ()).render().unwrap().into_string();
        assert!(hot.contains("http://localhost:5173/@vite/client"), "{hot}");
        assert!(hot.contains("http://localhost:5173/@react-refresh"), "{hot}");
        assert!(hot.contains("nonce=\"nonce-value\""), "{hot}");
        assert!(hot.contains("laravel:restarted"), "{hot}");
    }).await;
}

#[tokio::test]
async fn framework_debug_profile_controls_dump_and_die() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/dump.blade.html",
        "@dump('<data>')after",
    );
    write(
        root.path(),
        "resources/views/dd.blade.html",
        "first\n@dd('stop')after",
    );
    write(
        root.path(),
        "resources/views/article.blade.html",
        "@dump(heading){{ heading }}",
    );
    let app = |debug| {
        Application::configure()
            .for_testing(root.path())
            .with_config(move |config, _| config.app.debug = debug)
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            })
            .create()
    };
    let prod = app(false);
    prod.command("blade:check").await.assert_failed();
    prod.scope(async || {
        assert_eq!(view("dump", ()).render().unwrap().as_str(), "after");
        assert_eq!(view("dd", ()).render().unwrap().as_str(), "first\nafter");
    })
    .await;
    let debug = app(true);
    debug.command("blade:check").await.assert_successful();
    debug
        .scope(async || {
            let dump = view("dump", ()).render().unwrap();
            assert_eq!(
                dump.as_str(),
                "<pre class=\"oxblade-dump\">&quot;&lt;data&gt;&quot;</pre>after"
            );
            let error = view("dd", ()).render().unwrap_err();
            let error = error
                .downcast_ref::<laravel::view::TemplateError>()
                .unwrap();
            assert_eq!(error.line_number(), Some(2));
            assert!(error.to_string().contains("@dd stopped rendering"));
        })
        .await;
}

#[cfg(feature = "mail")]
#[tokio::test]
async fn strip_tags_returns_plain_data_in_an_html_echo() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        r#"<div title="{{ mail::strip_tags(value) }}"></div>"#,
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    app.scope(async || {
        for value in ["A & B", "double \"quote\"", "single 'quote'", "雪 & \""] {
            let html = view("page", json!({"value": value})).render().unwrap();
            assert_eq!(
                html.as_str(),
                format!("<div title=\"{}\"></div>", oxblade::encode::e(value))
            );
        }
    })
    .await;
}

#[tokio::test]
async fn repeated_collections_and_trusted_fallback_respect_engine_limits() {
    use laravel::view::Html;
    use oxblade::engine::{Limits, Options};

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/row.blade.html", "{{ item }}");
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().options(Options {
                    limits: Limits {
                        expansion: 2,
                        output: 16,
                        ..Limits::default()
                    },
                    ..Options::default()
                })
            }));
        })
        .create();
    app.scope(async || {
        for size in 0..=4 {
            let result = render_each("row", json!(vec!["x"; size]), "item", None);
            if size <= 2 {
                assert_eq!(result.unwrap().as_str(), "x".repeat(size));
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("collection expansion limit")
                );
            }
        }
        for size in [0, 1, 16, 17, 1000] {
            let markup = "x".repeat(size);
            let result = render_each(
                "row",
                json!([]),
                "item",
                Some(EachFallback::Html(Html::raw(markup.clone()))),
            );
            if size <= 16 {
                assert_eq!(result.unwrap().as_str(), markup);
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("output limit exceeded")
                );
            }
        }
    })
    .await;
}

#[tokio::test]
async fn trusted_fallback_keeps_the_legacy_adapter_output_ceiling() {
    use laravel::view::Html;
    use oxblade::engine::{Limits, Options};

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/row.blade.html", "{{ item }}");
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
        let output = render_each(
            "row",
            json!([]),
            "item",
            Some(EachFallback::Html(Html::raw("12345"))),
        );
        assert_eq!(output.unwrap().as_str(), "12345");

        let error = render_each("row", json!(["12345"]), "item", None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("output limit exceeded"), "{error}");
    })
    .await;
}
