#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use laravel::{
    Application,
    config::{Config, Env},
    foundation::ServiceProvider,
    testing::MakesConsoleRequests,
    view::view,
};
use oxblade::{
    check::Signature,
    error::{Error, ErrorKind},
    extend::PrefixComponentRender,
    shape::TypeDesc,
    value::Value,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider, register_blade_extensions, routes};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("page")]
struct Page {
    title: String,
}

#[derive(Serialize, oxblade::Shape)]
struct Created {
    value: String,
}

#[derive(Serialize, oxblade::Shape)]
struct Composed {
    value: i64,
}

#[derive(Deserialize, oxblade::Shape)]
struct Exact {
    count: i64,
}

#[oxblade::component("widget-exact")]
impl Exact {
    fn template() -> &'static str {
        "{{ count }}"
    }
}

struct Widgets(Arc<AtomicUsize>);

impl ServiceProvider for Widgets {
    fn config(&self, config: &mut Config, _: &Env) {
        let calls = Arc::clone(&self.0);
        register_blade_extensions(config, move |builder, _| {
            let calls = Arc::clone(&calls);
            builder
                .component(Exact::OXBLADE_COMPONENT)
                .alias_component("widget-exact", "widget-alias")
                .alias_component("aliased-view", "widget-view")
                .component_prefix("widget", |_, suffix, _, out| {
                    out.escaped(suffix)?;
                    Ok(PrefixComponentRender::Direct)
                })
                .component_prefix("widget-wide", |_, suffix, _, out| {
                    out.escaped(suffix)?;
                    Ok(PrefixComponentRender::Direct)
                })
                .directive_fn_with_signature(
                    "widget_label",
                    move |args, out, _| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        out.escaped(args.string(0)?)
                    },
                    Signature::new(vec![TypeDesc::String], TypeDesc::Null),
                )
                .unwrap()
                .block_directive_fn_with_signature(
                    "widget_wrap",
                    "endwidget_wrap",
                    |args, body, out, _| {
                        out.escaped(args.string(0)?)?;
                        out.raw(body.as_str())
                    },
                    Signature::new(vec![TypeDesc::String], TypeDesc::Null),
                )
                .unwrap()
                .block_directive_fn_lazy_with_signature(
                    "widget_lazy",
                    "endwidget_lazy",
                    |_, _, out, _| out.raw("hit"),
                    Signature::new(vec![TypeDesc::String], TypeDesc::Null),
                )
                .unwrap()
                .helper_with_signature(
                    "widget_add",
                    Arc::new(|args| {
                        if let [value] = args
                            && let Some(value) = value.as_str()
                        {
                            return Ok(Value::string(value.to_owned()));
                        }
                        Err(Error::new(ErrorKind::Render, "expected one string", None))
                    }),
                    Signature::new(vec![TypeDesc::String], TypeDesc::String),
                )
                .helper_with_signature(
                    "widget_identity",
                    Arc::new(|args| {
                        if let [value] = args {
                            return Ok(value.clone());
                        }
                        Err(Error::new(ErrorKind::Render, "expected one argument", None))
                    }),
                    Signature::new(vec![TypeDesc::Int], TypeDesc::Int),
                )
                .alias_include("partial", "show_partial")
                .unwrap()
                .creator(["partial"], |_| Created {
                    value: "temporary".into(),
                })
                .composer(["partial"], |_| Composed { value: 41 })
        });
    }
}

fn write(root: &Path, name: &str, text: &str) {
    let path = root
        .join("resources/views")
        .join(format!("{name}.blade.html"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn increment<'a>(args: &[Value<'a>], step: i64) -> oxblade::error::Result<Value<'a>> {
    if let [value] = args
        && let Value::Int(value) = value.scalar()
    {
        return Ok(Value::Int(value + step));
    }
    Err(Error::new(ErrorKind::Render, "expected one integer", None))
}

async fn destination() -> &'static str {
    "ok"
}

fn app(root: &Path, debug: bool, calls: Arc<AtomicUsize>) -> Application {
    Application::configure()
        .for_testing(root)
        .with_config(move |config, _| config.app.debug = debug)
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/destination", destination);
            });
        })
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new()
                    .routes(routes! { "destination.show" => destination })
                    .extend(|builder| {
                        builder
                            .directive_helper("orphan_directive", true)
                            .unwrap()
                            .helper_with_signature(
                                "widget_add",
                                Arc::new(|args| increment(args, 2)),
                                Signature::new(vec![TypeDesc::Int], TypeDesc::Int),
                            )
                    })
            }));
            providers.add(Widgets(calls));
        })
        .create()
}

#[tokio::test]
async fn checks_effective_package_registrations_and_nested_callback_scopes() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let app = app(root.path(), false, Arc::clone(&calls));
    write(
        root.path(),
        "page",
        concat!(
            "<x-widget-exact :count=\"3\"><x-slot:title>{{ title }}</x-slot:title></x-widget-exact>|",
            "<x-dynamic-component component=\"widget-alias\" count=\"4\" />|",
            "<x-widget-view count=\"5\" />|",
            "<x-widget-wide-panel />|",
            "<x-dynamic-component :component=\"'widget-wide-panel'\" />|",
            "@widget_label(title)|{{ widget_add(3) + widget_identity(1) }}|",
            "{{ action('destination', None, false) }}|",
            "@include('partial', {value: false})|@show_partial({value: 'supplied'})",
        ),
    );
    write(root.path(), "aliased-view", "@props(count: i64){{ count }}");
    write(
        root.path(),
        "components/widget-wide-panel",
        "@props(required: i64){{ required }}",
    );
    write(root.path(), "partial", "@props(value: i64){{ value + 1 }}");

    app.command("blade:check").await.assert_successful();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    app.scope(async || {
        assert_eq!(
            view("page", json!({"title": "Label"}))
                .render()
                .unwrap()
                .as_str(),
            "3|4|5|panel|panel|Label|6|/destination|42|42"
        );
    })
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn package_block_signatures_match_the_render_path() {
    for (source, diagnostic) in [
        ("@widget_wrap(title)<b>{{ title }}</b>@endwidget_wrap", None),
        (
            "@widget_wrap(7)<b>{{ title }}</b>@endwidget_wrap",
            Some("argument-type"),
        ),
        (
            "@widget_wrap()<b>{{ title }}</b>@endwidget_wrap",
            Some("argument-count"),
        ),
        (
            "@widget_wrap(title){{ missing }}@endwidget_wrap",
            Some("missing"),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "page", source);
        let app = app(root.path(), false, Arc::default());
        let command = app.command("blade:check").await;
        if let Some(diagnostic) = diagnostic {
            command.assert_failed();
            command.assert_output_contains(diagnostic);
        } else {
            command.assert_successful();
        }
        app.scope(async || {
            let rendered = view("page", json!({"title": "<label>"})).render();
            if diagnostic.is_some() {
                assert!(rendered.is_err(), "{source}");
            } else {
                assert_eq!(
                    rendered.unwrap().as_str(),
                    "&lt;label&gt;<b>&lt;label&gt;</b>"
                );
            }
        })
        .await;
    }
}

#[tokio::test]
async fn checker_visits_skipped_package_block_arguments_and_body() {
    let root = tempfile::tempdir().unwrap();
    let app = app(root.path(), false, Arc::default());
    write(
        root.path(),
        "page",
        "@widget_lazy(7){{ missing_in_lazy_body }}@endwidget_lazy",
    );
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("argument-type");
    command.assert_output_contains("missing_in_lazy_body");
    app.scope(async || {
        assert_eq!(
            view("page", json!({"title": "Label"}))
                .render()
                .unwrap()
                .as_str(),
            "hit"
        );
    })
    .await;
}

#[tokio::test]
async fn rejects_arguments_and_invalid_prefix_candidates() {
    let root = tempfile::tempdir().unwrap();
    let app = app(root.path(), false, Arc::default());
    write(root.path(), "aliased-view", "@props(count: i64){{ count }}");
    write(
        root.path(),
        "page",
        concat!(
            "<x-widget-exact />",
            "<x-dynamic-component component=\"widget-alias\" :count=\"title\" />",
            "<x-widget-view />",
            "<x-widget- />",
            "<x-widgetwide />",
            "@widget_label(1)@widget_label(){{ widget_add(title) }}",
            "@orphan_directive()",
        ),
    );
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("widget-exact");
    command.assert_output_contains("widget-alias");
    command.assert_output_contains("widget-view");
    command.assert_output_contains("widgetwide");
    command.assert_output_contains("widget-");
    command.assert_output_contains("widget_label");
    command.assert_output_contains("argument-type");
    command.assert_output_contains("unknown-directive-helper");
}

#[tokio::test]
async fn debug_policy_and_helper_types_apply_to_untyped_views() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page", "{{ title }}");
    write(
        root.path(),
        "untyped",
        concat!(
            "{{ runtime_title }}",
            "@dump(not_evaluated())",
            "@vite('app.css', true)",
            "{{ secure_url('/topics', true, true) }}",
            "{{ action('show', {}, 'false') }}",
            "{{ auth('staff').check(1) }}",
            "{{ auth().missing() }}",
        ),
    );

    let app = app(root.path(), false, Arc::default());
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("debug-directive");
    command.assert_output_contains("untyped-view-data");
    command.assert_output_contains("argument-type");
    command.assert_output_contains("argument-count");
    command.assert_output_contains("unknown-method");
    command.assert_output_contains("unknown-route-handler");
    command.assert_output_missing("unknown helper `not_evaluated`");
}

#[tokio::test]
async fn checks_vite_entries_with_the_optional_build_directory() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "page", "{{ title }}");
    write(
        root.path(),
        "assets",
        "@vite('app.js', 'custom')@vite(['app.js'], 'custom'){{ vite(['app.js'], 'custom') }}",
    );
    fs::create_dir_all(root.path().join("public/custom")).unwrap();
    fs::write(
        root.path().join("public/custom/manifest.json"),
        r#"{"app.js": {"file":"custom-app.js"}}"#,
    )
    .unwrap();
    let app = app(root.path(), false, Arc::default());
    app.command("blade:check").await.assert_successful();
    app.scope(async || {
        let assets = view("assets", ()).render().unwrap().into_string();
        assert_eq!(
            assets.matches("src=\"/custom/custom-app.js\"").count(),
            3,
            "{assets}"
        );
    })
    .await;
}

#[test]
fn adapter_dispatch_and_checker_agree() {
    use oxblade::check::Checker;
    use std::collections::BTreeSet;

    let source = include_str!("../src/helpers.rs");
    let mut registered: BTreeSet<_> = source
        .split(".helper(")
        .skip(1)
        .map(|registration| {
            registration
                .trim_start()
                .strip_prefix('"')
                .unwrap()
                .split('"')
                .next()
                .unwrap()
        })
        .collect();
    assert!(source.contains(".authentication("));
    assert!(source.contains(".authorization("));
    registered.extend(["@auth", "@can"]);
    let checked = Checker::adapter_helper_names().iter().copied().collect();
    assert_eq!(registered, checked);
}
