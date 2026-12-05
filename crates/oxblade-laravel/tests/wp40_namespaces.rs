#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use laravel::{
    Application,
    config::{Config, Env},
    foundation::ServiceProvider,
    testing::{MakesConsoleRequests, MakesHttpRequests},
    view::view,
};
use oxblade::extend::PrefixComponentRender;
use oxblade_laravel::{BladeEngine, BladeServiceProvider, register_blade_extensions};

struct Widgets;

impl ServiceProvider for Widgets {
    fn config(&self, config: &mut Config, _: &Env) {
        register_blade_extensions(config, |builder, _| {
            builder
                .tag_namespace("widgets", "widget")
                .unwrap()
                .component_prefix("widget", |name, _, context, out| {
                    out.escaped(name)?;
                    out.raw(":")?;
                    out.escaped(&context.request().environment)?;
                    Ok(PrefixComponentRender::Direct)
                })
        });
    }
}

#[derive(serde::Serialize, oxblade::Shape, oxblade::View)]
#[view("page")]
struct Page {}

#[tokio::test]
async fn adapter_mirrors_registration_and_checker_parses_package_tags() {
    assert!(BladeEngine::new().tag_namespace("x", "widget").is_err());
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        "<widgets:one />|<app-widget:two />|<x-widget-one />",
    )
    .unwrap();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new()
                    .tag_namespace("app-widget", "widget")
                    .unwrap()
            }));
            providers.add(Widgets);
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/", || async { view("page", ()) });
            });
        })
        .create();
    let actual = app
        .scope(async || view("page", ()).render().unwrap().into_string())
        .await;
    assert_eq!(
        actual,
        "widget-one:testing|widget-two:testing|widget-one:testing"
    );
    app.get("/")
        .await
        .assert_ok()
        .assert_see("widget-one:testing|widget-two:testing|widget-one:testing");

    app.command("blade:check").await.assert_successful();
    fs::write(
        views.join("page.blade.html"),
        r#"<widgets:one :count="missing_field" />"#,
    )
    .unwrap();
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("missing_field");
}

#[tokio::test]
async fn finder_cache_separates_namespace_registrations_for_the_same_view() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    let source = "<wire:counter />|<x-one-counter />";
    fs::write(views.join("page.blade.html"), source).unwrap();
    let registration = Arc::new(AtomicU8::new(0));
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers({
            let registration = Arc::clone(&registration);
            move |providers| {
                let registration = Arc::clone(&registration);
                providers.add(BladeServiceProvider::new(move |_| {
                    let registration = Arc::clone(&registration);
                    BladeEngine::new()
                        .component_prefix("one", |name, _, _, out| {
                            out.escaped(name)?;
                            Ok(PrefixComponentRender::Direct)
                        })
                        .component_prefix("two", |name, _, _, out| {
                            out.escaped(name)?;
                            Ok(PrefixComponentRender::Direct)
                        })
                        .extend(move |builder| match registration.load(Ordering::Relaxed) {
                            1 => builder.tag_namespace("wire", "one").unwrap(),
                            2 => builder.tag_namespace("wire", "two").unwrap(),
                            3 => builder
                                .tag_namespace("wire", "one")
                                .unwrap()
                                .without_component_tags(),
                            4 => builder.without_component_tags(),
                            _ => builder,
                        })
                }));
            }
        })
        .create();

    for (mode, expected) in [
        (0, "<wire:counter />|one-counter"),
        (1, "one-counter|one-counter"),
        (2, "two-counter|one-counter"),
        (3, source),
        (4, source),
        (1, "one-counter|one-counter"),
        (0, "<wire:counter />|one-counter"),
    ] {
        registration.store(mode, Ordering::Relaxed);
        let actual = app
            .scope(async || view("page", ()).render().unwrap().into_string())
            .await;
        assert_eq!(actual, expected, "registration mode {mode}");
    }
}
