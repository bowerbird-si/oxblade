//! Tests for an optional feature; empty when the feature is off.
#![cfg(feature = "mail")]
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.

use std::{error::Error as _, fs, path::Path};

use laravel::{
    Application,
    mail::{self, Message},
    view::{Html, view},
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider, markdown_mail};
use serde_json::{Value, json};

const FIXTURES: &str = include_str!("../../../conformance/mail/fixtures.json");

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn assert_bytes(name: &str, format: &str, actual: &str, expected: &str) {
    let divergence = actual
        .bytes()
        .zip(expected.bytes())
        .position(|(actual, expected)| actual != expected);
    if divergence.is_none() && actual.len() == expected.len() {
        return;
    }
    let byte = divergence.unwrap_or(actual.len().min(expected.len()));
    let line = expected.bytes().take(byte).filter(|&b| b == b'\n').count();
    let excerpt = |body: &str| {
        body.lines()
            .skip(line.saturating_sub(1))
            .take(3)
            .collect::<Vec<_>>()
            .join("\n")
    };
    panic!(
        "{name} {format} differs at byte {byte}, line {}\nactual:   {:?}\nexpected: {:?}",
        line + 1,
        excerpt(actual),
        excerpt(expected),
    );
}

#[tokio::test]
async fn markdown_mail_matches_laravel_in_both_formats() {
    let fixtures: Value = serde_json::from_str(FIXTURES).unwrap();
    let messages = fixtures["messages"].as_object().unwrap();
    let sources = [
        (
            "components",
            include_str!("../../../conformance/mail/views/components.blade.html"),
        ),
        (
            "custom-head",
            include_str!("../../../conformance/mail/views/custom-head.blade.html"),
        ),
        (
            "custom-theme",
            include_str!("../../../conformance/mail/views/custom-theme.blade.html"),
        ),
        (
            "layout-empty",
            include_str!("../../../conformance/mail/views/layout-empty.blade.html"),
        ),
        (
            "message",
            include_str!("../../../conformance/mail/views/message.blade.html"),
        ),
        (
            "published-theme",
            include_str!("../../../conformance/mail/views/published-theme.blade.html"),
        ),
    ];
    assert_eq!(messages.len(), sources.len());

    for (name, source) in sources {
        let fixture = &messages[name];
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "resources/views/message.blade.html", source);
        if matches!(name, "message" | "published-theme") {
            write(
                root.path(),
                "resources/views/vendor/mail/html/footer.blade.html",
                include_str!("../../../conformance/mail/overrides/html/footer.blade.html"),
            );
            write(
                root.path(),
                "resources/views/vendor/mail/text/footer.blade.html",
                include_str!("../../../conformance/mail/overrides/text/footer.blade.html"),
            );
        }
        let app = Application::configure()
            .for_testing(root.path())
            .with_config(|config, _| {
                config.app.name = "Oxblade & Co.".into();
            })
            .with_env("APP_URL", "http://localhost")
            .with_views(|views, _| {
                views.share("app_locale", "en_US");
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            })
            .create();
        app.scope(async || {
            let mut data = json!({
                "title": "Review \"Café\" & <details>",
                "url": "https://example.test/?q=café&view=details#section",
            });
            let body = fixtures["markdown"]["body"]["input"].as_str().unwrap();
            let assert_mail = |label, data: &Value| {
                let mut view = view("message", data).with_html("body", Html::raw(body));
                if let Some(css) = fixture["theme"].as_str() {
                    view = view.with_html("__oxblade_mail_theme", Html::raw(css));
                }
                let email = mail::render(markdown_mail(Message::new(), view))
                    .unwrap_or_else(|error| panic!("{label}: {error:?}"));
                assert_bytes(
                    label,
                    "HTML",
                    email.html().unwrap(),
                    fixture["html_expected"].as_str().unwrap(),
                );
                assert_bytes(
                    label,
                    "text",
                    email.text().unwrap(),
                    fixture["text_expected"].as_str().unwrap(),
                );
            };

            assert_mail(name, &data);
            if name == "published-theme" {
                data["app_name"] = json!("A view-local name");
                assert_mail("published-theme with a view-local app_name", &data);
            }
        })
        .await;
    }
}

#[tokio::test]
async fn css_inlining_spends_the_remaining_mail_render_budget() {
    use oxblade::engine::{Limits, Options};
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/message.blade.html",
        "<x-mail::layout />",
    );
    write(
        root.path(),
        "resources/views/vendor/mail/html/layout.blade.html",
        &"<p>x</p>".repeat(32),
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().options(Options {
                    limits: Limits {
                        output: 1_000,
                        ..Limits::default()
                    },
                    ..Options::default()
                })
            }));
        })
        .create();
    app.scope(async || {
        let minimal = view("message", ()).with_html("__oxblade_mail_theme", Html::raw(""));
        assert!(minimal.render().unwrap().as_str().contains("<html>"));
        let css = format!("p {{ font-family: {}; }}", "test".repeat(50));
        let expanded = view("message", ()).with_html("__oxblade_mail_theme", Html::raw(css));
        let error = expanded.render().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("mail finalization limit exceeded")
        );
        let engine_error = error
            .downcast_ref::<laravel::view::TemplateError>()
            .unwrap()
            .source()
            .unwrap()
            .downcast_ref::<oxblade::error::Error>()
            .unwrap();
        assert_eq!(engine_error.kind, oxblade::error::ErrorKind::Limit);
        assert_eq!(
            engine_error.limit_kind(),
            Some(oxblade::error::LimitKind::Output)
        );
        assert_eq!(engine_error.message, "mail finalization limit exceeded");
        assert_eq!(
            engine_error.message,
            oxblade_mail::LimitExceeded.to_string()
        );
        assert_eq!(engine_error.span, None);
    })
    .await;
}

#[tokio::test]
async fn ordinary_mail_keeps_legacy_output_with_extension_ceiling() {
    use oxblade::engine::{Limits, Options};

    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/message.blade.html",
        "<x-mail::layout />",
    );
    write(
        root.path(),
        "resources/views/vendor/mail/html/layout.blade.html",
        &"<p>x</p>".repeat(32),
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder.options(Options {
                        limits: Limits {
                            output: 1_000,
                            ..Limits::default()
                        },
                        ..Options::default()
                    })
                })
            }));
        })
        .create();
    app.scope(async || {
        let family = "test".repeat(50);
        let css = format!("p {{ font-family: {family}; }}");
        let html = view("message", ())
            .with_html("__oxblade_mail_theme", Html::raw(css))
            .render()
            .unwrap();
        let actual = html.as_str();
        assert_eq!(actual.len(), 7_558);
        let paragraph = format!("<p style=\"font-family: {family};\">x</p>");
        let expected = format!(
            concat!(
                "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.0 Transitional//EN\" ",
                "\"http://www.w3.org/TR/REC-html40/loose.dtd\">\n",
                "<html><body>\n{}\n</body></html>"
            ),
            [paragraph.as_str(); 32].join("\n")
        );
        assert_bytes(
            "ordinary mail with an extension ceiling",
            "HTML",
            actual,
            &expected,
        );
    })
    .await;
}

#[tokio::test]
async fn mail_finalization_respects_a_tighter_extension_ceiling_with_shared_budget() {
    use oxblade::engine::{Limits, Options, RenderBudget, RequestContext, SharedBudget};
    use oxblade_laravel::render_view_with_request;

    const CEILING: usize = 1_000;
    const ALLOWANCE: usize = 10_000;
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/message.blade.html",
        "<x-mail::layout />",
    );
    write(
        root.path(),
        "resources/views/vendor/mail/html/layout.blade.html",
        &"<p>x</p>".repeat(32),
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder.options(Options {
                        limits: Limits {
                            output: CEILING,
                            ..Limits::default()
                        },
                        ..Options::default()
                    })
                })
            }));
        })
        .create();
    app.scope(async || {
        let shared = SharedBudget::new(Limits {
            output: ALLOWANCE,
            ..Limits::default()
        });
        let mut request = RequestContext {
            budget: Some(RenderBudget::from_shared(&shared)),
            ..Default::default()
        };
        let minimal = view("message", ()).with_html("__oxblade_mail_theme", Html::raw(""));
        assert!(render_view_with_request(&minimal, &request).is_ok());

        let probe = RenderBudget::from_shared(&shared);
        let before = probe.remaining_output();
        request.budget = Some(probe.clone());
        let css = format!("p {{ font-family: {}; }}", "test".repeat(50));
        let expanded = view("message", ()).with_html("__oxblade_mail_theme", Html::raw(css));
        let Err(error) = render_view_with_request(&expanded, &request) else {
            panic!("mail finalization escaped the extension ceiling");
        };
        assert!(
            error
                .to_string()
                .contains("mail finalization limit exceeded"),
            "{error}"
        );
        let spent = before - probe.remaining_output();
        assert!((1..=CEILING).contains(&spent), "spent {spent} bytes");
    })
    .await;
}

#[tokio::test]
async fn realistic_mail_cost_is_within_recommended_margin() {
    use oxblade::engine::RECOMMENDED_WORK_LIMIT;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    };

    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/message.blade.html",
        concat!(
            "<x-mail::layout>@foreach(row in rows)",
            "<p>{{ row }} {{ description.before('\\n') }} {{ description.trim() }}</p>",
            "@endforeach</x-mail::layout>"
        ),
    );
    let allowance = Arc::new(AtomicUsize::new(RECOMMENDED_WORK_LIMIT));
    let configure = Arc::clone(&allowance);
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(move |_| {
                let allowance = Arc::clone(&configure);
                BladeEngine::new()
                    .extend(move |builder| builder.work_limit(allowance.load(Relaxed)))
            }));
        })
        .create();
    app.scope(async || {
        let data = json!({
            "rows": (0..128).collect::<Vec<_>>(),
            "description": format!("Ready\n{}", "Release notes. ".repeat(128)),
        });
        for (text, name) in [
            (false, "HTML digest with CSS inlining"),
            (true, "plain-text digest"),
        ] {
            let render = |limit| -> laravel::Result<usize> {
                allowance.store(limit, Relaxed);
                let digest = view("message", &data);
                if text {
                    let digest = digest.with_html("__oxblade_mail_text", Html::raw(""));
                    let message = mail::render(Message::new().text(digest))?;
                    let body = message.text().unwrap();
                    assert!(!body.contains("<html"));
                    Ok(body.len())
                } else {
                    let digest =
                        digest.with_html("__oxblade_mail_theme", Html::raw("p { color: #333; }"));
                    let message = mail::render(Message::new().html(digest))?;
                    let body = message.html().unwrap();
                    assert!(body.contains("style=\"color: #333;\""));
                    Ok(body.len())
                }
            };
            // The mail API owns the format selection and doesn't accept an
            // explicit render budget. Measure the smallest allowance that works.
            let mut min = 0_usize;
            let mut max = RECOMMENDED_WORK_LIMIT / 4;
            let bytes = render(max).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(bytes >= 200_000, "{name}: {bytes}");
            while min < max {
                let mid = min.midpoint(max);
                match render(mid) {
                    Ok(_) => max = mid,
                    Err(error) => {
                        assert!(
                            error.to_string().contains("render work limit exceeded"),
                            "{name}: {error}"
                        );
                        min = mid + 1;
                    }
                }
            }
            println!("WP63-MEASURE {name}: {bytes} bytes, {min} work units");
        }
    })
    .await;
}
