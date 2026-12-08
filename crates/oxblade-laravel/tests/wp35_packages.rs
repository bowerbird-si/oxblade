#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    fs,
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
use oxblade::{extend::PrefixComponentRender, value::Value};
use oxblade_laravel::{
    BladeEngine, BladeExtensions, BladeServiceProvider, register_blade_extensions,
    try_register_blade_extensions,
};

struct Widgets {
    label: &'static str,
    builds: Arc<AtomicUsize>,
    fallible: bool,
}

impl ServiceProvider for Widgets {
    fn config(&self, config: &mut Config, _: &Env) {
        let label = self.label;
        let builds = Arc::clone(&self.builds);
        let configure = move |builder: BladeExtensions, config: &Config| {
            builds.fetch_add(1, Ordering::SeqCst);
            let name = config.app.name.clone();
            Ok(builder
                .component_prefix("widget", move |_, suffix, _, out| {
                    out.escaped(label)?;
                    out.raw(":")?;
                    out.escaped(suffix)?;
                    Ok(PrefixComponentRender::Direct)
                })
                .directive_fn("widget_label", move |_, out, _| out.escaped(label))?
                .block_directive_fn("widget_wrap", "endwidget_wrap", move |_, body, out, _| {
                    out.escaped(label)?;
                    out.raw(body.as_str())
                })?
                .helper("asset", Arc::new(move |_| Ok(Value::string(name.clone())))))
        };
        if self.fallible {
            try_register_blade_extensions(config, configure);
        } else {
            register_blade_extensions(config, move |builder, config| {
                configure(builder, config).unwrap()
            });
        }
    }
}

fn app(
    root: &tempfile::TempDir,
    builds: &Arc<AtomicUsize>,
    engine: fn() -> BladeEngine,
) -> Application {
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        "<x-widget-panel />|@widget_label()|{{ asset('app.css') }}",
    )
    .unwrap();

    Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| config.app.name = "Widgets app".to_owned())
        .with_providers({
            let builds = Arc::clone(builds);
            move |providers| {
                providers.add(Widgets {
                    label: "first",
                    builds: Arc::clone(&builds),
                    fallible: true,
                });
                providers.add(BladeServiceProvider::new(move |_| engine()));
                providers.add(Widgets {
                    label: "last",
                    builds,
                    fallible: false,
                });
            }
        })
        .create()
}

async fn render(app: &Application) -> String {
    app.scope(async || view("page", ()).render().unwrap().into_string())
        .await
}

#[tokio::test]
async fn package_extensions_build_once_in_provider_order_with_no_app_extension() {
    let root = tempfile::tempdir().unwrap();
    let builds = Arc::new(AtomicUsize::new(0));
    let app = app(&root, &builds, BladeEngine::new);
    assert_eq!(builds.load(Ordering::SeqCst), 0);
    app.boot().await.unwrap();
    assert_eq!(builds.load(Ordering::SeqCst), 2);
    for _ in 0..2 {
        assert_eq!(render(&app).await, "last:panel|last|Widgets app");
    }
    assert_eq!(builds.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn conflicting_fallible_registration_reports_the_error_at_boot() {
    struct ConflictingBlock;

    impl ServiceProvider for ConflictingBlock {
        fn config(&self, config: &mut Config, _: &Env) {
            try_register_blade_extensions(config, |builder, _| {
                builder.block_directive_fn_lazy("cache", "widget_label", |_, _, _, _| Ok(()))
            });
        }
    }

    let root = tempfile::tempdir().unwrap();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(Widgets {
                label: "first",
                builds: Arc::new(AtomicUsize::new(0)),
                fallible: false,
            });
            providers.add(ConflictingBlock);
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    let error = app.boot().await.unwrap_err();
    assert!(
        error.to_string().ends_with(
            "cannot register block directive `@cache`: closing name `@widget_label` is already a directive"
        ),
        "{error}"
    );
}

#[tokio::test]
async fn application_registrations_override_packages() {
    let root = tempfile::tempdir().unwrap();
    let builds = Arc::new(AtomicUsize::new(0));
    let app = app(&root, &builds, || {
        BladeEngine::new()
            .component_prefix("widget", |_, suffix, _, out| {
                out.escaped(suffix)?;
                Ok(PrefixComponentRender::Direct)
            })
            .helper("asset", Arc::new(|_| Ok(Value::string("app helper"))))
            .extend(|builder| builder.directive("widget_label", "app directive").unwrap())
    });
    assert_eq!(render(&app).await, "panel|app directive|app helper");
    assert_eq!(builds.load(Ordering::SeqCst), 2);
}

#[derive(serde::Serialize, oxblade::Shape, oxblade::View)]
#[view("page")]
struct Page {
    title: String,
}

#[tokio::test]
async fn check_resolves_package_prefix_without_a_view_file() {
    let root = tempfile::tempdir().unwrap();
    let builds = Arc::new(AtomicUsize::new(0));
    let app = app(&root, &builds, BladeEngine::new);
    fs::write(
        root.path().join("resources/views/page.blade.html"),
        "<x-widget-panel />",
    )
    .unwrap();
    app.command("blade:check").await.assert_successful();
}

#[tokio::test]
async fn check_uses_the_app_prefix_instead_of_a_shadowed_view_contract() {
    let root = tempfile::tempdir().unwrap();
    let builds = Arc::new(AtomicUsize::new(0));
    let app = app(&root, &builds, || {
        BladeEngine::new().extend(|builder| {
            builder.component_prefix("badge", |_, _, _, _| Ok(PrefixComponentRender::Direct))
        })
    });
    let views = root.path().join("resources/views");
    let components = views.join("components");
    fs::create_dir(&components).unwrap();
    fs::write(
        components.join("badge-green.blade.html"),
        "@props(id: i64){{ id }}",
    )
    .unwrap();
    fs::write(
        views.join("page.blade.html"),
        r#"<x-badge-green id="custom"><x-slot:title>{{ title }}</x-slot:title></x-badge-green>"#,
    )
    .unwrap();
    app.command("blade:check").await.assert_successful();
}

#[tokio::test]
async fn package_and_app_block_directives_follow_provider_order() {
    let root = tempfile::tempdir().unwrap();
    let builds = Arc::new(AtomicUsize::new(0));
    let app = app(&root, &builds, || {
        BladeEngine::new().extend(|builder| {
            builder
                .block_directive_fn("app_wrap", "endapp_wrap", |_, body, out, _| {
                    out.raw("[")?;
                    out.raw(body.as_str())?;
                    out.raw("]")
                })
                .unwrap()
        })
    });
    fs::write(
        root.path().join("resources/views/page.blade.html"),
        "@app_wrap()@widget_wrap()<b/>@endwidget_wrap\n@endapp_wrap",
    )
    .unwrap();
    assert_eq!(render(&app).await, "[last<b/>]");
    assert_eq!(builds.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn package_precompiler_with_context_sees_app_tag_namespaces_and_opener_source() {
    struct HookedPackage {
        precompiler_runs: Arc<AtomicUsize>,
    }

    impl ServiceProvider for HookedPackage {
        fn config(&self, config: &mut Config, _: &Env) {
            let runs = Arc::clone(&self.precompiler_runs);
            try_register_blade_extensions(config, move |builder: BladeExtensions, _| {
                let runs = Arc::clone(&runs);
                Ok(builder
                    .tag_namespace("pkg", "hook")?
                    .precompiler_with_context_and_registration(
                        oxblade::region::Registration::new("test.pkg.precompiler", "1"),
                        move |source, ctx| {
                            runs.fetch_add(1, Ordering::SeqCst);
                            let mut out = source.to_owned();
                            for (ns, prefix) in ctx.tag_namespaces() {
                                if prefix == "hook" {
                                    out = out.replace(
                                        &format!("<{ns}:item"),
                                        &format!("<{ns}:item checked=\"{ns}\""),
                                    );
                                }
                            }
                            out
                        },
                    )
                    .component_prefix("hook", |_, suffix, cx, out| {
                        let opener = cx.opener().expect("template tag should provide opener");
                        let checked = match cx.attributes().get("checked") {
                            Some(oxblade::attributes::AttributeValue::Text(text)) => text.as_str(),
                            _ => "unchecked",
                        };
                        out.escaped(&format!(
                            "[{suffix}:{}:{}:{checked}]",
                            opener.source_name(),
                            opener.namespace().unwrap_or("none"),
                        ))?;
                        Ok(PrefixComponentRender::Direct)
                    }))
            });
        }
    }

    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        "<pkg:item /><blade-only:item /><x-hook-item />",
    )
    .unwrap();

    let runs = Arc::new(AtomicUsize::new(0));
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers({
            let runs = Arc::clone(&runs);
            move |providers| {
                providers.add(HookedPackage {
                    precompiler_runs: runs,
                });
                providers.add(BladeServiceProvider::new(|_| {
                    BladeEngine::new()
                        .tag_namespace("blade-only", "hook")
                        .unwrap()
                }));
            }
        })
        .create();

    let expected = "[item:pkg:item:pkg:pkg][item:blade-only:item:blade-only:blade-only][item:x-hook-item:none:unchecked]";
    assert_eq!(render(&app).await, expected);
    assert_eq!(render(&app).await, expected);
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}
