#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    error::Error as _,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use laravel::{
    Application,
    config::{Config, Env},
    foundation::ServiceProvider,
    view::{Engine, Html, Template, TemplateError, View, share, view},
};
use oxblade::{
    engine::{Limits, Options, RenderBudget, RenderState, RequestContext},
    error::{Error, ErrorKind},
    extend::PrefixComponentRender,
};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider, RenderedView, register_blade_extensions,
    render_view_with_request,
};
use serde_json::json;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join("resources/views").join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn html(text: impl Into<String>) -> RenderedView {
    RenderedView::Html(Html::raw(text))
}

fn request(limits: Limits) -> RequestContext<'static> {
    RequestContext::default()
        .with_budget(RenderBudget::new(limits).with_render_state(RenderState::new()))
}

fn blade_error(error: laravel::Error) -> Error {
    error
        .downcast_ref::<TemplateError>()
        .unwrap()
        .source()
        .unwrap()
        .downcast_ref::<Error>()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn direct_prefix_nested_views_match_include_stack_and_once_semantics() {
    let root = tempfile::tempdir().unwrap();
    let page = concat!(
        "<early>@stack('scripts','empty')</early>",
        "@push('scripts'){{ 'A' }}@endpush\n@prepend('scripts'){{ 'X' }}@endprepend\n",
        "CHILD|CHILD",
        "@push('scripts'){{ 'C' }}@endpush\n",
        "<stack>@stack('scripts')</stack>",
        "@push('scripts'){{ 'late' }}@endpush",
    );
    let child = concat!(
        "<child>@once(){{ 'once' }}@endonce\n",
        "@push('scripts'){{ 'B' }}@endpush\n@prepend('scripts'){{ 'Y' }}@endprepend\n",
        "@pushOnce('scripts','one'){{ 'O' }}@endpushOnce\n",
        "GRANDCHILD</child>",
    );
    for (name, body) in [
        ("page.blade.html", page.replace("CHILD", "<widget:child />")),
        (
            "include.blade.html",
            page.replace("CHILD", "@include('included')"),
        ),
        (
            "child.blade.html",
            child.replace("GRANDCHILD", "<widget:grandchild />"),
        ),
        (
            "included.blade.html",
            child.replace("GRANDCHILD", "@include('grandchild')"),
        ),
    ] {
        write(root.path(), name, &body);
    }
    write(
        root.path(),
        "grandchild.blade.html",
        "@push('scripts'){{ 'G' }}@endpush\n<grandchild/>",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new()
                    .component_prefix("widget", |_, name, cx, out| {
                        render_view_with_request(&view(name, ()), cx.request())
                            .map_err(blade_error)?
                            .write_to(out)?;
                        Ok(PrefixComponentRender::Direct)
                    })
                    .tag_namespace("widget", "widget")
                    .unwrap()
            }));
        })
        .create();

    app.scope(async || {
        let expected = view("include", ()).render().unwrap();
        assert_eq!(
            expected.as_str(),
            "<early>empty</early><child>once<grandchild/></child>|<child><grandchild/></child><stack>YYXACBOBGG</stack>"
        );
        let explicit = request(Limits::default());
        let nested = render_view_with_request(&view("page", ()), &explicit).unwrap();
        assert_eq!(nested, RenderedView::Html(expected));

        // A grandchild is the third active view even though Blade was entered three times.
        let shallow = request(Limits::default().with_depth(2));
        let error = render_view_with_request(&view("page", ()), &shallow).unwrap_err();
        assert_eq!(blade_error(error).kind, ErrorKind::Limit);

        // A subsequent ordinary render and its children do not join the explicit state.
        let regular = view("page", ()).render().unwrap();
        assert!(regular.as_str().contains("<child>once<grandchild/></child>|<child>once"));
        assert!(regular.as_str().ends_with("<stack>XAC</stack>"));
    })
    .await;
}

struct WidgetPackage;

impl ServiceProvider for WidgetPackage {
    fn config(&self, config: &mut Config, _: &Env) {
        register_blade_extensions(config, |builder, _| {
            #[derive(serde::Serialize, oxblade::Shape)]
            struct Created {
                heading: String,
            }
            #[derive(serde::Serialize, oxblade::Shape)]
            struct Composed {
                summary: String,
            }

            builder
                .creator(["widgets::card"], |data| Created {
                    heading: data.get("title").unwrap().display().unwrap(),
                })
                .composer(["widgets::card"], |data| Composed {
                    summary: format!(
                        "{} composed",
                        data.get("heading").unwrap().display().unwrap()
                    ),
                })
        });
    }
}

#[tokio::test]
async fn keeps_laravel_finder_data_and_package_view_hooks() {
    let root = tempfile::tempdir().unwrap();
    let package = tempfile::tempdir().unwrap();
    fs::write(package.path().join("card.blade.html"), "package fallback").unwrap();
    write(
        root.path(),
        "vendor/widgets/card.blade.html",
        "@fragment('body'){{ app_shared }}|{{ request_shared }}|{{ summary }}|{{ badge }}@endfragment",
    );

    let namespace = package.path().to_owned();
    let app = Application::configure()
        .for_testing(root.path())
        .with_views(|views, _| {
            views.share("app_shared", "global");
        })
        .with_providers(move |providers| {
            providers.add(WidgetPackage);
            let namespace = namespace.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                BladeEngine::new().namespace("widgets", namespace.clone())
            }));
        })
        .create();

    app.scope(async || {
        share("request_shared", "request");
        let view = view("widgets::card", json!({"title": "<Card>"}))
            .with_html("badge", Html::raw("<b/>"))
            .fragment("body");
        let normal = view.render().unwrap();
        assert_eq!(normal.as_str(), "global|request|&lt;Card&gt; composed|<b/>");
        assert_eq!(
            render_view_with_request(&view, &request(Limits::default())).unwrap(),
            RenderedView::Html(normal)
        );
    })
    .await;
}

#[tokio::test]
async fn spends_shared_allowance_but_cannot_exceed_the_adapter_ceiling() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "short.blade.html", "AB");
    write(root.path(), "long.blade.html", "ABCDE");
    let app = Application::configure()
        .for_testing(root.path())
        .with_views(|views, _| {
            views.engine(
                "blade.html",
                BladeEngine::new()
                    .options(Options::default().with_limits(Limits::default().with_output(4))),
            );
        })
        .create();

    app.scope(async || {
        let explicit = request(Limits::default().with_output(10));
        let budget = explicit.budget.as_ref().unwrap();
        let short = view("short", ());
        assert_eq!(
            render_view_with_request(&short, &explicit).unwrap(),
            html("AB")
        );
        assert_eq!(budget.remaining_output(), 8);
        let error = render_view_with_request(&view("long", ()), &explicit).unwrap_err();
        assert_eq!(blade_error(error).kind, ErrorKind::Limit);

        let explicit = request(Limits::default().with_output(3));
        assert_eq!(
            render_view_with_request(&short, &explicit).unwrap(),
            html("AB")
        );
        let error = render_view_with_request(&short, &explicit).unwrap_err();
        assert_eq!(blade_error(error).kind, ErrorKind::Limit);
        assert_eq!(short.render().unwrap().as_str(), "AB");
    })
    .await;
}

#[tokio::test]
async fn plain_text_is_untrusted_in_an_html_parent() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "page.blade.html",
        "<x-child-plain />|<x-child-rich />",
    );
    write(root.path(), "plain.txt", "{{ label }}");
    write(root.path(), "rich.blade.html", "<em>{{ label }}</em>");
    let app = Application::configure()
        .for_testing(root.path())
        .with_views(|views, _| {
            views.engine(
                "blade.html",
                BladeEngine::new().component_prefix("child", |_, name, cx, out| {
                    let child = match name {
                        "plain" => "plain.txt",
                        _ => "rich",
                    };
                    render_view_with_request(&view(child, json!({"label": "<i>&"})), cx.request())
                        .map_err(blade_error)?
                        .write_to(out)?;
                    Ok(PrefixComponentRender::Direct)
                }),
            );
            views.engine(
                "txt",
                BladeEngine::new().extend(|builder| builder.plain_text(true)),
            );
        })
        .create();

    app.scope(async || {
        let explicit = request(Limits::default());
        assert_eq!(
            render_view_with_request(&view("plain.txt", json!({"label": "<i>&"})), &explicit,)
                .unwrap(),
            RenderedView::PlainText("<i>&".into())
        );
        assert_eq!(
            render_view_with_request(&view("page", ()), &explicit).unwrap(),
            html("&lt;i&gt;&amp;|<em>&lt;i&gt;&amp;</em>")
        );
    })
    .await;
}

// Model a Laravel hook that renders the same name before dispatching to Blade.
struct ReentrantEngine {
    html: BladeEngine,
    text: BladeEngine,
}

impl Engine for ReentrantEngine {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        let data = template.data_layers().view;
        let plain = data["plain"].as_bool().unwrap();
        if data["outer"].as_bool().unwrap() {
            let inner = view(
                template.name(),
                json!({"plain": !plain, "outer": false, "label": "<inner>"}),
            )
            .render()?;
            assert_eq!(
                inner.as_str(),
                if plain { "&lt;inner&gt;" } else { "<inner>" }
            );
            if data.get("skip_outer_blade") == Some(&json!(true)) {
                return Ok(Html::raw("<other-engine/>"));
            }
        }
        let blade = if plain { &self.text } else { &self.html };
        blade.render(template)
    }
}

async fn check_same_name_reentry(plain: bool, expected: RenderedView, output_len: usize) {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "child.blade.html", "{{ label }}");
    let app = Application::configure()
        .for_testing(root.path())
        .with_views(|views, _| {
            views.engine(
                "blade.html",
                ReentrantEngine {
                    html: BladeEngine::new(),
                    text: BladeEngine::new().extend(|builder| builder.plain_text(true)),
                },
            );
        })
        .create();

    app.scope(async || {
        let explicit = request(Limits::default().with_output(64));
        let outer = view(
            "child",
            json!({"plain": plain, "outer": true, "label": "<outer>"}),
        );
        assert_eq!(
            render_view_with_request(&outer, &explicit).unwrap(),
            expected
        );
        let budget = explicit.budget.as_ref().unwrap();
        assert_eq!(budget.remaining_output(), 64 - output_len);

        // A successful ordinary inner Blade render cannot vouch for a non-Blade result.
        let other = view(
            "child",
            json!({"plain": plain, "outer": true, "skip_outer_blade": true}),
        );
        let error = render_view_with_request(&other, &explicit).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("was not rendered by the Blade engine")
        );
        assert_eq!(budget.remaining_output(), 64 - output_len);
    })
    .await;
}

#[tokio::test]
async fn same_name_plain_text_reentry_does_not_replace_the_intended_html() {
    check_same_name_reentry(false, html("&lt;outer&gt;"), "&lt;outer&gt;".len()).await;
}

#[tokio::test]
async fn same_name_html_reentry_does_not_upgrade_the_intended_plain_text() {
    check_same_name_reentry(
        true,
        RenderedView::PlainText("<outer>".into()),
        "<outer>".len(),
    )
    .await;
}

struct SameViewEngine {
    original: Arc<View>,
    inside: AtomicBool,
    html: BladeEngine,
    text: BladeEngine,
}

impl Engine for SameViewEngine {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        if self.inside.swap(true, Ordering::Relaxed) {
            return self.text.render(template);
        }
        let inner = self.original.render();
        self.inside.store(false, Ordering::Relaxed);
        assert_eq!(inner?.as_str(), "<label>");
        self.html.render(template)
    }
}

#[tokio::test]
async fn reentering_the_same_borrowed_view_cannot_claim_the_explicit_invocation() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "child.blade.html", "{{ label }}");
    let original = Arc::new(view("child", json!({"label": "<label>"})));
    let shared = Arc::clone(&original);
    let app = Application::configure()
        .for_testing(root.path())
        .with_views(move |views, _| {
            views.engine(
                "blade.html",
                SameViewEngine {
                    original: Arc::clone(&shared),
                    inside: AtomicBool::new(false),
                    html: BladeEngine::new(),
                    text: BladeEngine::new().extend(|builder| builder.plain_text(true)),
                },
            );
        })
        .create();

    app.scope(async || {
        let explicit = request(Limits::default().with_output(64));
        let result = render_view_with_request(&original, &explicit).unwrap();
        assert_eq!(result, html("&lt;label&gt;"));
        assert_eq!(
            explicit.budget.as_ref().unwrap().remaining_output(),
            64 - "&lt;label&gt;".len()
        );
    })
    .await;
}

struct ReplacingEngine {
    blade: BladeEngine,
}

impl Engine for ReplacingEngine {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        let _ = self.blade.render(template)?;
        let replacement = template.data_layers().view["replacement"].as_str().unwrap();
        Ok(Html::raw(replacement))
    }
}

#[tokio::test]
async fn a_registered_engine_can_replace_or_suppress_the_blade_return() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "child.blade.html", "<intermediate/>");
    let app = Application::configure()
        .for_testing(root.path())
        .with_views(|views, _| {
            views.engine(
                "blade.html",
                ReplacingEngine {
                    blade: BladeEngine::new(),
                },
            );
        })
        .create();

    app.scope(async || {
        for replacement in ["<fallback/>", ""] {
            let outer = view("child", json!({"replacement": replacement}));
            assert_eq!(outer.render().unwrap().as_str(), replacement);
            let error = render_view_with_request(&outer, &request(Limits::default())).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("replaced the explicit Blade render result")
            );
        }
    })
    .await;
}

#[tokio::test]
async fn recursive_directive_render_hits_depth_limit_before_stack_overflow() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page.blade.html", "[@again]");

    struct Again;

    impl ServiceProvider for Again {
        fn config(&self, config: &mut laravel::config::Config, _: &laravel::config::Env) {
            register_blade_extensions(config, |builder, _| {
                builder
                    .directive_fn("again", |_args, out, cx| {
                        let child = view("page", ());
                        let rendered =
                            render_view_with_request(&child, cx.request()).map_err(|error| {
                                Error::new(ErrorKind::Render, error.to_string(), None)
                            })?;
                        match rendered {
                            RenderedView::Html(html) => out.raw(html.as_str())?,
                            RenderedView::PlainText(text) => out.escaped(&text)?,
                        }
                        Ok(())
                    })
                    .expect("directive")
            });
        }
    }

    for depth in [24, 32, 64] {
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(move |providers| {
                providers.add(Again);
                providers.add(BladeServiceProvider::new(move |_| {
                    BladeEngine::new().options(
                        Options::default().with_limits(Limits::default().with_depth(depth)),
                    )
                }));
            })
            .create();

        app.scope(async || {
            let error = view("page", ()).render().unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("view render depth limit exceeded"),
                "depth={depth}: {error}"
            );
        })
        .await;
    }
}
