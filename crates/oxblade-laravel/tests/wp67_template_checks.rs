#![allow(missing_docs, clippy::unwrap_used)]
#![cfg(feature = "check")]

use std::{
    fs,
    sync::{Arc, Mutex},
};

use laravel::{
    Application,
    config::{Config, Env},
    foundation::ServiceProvider,
    testing::MakesConsoleRequests,
};
use oxblade::check::{DiagnosticKind, Fix, HtmlAttributeValue};
use oxblade_laravel::{BladeEngine, BladeServiceProvider, check, register_blade_extensions};

struct WirePackage;

impl ServiceProvider for WirePackage {
    fn config(&self, config: &mut Config, _env: &Env) {
        register_blade_extensions(config, |builder, _| {
            builder.template_check(|cx| {
                if cx.view_name() != "livewire.counter" && cx.view_name() != "pkg::widget" {
                    return;
                }
                for &attr in cx.html_attributes() {
                    if attr.name == "wire:click" {
                        if let Some(HtmlAttributeValue::Literal { raw, span }) = attr.value
                            && raw != "increment"
                        {
                            cx.error(
                                "pkg-unknown-action",
                                span,
                                format!("unknown action `{raw}` on `{}`", cx.view_name()),
                            )
                            .note("allowed actions: `increment`")
                            .fix(Fix {
                                span,
                                replacement: "increment".into(),
                            });
                        }
                    } else if (attr.name == "wire:model" || attr.name.starts_with("wire:model."))
                        && let Some(HtmlAttributeValue::Literal { raw, span }) = attr.value
                    {
                        if raw == "role" {
                            cx.error("pkg-locked-property", span, "property `role` is locked")
                                .note("locked properties cannot be updated from the client");
                        } else if raw != "title" {
                            cx.error(
                                "pkg-unknown-property",
                                span,
                                format!("unknown property `{raw}`"),
                            );
                        }
                    }
                }
            })
        });
    }
}

#[tokio::test]
async fn package_template_check_validates_static_attributes_in_blade_check() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    let pkg_views = root.path().join("pkg-views");
    fs::create_dir_all(views.join("livewire")).unwrap();
    fs::create_dir_all(&pkg_views).unwrap();

    // Clean template: valid literals, dynamic expressions, comments, verbatim, script.
    fs::write(
        views.join("livewire/counter.blade.html"),
        concat!(
            r#"{{-- <button wire:click="bogus"> --}}"#,
            r#"<!-- <button wire:click="bogus"> -->"#,
            r#"@verbatim <button wire:click="bogus"> @endverbatim"#,
            r#"<script>const html = '<button wire:click="bogus">';</script>"#,
            r#"<button @if(active) wire:click="increment" @endif wire:click="{{ dynamic_action }}">+</button>"#,
            r#"<input wire:model.live="title" wire:model="items.{{ idx }}.name">"#,
        ),
    )
    .unwrap();
    fs::write(
        pkg_views.join("widget.blade.html"),
        r#"<button wire:click="increment">Go</button>"#,
    )
    .unwrap();
    // Unrelated view with arbitrary wire:* attributes is ignored by the package check.
    fs::write(
        views.join("other.blade.html"),
        r#"<button wire:click="anything">Other</button>"#,
    )
    .unwrap();

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(WirePackage);
            providers.add(BladeServiceProvider::new({
                let pkg_views = pkg_views.clone();
                move |_| BladeEngine::new().namespace("pkg", pkg_views.clone())
            }));
        })
        .create();

    app.command("blade:check").await.assert_successful();

    // Now introduce an unknown action and a locked property.
    fs::write(
        views.join("livewire/counter.blade.html"),
        concat!(
            "<button wire:click=\"incement\">+</button>\n",
            "<input wire:model=\"role\">\n",
        ),
    )
    .unwrap();

    let output = app.command("blade:check").await;
    output.assert_exit_code(1);
    let rendered = output.output();
    assert!(
        rendered.contains("unknown action `incement` on `livewire.counter`"),
        "{rendered}"
    );
    assert!(
        rendered.contains("allowed actions: `increment`"),
        "{rendered}"
    );
    assert!(rendered.contains("use `increment`"), "{rendered}");
    assert!(rendered.contains("property `role` is locked"), "{rendered}");
    assert!(
        rendered.contains("locked properties cannot be updated"),
        "{rendered}"
    );

    // Verify spans, JSON output, and exact diagnostic codes through `check(&app)`.
    let engine = app.resolve::<BladeEngine>().await;
    let result = check(&app)
        .namespace("pkg", pkg_views)
        .engine(&engine)
        .run()
        .unwrap();
    assert!(!result.is_clean());
    let codes: Vec<_> = result
        .report
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.kind,
                d.code,
                d.span.slice(result.sources.source(d.span.file).unwrap()),
            )
        })
        .collect();
    assert_eq!(
        codes,
        vec![
            (
                DiagnosticKind::Error,
                "pkg-unknown-action",
                Some("incement")
            ),
            (DiagnosticKind::Error, "pkg-locked-property", Some("role")),
        ]
    );
    let json = result.report.to_json(&result.sources);
    assert_eq!(json["diagnostics"][0]["location"]["line"], 1);
    assert_eq!(json["diagnostics"][1]["location"]["line"], 2);
}

#[tokio::test]
async fn engine_and_blade_check_hooks_run_in_order_once_per_view() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(views.join("livewire")).unwrap();
    fs::write(
        views.join("host.blade.html"),
        r#"@include('livewire.panel')@include('livewire.panel')"#,
    )
    .unwrap();
    fs::write(
        views.join("livewire/panel.blade.html"),
        r#"<div data-hook="ok">Hi</div>"#,
    )
    .unwrap();

    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let order_engine = Arc::clone(&order);
    let order_check = Arc::clone(&order);

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let order_engine = Arc::clone(&order_engine);
            providers.add(BladeServiceProvider::new(move |_| {
                let order_engine = Arc::clone(&order_engine);
                BladeEngine::new().template_check(move |cx| {
                    if cx.view_name() == "livewire.panel" {
                        order_engine
                            .lock()
                            .unwrap()
                            .push(format!("engine:{}", cx.view_name()));
                        if let Some(attr) = cx.html_attributes().first() {
                            cx.warn("app-note", attr.name_span, "engine saw panel");
                        }
                    }
                })
            }));
        })
        .create();

    app.boot().await.unwrap();
    let engine = app.resolve::<BladeEngine>().await;
    let result = check(&app)
        .engine(&engine)
        .template_check(move |cx| {
            if cx.view_name() == "livewire.panel" {
                order_check
                    .lock()
                    .unwrap()
                    .push(format!("check:{}", cx.view_name()));
            }
        })
        .run()
        .unwrap();

    assert!(
        result.is_clean(),
        "warnings should keep check clean: {result}"
    );
    assert_eq!(
        *order.lock().unwrap(),
        vec![
            "engine:livewire.panel".to_owned(),
            "check:livewire.panel".to_owned(),
        ]
    );
    assert_eq!(result.report.diagnostics.len(), 1);
    assert_eq!(result.report.diagnostics[0].kind, DiagnosticKind::Warning);
    assert_eq!(result.report.diagnostics[0].code, "app-note");
}

#[tokio::test]
async fn duplicate_code_and_span_with_different_kinds_preserves_error_severity() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        r#"<button wire:click="bad">Go</button>"#,
    )
    .unwrap();

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    app.boot().await.unwrap();
    let engine = app.resolve::<BladeEngine>().await;

    let result = check(&app)
        .engine(&engine)
        .template_check(|cx| {
            for &attr in cx.html_attributes() {
                cx.warn("same-code", attr.name_span, "same message");
            }
        })
        .template_check(|cx| {
            for &attr in cx.html_attributes() {
                cx.error("same-code", attr.name_span, "same message");
            }
        })
        .run()
        .unwrap();

    assert!(!result.is_clean());
    assert_eq!(result.report.diagnostics.len(), 2);
    assert_eq!(result.report.diagnostics[0].kind, DiagnosticKind::Warning);
    assert_eq!(result.report.diagnostics[1].kind, DiagnosticKind::Error);
}
