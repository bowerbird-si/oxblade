#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    collections::BTreeSet,
    error::Error as _,
    fs,
    path::{Path, PathBuf},
};

use laravel::{
    Application,
    testing::{MakesConsoleRequests, TestCommandResult},
    view::{TemplateError, view},
};
use oxblade::{
    error::{Error, ErrorKind},
    region::Registration,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use serde_json::json;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn copy_blade(root: &Path, destination: &Path) {
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let target = destination.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_blade(&path, &target);
        } else if path.extension().is_some_and(|ext| ext == "html") {
            fs::create_dir_all(destination).unwrap();
            fs::copy(&path, &target).unwrap();
        }
    }
}

fn app(root: &Path, build: impl Fn() -> BladeEngine + Send + Sync + 'static) -> Application {
    Application::configure()
        .for_testing(root)
        .with_config(|config, _| config.app.debug = false)
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(move |_| build()));
        })
        .create()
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

#[tokio::test]
async fn adapter_matches_laravel_for_prepended_layouts_includes_and_components() {
    let root = tempfile::tempdir().unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/cases/wp76/prepend-location");
    copy_blade(&fixture.join("views"), &root.path().join("resources/views"));
    for directory in ["first", "second"] {
        copy_blade(&fixture.join(directory), &root.path().join(directory));
    }
    write(
        root.path(),
        "resources/views/template.blade.html",
        &fs::read_to_string(fixture.join("template.blade.html")).unwrap(),
    );
    let second = root.path().join("second");
    let app = app(root.path(), move || {
        BladeEngine::new()
            .prepend_location("first")
            .prepend_location(second.clone())
    });
    let expected = fs::read_to_string(fixture.join("expected.html")).unwrap();
    app.scope(async || {
        assert_eq!(view("template", ()).render().unwrap().as_str(), expected);
    })
    .await;
    assert_console_agreement(&app, &[]).await;
}

#[tokio::test]
async fn entry_points_and_nested_sources_stay_separate_in_the_production_cache() {
    let root = tempfile::tempdir().unwrap();
    for (path, contents) in [
        ("resources/views/a.blade.html", "app-a"),
        ("resources/views/b.blade.html", "app-b"),
        ("resources/views/common.blade.html", "app-common"),
        (
            "resources/views/vendor/widgets/card.blade.html",
            "app-vendor",
        ),
        (
            "resources/views/vendor/widgets/components/badge.blade.html",
            "<i>app-badge</i>",
        ),
        (
            "resources/views/vendor/oxblade-prepend-0/a.blade.html",
            "not a theme",
        ),
        ("resources/views/self.blade.html", "app:@include('self')"),
        ("theme/self.blade.html", "theme-self"),
        ("theme/a.blade.html", "theme-a"),
        ("theme/b.blade.html", "theme-b"),
        (
            "theme/vendor/widgets/card.blade.html",
            "not a namespace override",
        ),
        (
            "theme/vendor/widgets/components/badge.blade.html",
            "<i>not a namespace override</i>",
        ),
        ("widgets/card.blade.html", "package"),
        ("fallback/common.blade.html", "not the app"),
        ("fallback/extra.blade.html", "fallback"),
        (
            "resources/views/page.blade.html",
            "@include('a')|@include('b')|@include('common')|@include('extra')|@include('widgets::card')|<x-widgets::badge />",
        ),
    ] {
        write(root.path(), path, contents);
    }
    let app = app(root.path(), || {
        BladeEngine::new()
            .prepend_location("theme")
            .location("fallback")
            .namespace("widgets", "widgets")
    });
    app.scope(async || {
        assert_eq!(view("a", ()).render().unwrap().as_str(), "app-a");
        assert_eq!(
            view("self", ()).render().unwrap().as_str(),
            "app:theme-self"
        );
        for _ in 0..2 {
            assert_eq!(
                view("page", ()).render().unwrap().as_str(),
                "theme-a|theme-b|app-common|fallback|app-vendor|<i>app-badge</i>"
            );
            assert_eq!(view("b", ()).render().unwrap().as_str(), "app-b");
        }
    })
    .await;
    assert_console_agreement(&app, &[]).await;
}

#[tokio::test]
async fn echo_transforms_run_in_views_from_prepended_locations() {
    let root = tempfile::tempdir().unwrap();
    for (path, contents) in [
        ("resources/views/page.blade.html", "@include('card')"),
        ("resources/views/card.blade.html", "app"),
        ("theme/card.blade.html", "{{ THEME }}"),
    ] {
        write(root.path(), path, contents);
    }
    let app = app(root.path(), || {
        BladeEngine::new()
            .prepend_location("theme")
            .extend(|builder| {
                builder.echo_source(Registration::new("test.theme", "1"), |source| {
                    Ok(source.trim().eq("THEME").then(|| "'<theme/>'".to_owned()))
                })
            })
    });
    app.scope(async || {
        for _ in 0..2 {
            assert_eq!(
                view("page", ()).render().unwrap().as_str(),
                "&lt;theme/&gt;"
            );
            assert_eq!(view("card", ()).render().unwrap().as_str(), "app");
        }
    })
    .await;
    assert_console_agreement(&app, &[]).await;
}

#[tokio::test]
async fn missing_views_report_the_search_order_and_traversal_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "secret.blade.html", "not a view");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include(key)",
    );
    let app = app(root.path(), || {
        BladeEngine::new()
            .prepend_location("first")
            .prepend_location("second")
            .location("fallback")
    });
    app.scope(async || {
        let error = view("page", json!({"key": "parts.missing"}))
            .render()
            .unwrap_err();
        let message = &blade_error(&error).message;
        assert!(message.starts_with("the view `parts.missing` doesn't exist:"));
        let positions = ["second", "first", "resources/views", "fallback"].map(|dir| {
            let path = root.path().join(dir).join("parts/missing.blade.html");
            message.find(path.to_str().unwrap()).unwrap()
        });
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));

        for name in [
            "../secret.blade.html",
            "/secret.blade.html",
            "parts..secret",
            "parts/../secret.blade.html",
            "parts\\secret",
        ] {
            let error = view("page", json!({"key": name})).render().unwrap_err();
            let blade = blade_error(&error);
            assert_eq!(blade.kind, ErrorKind::Load);
            assert!(
                blade
                    .message
                    .starts_with("invalid view name or location at "),
                "{name}: {}",
                blade.message
            );
        }
    })
    .await;
    assert_console_agreement(&app, &[]).await;
}

#[cfg(unix)]
#[tokio::test]
async fn prepended_files_follow_the_same_symlink_policy_as_app_files() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/target.blade.html",
        "symlink target",
    );
    write(root.path(), "theme/target.blade.html", "symlink target");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('app-link')|@include('nested/theme-link.blade.html')",
    );
    fs::create_dir_all(root.path().join("theme/nested")).unwrap();
    for (target, name) in [
        (
            "resources/views/target.blade.html",
            "resources/views/app-link.blade.html",
        ),
        (
            "theme/target.blade.html",
            "theme/nested/theme-link.blade.html",
        ),
    ] {
        symlink(root.path().join(target), root.path().join(name)).unwrap();
    }
    let app = app(root.path(), || BladeEngine::new().prepend_location("theme"));
    app.scope(async || {
        assert_eq!(
            view("page", ()).render().unwrap().as_str(),
            "symlink target|symlink target"
        );
    })
    .await;
    assert_console_agreement(&app, &[]).await;
}

#[tokio::test]
async fn console_discovers_theme_only_views_and_both_override_sources() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/panel.blade.html", "app");
    write(root.path(), "first/panel.blade.html", "lower theme");
    write(root.path(), "second/panel.blade.html", "override");
    write(root.path(), "second/only.blade.html", "@include('panel')");
    let app = app(root.path(), || {
        BladeEngine::new()
            .prepend_location("first")
            .prepend_location("second")
    });
    app.command("blade:check")
        .await
        .assert_successful()
        .assert_output_contains("Checked 4 Blade templates");
    app.command("blade:cache")
        .await
        .assert_successful()
        .assert_output_contains("Compiled 4 Blade templates");
    app.scope(async || {
        assert!(!laravel::view::exists("only"));
    })
    .await;
}

#[tokio::test]
async fn console_reports_an_invalid_app_entry_even_when_the_nested_override_is_valid() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/panel.blade.html", "{{");
    write(root.path(), "theme/panel.blade.html", "override");
    let app = app(root.path(), || BladeEngine::new().prepend_location("theme"));
    assert_console_agreement(&app, &["resources/views/panel.blade.html"]).await;
}

#[tokio::test]
async fn cached_framework_root_cannot_satisfy_an_invalid_nested_name() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/a.blade.html", "app");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('root:a')",
    );
    let app = app(root.path(), || BladeEngine::new().prepend_location("theme"));
    app.scope(async || {
        assert_eq!(view("a", ()).render().unwrap().as_str(), "app");
        let error = view("page", ()).render().unwrap_err();
        assert_eq!(blade_error(&error).kind, ErrorKind::Load);
        assert!(
            blade_error(&error)
                .message
                .starts_with("invalid view name or location")
        );
    })
    .await;
    // This is a semantic include error, not a syntax failure in either file.
    let checked = app.command("blade:check").await;
    checked.assert_failed().assert_output_contains("root:a");
    assert!(!checked.output().contains("error[parse-"));
    app.command("blade:cache").await.assert_successful();
}

#[tokio::test]
async fn prepends_do_not_claim_an_application_namespace() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "package/panel.blade.html", "package");
    write(root.path(), "theme/panel.blade.html", "theme");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('oxblade-prepend-0::panel')|@include('panel')",
    );
    let app = app(root.path(), || {
        BladeEngine::new()
            .namespace("oxblade-prepend-0", "package")
            .prepend_location("theme")
    });
    app.scope(async || {
        assert_eq!(view("page", ()).render().unwrap().as_str(), "package|theme");
    })
    .await;
    assert_console_agreement(&app, &[]).await;
}

#[tokio::test]
async fn adding_a_prepend_invalidates_cached_nested_sources_for_the_same_finder() {
    use laravel::view::{Engine, Html, Template};
    use std::sync::{Arc, Mutex};

    struct Replaceable(Arc<Mutex<Option<BladeEngine>>>);

    impl Engine for Replaceable {
        fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
            self.0.lock().unwrap().as_ref().unwrap().render(template)
        }
    }

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/panel.blade.html", "app");
    write(root.path(), "theme/panel.blade.html", "theme");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('panel')",
    );
    let engine = Arc::new(Mutex::new(Some(
        BladeEngine::new().prepend_location("first"),
    )));
    let registered = Arc::clone(&engine);
    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| config.app.debug = false)
        .with_views(move |views, _| {
            views.engine("blade.html", Replaceable(registered));
        })
        .create();
    app.scope(async || {
        assert_eq!(view("page", ()).render().unwrap().as_str(), "app");
        let mut engine = engine.lock().unwrap();
        *engine = Some(engine.take().unwrap().prepend_location("theme"));
        drop(engine);
        assert_eq!(view("page", ()).render().unwrap().as_str(), "theme");
    })
    .await;
    let console_app = self::app(root.path(), || {
        BladeEngine::new()
            .prepend_location("first")
            .prepend_location("theme")
    });
    assert_console_agreement(&console_app, &[]).await;
}

#[tokio::test]
async fn console_checks_literal_dotted_app_filenames_separately_from_nested_views() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/card.compact.blade.html", "{{");
    write(
        root.path(),
        "resources/views/card/compact.blade.html",
        "app",
    );
    write(root.path(), "theme/card/compact.blade.html", "theme");
    let app = app(root.path(), || BladeEngine::new().prepend_location("theme"));
    assert_console_agreement(&app, &["resources/views/card.compact.blade.html"]).await;
}

#[tokio::test]
async fn console_checks_a_literal_dotted_theme_file_even_when_a_slashed_file_is_valid() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('card.compact.blade.html')",
    );
    write(root.path(), "theme/card.compact.blade.html", "{{");
    write(
        root.path(),
        "theme/card/compact.blade.html",
        "valid theme-slash",
    );
    let app = app(root.path(), || BladeEngine::new().prepend_location("theme"));
    assert_console_agreement(&app, &["theme/card.compact.blade.html"]).await;
    app.scope(async || {
        assert!(view("page", ()).render().is_err());
    })
    .await;
}

#[tokio::test]
async fn literal_dotted_include_without_prepends_keeps_the_v034_behavior() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('card.compact.blade.html')",
    );
    write(
        root.path(),
        "resources/views/card.compact.blade.html",
        "<b>literal</b>",
    );
    let app = app(root.path(), BladeEngine::new);
    app.command("blade:check")
        .await
        .assert_successful()
        .assert_output_contains("Checked 2 Blade templates");
    app.command("blade:cache")
        .await
        .assert_successful()
        .assert_output_contains("Compiled 2 Blade templates");
    app.scope(async || {
        assert_eq!(
            view("page", ()).render().unwrap().as_str(),
            "<b>literal</b>"
        );
    })
    .await;
}

#[tokio::test]
async fn dotted_and_slashed_sources_resolve_independently_in_the_app_and_theme() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('card.compact.blade.html', {literal: 'dot'})|@include('card.compact', {nested: 'slash'})|@include('card/compact.blade.html', {nested: 'slash'})",
    );
    for (root_dir, label) in [("resources/views", "app"), ("theme", "theme")] {
        write(
            root.path(),
            &format!("{root_dir}/card.compact.blade.html"),
            &format!("{label}-{{{{ literal }}}}"),
        );
        write(
            root.path(),
            &format!("{root_dir}/card/compact.blade.html"),
            &format!("{label}-{{{{ nested }}}}"),
        );
    }
    for (prepend, label, count) in [(false, "app", 3), (true, "theme", 5)] {
        let app = app(root.path(), move || {
            let engine = BladeEngine::new();
            if prepend {
                engine.prepend_location("theme")
            } else {
                engine
            }
        });
        app.command("blade:check")
            .await
            .assert_successful()
            .assert_output_contains(&format!("Checked {count} Blade templates"));
        app.command("blade:cache")
            .await
            .assert_successful()
            .assert_output_contains(&format!("Compiled {count} Blade templates"));
        app.scope(async || {
            assert_eq!(
                view("page", ()).render().unwrap().as_str(),
                format!("{label}-dot|{label}-slash|{label}-slash")
            );
            assert_eq!(
                view("card.compact.blade.html", json!({"literal": "dot"}))
                    .render()
                    .unwrap()
                    .as_str(),
                "app-dot"
            );
            assert_eq!(
                view("card.compact", json!({"nested": "slash"}))
                    .render()
                    .unwrap()
                    .as_str(),
                "app-slash"
            );
        })
        .await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_console_follows_directory_links_and_the_checker_resolves_includes() {
    use std::os::unix::fs::symlink;

    for (source, valid) in [("<b>linked</b>", true), ("{{", false)] {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "resources/views/.shared/widget.blade.html",
            source,
        );
        write(
            root.path(),
            "resources/views/page.blade.html",
            "@include('linked.widget')",
        );
        symlink(".shared", root.path().join("resources/views/linked")).unwrap();
        let app = app(root.path(), BladeEngine::new);
        let checked = app.command("blade:check").await;
        let cached = app.command("blade:cache").await;
        assert_same_failures(
            &app,
            &checked,
            &cached,
            if valid {
                &[]
            } else {
                &["resources/views/linked/widget.blade.html"]
            },
        );
        if valid {
            checked
                .assert_successful()
                .assert_output_contains("Checked 2 Blade templates");
            cached
                .assert_successful()
                .assert_output_contains("Compiled 2 Blade templates");
        }
        app.scope(async || {
            let rendered = view("page", ()).render();
            if valid {
                assert_eq!(rendered.unwrap().as_str(), "<b>linked</b>");
            } else {
                assert!(
                    blade_error(&rendered.unwrap_err())
                        .message
                        .contains("linked/widget.blade.html")
                );
            }
        })
        .await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn view_discovery_prunes_directory_cycles_but_accepts_finite_include_paths() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/widget.blade.html", "widget");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('loop.loop.widget')",
    );
    symlink(".", root.path().join("resources/views/loop")).unwrap();
    let app = app(root.path(), BladeEngine::new);
    app.command("blade:check")
        .await
        .assert_successful()
        .assert_output_contains("Checked 2 Blade templates");
    app.command("blade:cache")
        .await
        .assert_successful()
        .assert_output_contains("Compiled 2 Blade templates");
    app.scope(async || {
        assert_eq!(view("page", ()).render().unwrap().as_str(), "widget");
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_prepended_link_warms_lexical_aliases_but_counts_physical_files() {
    use std::{
        os::unix::fs::symlink,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/widget.blade.html", "widget");
    symlink("resources/views", root.path().join("theme")).unwrap();
    let prepares = Arc::new(AtomicUsize::new(0));
    let prepare_count = Arc::clone(&prepares);
    let app = app(root.path(), move || {
        let count = Arc::clone(&prepare_count);
        BladeEngine::new()
            .prepend_location("theme")
            .extend(move |builder| {
                let count = Arc::clone(&count);
                builder.prepare_source(move |source| {
                    count.fetch_add(1, Ordering::Relaxed);
                    source.to_owned()
                })
            })
    });
    app.command("blade:check")
        .await
        .assert_successful()
        .assert_output_contains("Checked 1 Blade templates");
    assert_eq!(prepares.swap(0, Ordering::Relaxed), 1);
    app.command("blade:cache")
        .await
        .assert_successful()
        .assert_output_contains("Compiled 1 Blade templates (unique files");
    assert_eq!(prepares.load(Ordering::Relaxed), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn rendering_and_discovery_follow_links_outside_the_view_root() {
    use std::os::unix::fs::symlink;

    // Captured from v0.3.4 with the same direct file and directory symlinks.
    const V034: &[u8] = b"<b>outside</b>\n";
    for (directory_link, prepend) in [(false, false), (true, false), (true, true)] {
        for (contents, valid) in [("<b>{{ 'outside' }}</b>\n", true), ("{{", false)] {
            let root = tempfile::tempdir().unwrap();
            write(root.path(), "outside/widget.blade.html", contents);
            let view_root = if prepend { "theme" } else { "resources/views" };
            let (target, link, name, diagnostic_path) = if directory_link {
                (
                    "outside",
                    "linked",
                    "linked.widget",
                    "linked/widget.blade.html",
                )
            } else {
                (
                    "outside/widget.blade.html",
                    "linked.blade.html",
                    "linked",
                    "linked.blade.html",
                )
            };
            write(
                root.path(),
                "resources/views/page.blade.html",
                &format!("@include('{name}')"),
            );
            fs::create_dir_all(root.path().join(view_root)).unwrap();
            symlink(
                root.path().join(target),
                root.path().join(view_root).join(link),
            )
            .unwrap();
            let app = app(root.path(), move || {
                let engine = BladeEngine::new();
                if prepend {
                    engine.prepend_location("theme")
                } else {
                    engine
                }
            });
            app.scope(async || {
                let output = view("page", ()).render();
                if valid {
                    assert_eq!(output.unwrap().as_str().as_bytes(), V034);
                    if !prepend {
                        assert_eq!(view(name, ()).render().unwrap().as_str().as_bytes(), V034);
                    }
                } else {
                    assert!(
                        blade_error(&output.unwrap_err())
                            .message
                            .contains(diagnostic_path)
                    );
                }
            })
            .await;
            let checked = app.command("blade:check").await;
            let cached = app.command("blade:cache").await;
            let failed_path = format!("{view_root}/{diagnostic_path}");
            let expected = [failed_path.as_str()];
            assert_same_failures(&app, &checked, &cached, if valid { &[] } else { &expected });
            if valid {
                checked
                    .assert_successful()
                    .assert_output_contains("Checked 2 Blade templates");
                cached
                    .assert_successful()
                    .assert_output_contains("Compiled 2 Blade templates");
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_self_link_include_resolves_a_shadowed_source_in_the_lower_theme() {
    use std::os::unix::fs::symlink;

    for (lower, valid) in [("<b>lower</b>", true), ("{{", false)] {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "resources/views/page.blade.html",
            "@include('item')|@include('again.item')",
        );
        write(root.path(), "upper/item.blade.html", "<b>upper</b>");
        write(root.path(), "lower/item.blade.html", lower);
        symlink(".", root.path().join("lower/again")).unwrap();
        let app = app(root.path(), || {
            BladeEngine::new()
                .prepend_location("lower")
                .prepend_location("upper")
        });
        let checked = app.command("blade:check").await;
        let cached = app.command("blade:cache").await;
        assert_same_failures(
            &app,
            &checked,
            &cached,
            if valid {
                &[]
            } else {
                &["lower/item.blade.html"]
            },
        );
        if valid {
            checked
                .assert_successful()
                .assert_output_contains("Checked 3 Blade templates");
            cached
                .assert_successful()
                .assert_output_contains("Compiled 3 Blade templates");
            app.scope(async || {
                assert_eq!(
                    view("page", ()).render().unwrap().as_str(),
                    "<b>upper</b>|<b>lower</b>"
                );
            })
            .await;
        }
    }
}

#[tokio::test]
async fn a_broken_shadowed_theme_file_is_checked_and_compiled() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "lower/item.blade.html", "{{");
    write(root.path(), "upper/item.blade.html", "upper");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('item')",
    );
    let app = app(root.path(), || {
        BladeEngine::new()
            .prepend_location("lower")
            .prepend_location("upper")
    });
    app.scope(async || {
        assert_eq!(view("page", ()).render().unwrap().as_str(), "upper");
    })
    .await;
    assert_console_agreement(&app, &["lower/item.blade.html"]).await;
}

#[cfg(unix)]
#[tokio::test]
async fn hard_links_are_checked_once_and_warmed_under_both_paths() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/card.blade.html", "card");
    fs::hard_link(
        root.path().join("resources/views/card.blade.html"),
        root.path().join("resources/views/tile.blade.html"),
    )
    .unwrap();
    let prepares = Arc::new(AtomicUsize::new(0));
    let prepare_count = Arc::clone(&prepares);
    let app = app(root.path(), move || {
        let count = Arc::clone(&prepare_count);
        BladeEngine::new().extend(move |builder| {
            let count = Arc::clone(&count);
            builder.prepare_source(move |source| {
                count.fetch_add(1, Ordering::Relaxed);
                source.to_owned()
            })
        })
    });
    app.command("blade:check")
        .await
        .assert_successful()
        .assert_output_contains("Checked 1 Blade templates");
    assert_eq!(prepares.swap(0, Ordering::Relaxed), 1);
    app.command("blade:cache")
        .await
        .assert_successful()
        .assert_output_contains("Compiled 1 Blade templates");
    assert_eq!(prepares.load(Ordering::Relaxed), 2);
}

// The checker can additionally reject well-formed templates for semantic errors.
fn failed_files<'a>(app: &Application, output: &'a str) -> BTreeSet<&'a str> {
    let root = format!("{}/", app.config().app.base_path.display());
    output
        .lines()
        .filter_map(|line| {
            let (_, rest) = line.split_once(&root)?;
            let end = rest.find(".blade.html")? + ".blade.html".len();
            Some(&rest[..end])
        })
        .collect()
}

fn assert_same_failures(
    app: &Application,
    checked: &TestCommandResult,
    cached: &TestCommandResult,
    expected: &[&str],
) {
    let expected = expected.iter().copied().collect::<BTreeSet<_>>();
    assert_eq!(checked.exit_code() == 0, cached.exit_code() == 0);
    if expected.is_empty() {
        checked.assert_successful();
        cached.assert_successful();
    } else {
        checked.assert_failed();
        cached.assert_failed();
        let check_errors = format!("{}\n{}", checked.output(), checked.error_output());
        // A checker error has one primary path. Ignore warnings and caller notes.
        let check_paths = if checked.error_output().is_empty() {
            let mut in_error = false;
            check_errors
                .lines()
                .filter(|line| {
                    if !line.starts_with(' ') {
                        in_error = line.starts_with("error[");
                    }
                    in_error && line.starts_with("  -->")
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            check_errors.clone()
        };
        let cache_errors = format!("{}\n{}", cached.output(), cached.error_output());
        assert_eq!(failed_files(app, &check_paths), expected, "{check_errors}");
        assert_eq!(failed_files(app, &cache_errors), expected, "{cache_errors}");
    }
}

async fn assert_console_agreement(app: &Application, expected: &[&str]) {
    let checked = app.command("blade:check").await;
    let cached = app.command("blade:cache").await;
    assert_same_failures(app, &checked, &cached, expected);
}

#[tokio::test]
async fn a_reregistered_namespace_does_not_redirect_discovered_file_validation() {
    for (original, live, failures) in [
        ("original", "live", &[][..]),
        ("{{", "live", &["a/item.blade.html"][..]),
        ("original", "{{", &["b/item.blade.html"][..]),
        ("{{", "{{", &["a/item.blade.html", "b/item.blade.html"][..]),
    ] {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a/item.blade.html", original);
        write(root.path(), "b/item.blade.html", live);
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| {
                    BladeEngine::new().namespace("pkg", "a")
                }));
            })
            .with_views(|views, _| {
                views.namespace("pkg", "b");
            })
            .create();
        app.scope(async || {
            let rendered = view("pkg::item", ()).render();
            if live == "{{" {
                assert!(
                    rendered
                        .unwrap_err()
                        .to_string()
                        .contains("b/item.blade.html")
                );
            } else {
                assert_eq!(rendered.unwrap().as_str(), "live");
            }
        })
        .await;
        assert_console_agreement(&app, failures).await;
    }
}

#[tokio::test]
async fn fallbacks_do_not_claim_an_application_namespace() {
    for (contents, failure) in [("package", None), ("{{", Some("package/item.blade.html"))] {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "resources/views/page.blade.html",
            "@include('oxblade-location-0::item')|@include('item')",
        );
        write(root.path(), "package/item.blade.html", contents);
        write(root.path(), "fallback/item.blade.html", "fallback");
        let app = app(root.path(), || {
            BladeEngine::new()
                .namespace("oxblade-location-0", "package")
                .location("fallback")
        });
        assert_console_agreement(&app, failure.as_slice()).await;
        app.scope(async || {
            let rendered = view("page", ()).render();
            if let Some(path) = failure {
                assert!(rendered.unwrap_err().to_string().contains(path));
            } else {
                assert_eq!(rendered.unwrap().as_str(), "package|fallback");
            }
        })
        .await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cache_warms_the_live_winner_for_a_name_discovered_in_another_root() {
    use std::{
        os::unix::fs::symlink,
        sync::{Arc, Mutex},
    };

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/again/item.blade.html", "app");
    write(root.path(), "theme/item.blade.html", "theme");
    symlink(".", root.path().join("theme/again")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let app = app(root.path(), move || {
        let recorded = Arc::clone(&recorded);
        BladeEngine::new()
            .prepend_location("theme")
            .extend(move |builder| {
                let recorded = Arc::clone(&recorded);
                builder.prepare_source(move |source| {
                    recorded.lock().unwrap().push(source.to_owned());
                    source.to_owned()
                })
            })
    });
    let checked = app.command("blade:check").await;
    checked
        .assert_successful()
        .assert_output_contains("Checked 2 Blade templates");
    seen.lock().unwrap().clear();
    let cached = app.command("blade:cache").await;
    cached
        .assert_successful()
        .assert_output_contains("Compiled 2 Blade templates");
    assert_same_failures(&app, &checked, &cached, &[]);
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .filter(|source| source.as_str() == "theme")
            .count(),
        2
    );
}

#[cfg(unix)]
#[tokio::test]
async fn non_utf8_template_filenames_are_diagnosed_in_both_commands() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    for (invalid, lossy) in [
        (
            &b"invalid-\xff.blade.html"[..],
            "invalid-\u{fffd}.blade.html",
        ),
        (
            &b"invalid-\xff/item.blade.html"[..],
            "invalid-\u{fffd}/item.blade.html",
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root
            .path()
            .join("resources/views")
            .join(OsString::from_vec(invalid.to_vec()));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "otherwise valid").unwrap();
        let app = app(root.path(), BladeEngine::new);
        let expected = format!("resources/views/{lossy}");
        assert_console_agreement(&app, &[&expected]).await;
    }
}

#[tokio::test]
async fn fallback_locations_ignore_the_old_synthetic_vendor_override() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('item')",
    );
    write(
        root.path(),
        "resources/views/vendor/oxblade-location-0/item.blade.html",
        "old override",
    );
    write(root.path(), "fallback/item.blade.html", "fallback");
    write(root.path(), "theme/item.blade.html", "explicit override");

    for (prepend, expected) in [(false, "fallback"), (true, "explicit override")] {
        let app = app(root.path(), move || {
            let engine = BladeEngine::new().location("fallback");
            if prepend {
                engine.prepend_location("theme")
            } else {
                engine
            }
        });
        app.scope(async || {
            assert_eq!(view("page", ()).render().unwrap().as_str(), expected);
        })
        .await;
        assert_console_agreement(&app, &[]).await;
    }
}

#[tokio::test]
async fn fallback_locations_do_not_expose_the_old_internal_namespace() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "fallback/item.blade.html", "fallback");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('item')",
    );
    let app = app(root.path(), || BladeEngine::new().location("fallback"));
    app.scope(async || {
        assert_eq!(view("page", ()).render().unwrap().as_str(), "fallback");
        assert!(!laravel::view::exists("oxblade-location-0::item"));
        assert!(view("oxblade-location-0::item", ()).render().is_err());
    })
    .await;
}

#[tokio::test]
async fn consoles_walk_the_live_namespace_and_resolve_its_children() {
    for (child, orphan, failures) in [
        ("child", "orphan", &[][..]),
        ("{{", "orphan", &["b/new.blade.html"][..]),
        ("child", "{{", &["b/orphan.blade.html"][..]),
    ] {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a/item.blade.html", "old");
        write(root.path(), "b/item.blade.html", "@include('pkg::new')");
        write(root.path(), "b/new.blade.html", child);
        write(root.path(), "b/orphan.blade.html", orphan);
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| {
                    BladeEngine::new().namespace("pkg", "a")
                }));
            })
            .with_views(|views, _| {
                views.namespace("pkg", "b");
            })
            .create();
        app.scope(async || {
            let rendered = view("pkg::item", ()).render();
            if child == "{{" {
                assert!(
                    rendered
                        .unwrap_err()
                        .to_string()
                        .contains("b/new.blade.html")
                );
            } else {
                assert_eq!(rendered.unwrap().as_str(), "child");
            }
        })
        .await;
        assert_console_agreement(&app, failures).await;
    }
}

#[tokio::test]
async fn consoles_follow_external_layout_component_and_include_edges_to_a_fixpoint() {
    for (child, failures) in [("leaf", &[][..]), ("{{", &["external/leaf.blade.html"][..])] {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "resources/views/page.blade.html",
            "@extends('external::layout')",
        );
        write(
            root.path(),
            "external/layout.blade.html",
            "<x-external::badge />",
        );
        write(
            root.path(),
            "external/components/badge.blade.html",
            "@include('external::leaf')",
        );
        write(root.path(), "external/leaf.blade.html", child);
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            })
            .with_views(|views, _| {
                views.namespace("external", "external");
            })
            .create();
        app.scope(async || {
            let rendered = view("page", ()).render();
            if child == "{{" {
                assert!(
                    rendered
                        .unwrap_err()
                        .to_string()
                        .contains("external/leaf.blade.html")
                );
            } else {
                assert_eq!(rendered.unwrap().as_str().trim(), "leaf");
            }
        })
        .await;
        let checked = app.command("blade:check").await;
        let cached = app.command("blade:cache").await;
        assert_same_failures(&app, &checked, &cached, failures);
        if failures.is_empty() {
            checked.assert_output_contains("Checked 4 Blade templates");
            cached.assert_output_contains("Compiled 4 Blade templates");
        }
    }
}

#[tokio::test]
async fn consoles_collect_view_literals_even_among_dynamic_arguments() {
    // All external files must enter through dependency discovery, not the root walk.
    for (source, files, failures) in [
        (
            "@includeFirst(['external::item', which])",
            &[("item", "{{")][..],
            &["external/item.blade.html"][..],
        ),
        (
            "@includeWhen(x, 'external::a')",
            &[("a", "{{")][..],
            &["external/a.blade.html"][..],
        ),
        (
            "@each('external::row', rows, 'r', 'external::empty')",
            &[("row", "row"), ("empty", "{{")][..],
            &["external/empty.blade.html"][..],
        ),
        (
            "@includeFirst(['external::first', which, 'external::last'])",
            &[("first", "{{"), ("last", "{{")][..],
            &["external/first.blade.html", "external/last.blade.html"][..],
        ),
        (
            "@includeFirst(['external::absent', which, 'external::present'])",
            &[("present", "present")][..],
            &[][..],
        ),
        (
            "@include('external::present', {options: [which, 'external::nested']})",
            &[("present", "present"), ("nested", "{{")][..],
            &["external/nested.blade.html"][..],
        ),
        (
            "<x-external::badge :options=\"[which, 'external::nested']\" />",
            &[("components/badge", "badge"), ("nested", "{{")][..],
            &["external/nested.blade.html"][..],
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "resources/views/page.blade.html", source);
        for (name, contents) in files {
            write(
                root.path(),
                &format!("external/{name}.blade.html"),
                contents,
            );
        }
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            })
            .with_views(|views, _| {
                views.namespace("external", "external");
            })
            .create();
        assert_console_agreement(&app, failures).await;
    }
}

#[tokio::test]
async fn consoles_try_component_and_view_resolution_for_each_literal() {
    const DYNAMIC: &str = r#"<x-dynamic-component :component="if true { 'external::badge' } else { 'external::other' }" />"#;

    for (source, files, failures, rendered) in [
        (
            DYNAMIC,
            &[("components/badge", "badge"), ("components/other", "other")][..],
            &[][..],
            Some("badge"),
        ),
        (
            DYNAMIC,
            &[("components/badge", "{{"), ("components/other", "other")][..],
            &["external/components/badge.blade.html"][..],
            None,
        ),
        (
            DYNAMIC,
            &[
                ("components/badge/index", "{{"),
                ("components/other", "other"),
            ][..],
            &["external/components/badge/index.blade.html"][..],
            None,
        ),
        (
            "@component('external::badge')@endcomponent",
            &[("badge", "legacy"), ("components/badge", "{{")][..],
            &["external/components/badge.blade.html"][..],
            Some("legacy"),
        ),
        (
            "@include('external::badge')",
            &[("badge", "{{"), ("components/badge", "{{")][..],
            &[
                "external/badge.blade.html",
                "external/components/badge.blade.html",
            ][..],
            None,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "resources/views/page.blade.html", source);
        for (name, contents) in files {
            write(
                root.path(),
                &format!("external/{name}.blade.html"),
                contents,
            );
        }
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            })
            .with_views(|views, _| {
                views.namespace("external", "external");
            })
            .create();
        app.scope(async || {
            let actual = view("page", ()).render();
            if let Some(expected) = rendered {
                assert_eq!(actual.unwrap().as_str(), expected);
            } else {
                assert!(actual.unwrap_err().to_string().contains(failures[0]));
            }
        })
        .await;
        assert_console_agreement(&app, failures).await;
    }
}

#[tokio::test]
async fn consoles_discover_pagination_views_named_in_escaped_and_raw_echoes() {
    for echo in [
        "{{ p.links('external::links') }}",
        "{!! p.links('external::links') !!}",
    ] {
        for (contents, failures) in [
            ("links", &[][..]),
            ("{{", &["external/links.blade.html"][..]),
        ] {
            let root = tempfile::tempdir().unwrap();
            write(root.path(), "resources/views/page.blade.html", echo);
            write(root.path(), "external/links.blade.html", contents);
            let app = Application::configure()
                .for_testing(root.path())
                .with_providers(|providers| {
                    providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                })
                .with_views(|views, _| {
                    views.namespace("external", "external");
                })
                .create();
            app.scope(async || {
                let wire = json!({
                    "path": "https://example.test/places",
                    "first_page_url": "https://example.test/places?page=1",
                    "prev_page_url": null, "next_page_url": "https://example.test/places?page=2",
                    "current_page": 1, "per_page": 2, "last_page": 4, "total": 8,
                    "from": 1, "to": 2, "data": [1, 2]
                });
                let rendered = view("page", json!({"p": wire})).render();
                if failures.is_empty() {
                    assert_eq!(rendered.unwrap().as_str(), "links");
                } else {
                    assert!(rendered.unwrap_err().to_string().contains(failures[0]));
                }
            })
            .await;
            assert_console_agreement(&app, failures).await;
        }
    }
}

#[tokio::test]
async fn consoles_discover_literals_in_php_code_props_and_display_attributes() {
    for (source, failures) in [
        (
            "@php $name = 'external::oops'; @endphp",
            &[
                "resources/views/page.blade.html",
                "external/components/oops.blade.html",
            ][..],
        ),
        (
            "@code let name = 'external::oops'; @endcode{{ name }}",
            &["external/components/oops.blade.html"][..],
        ),
        (
            "@props(title = 'external::oops'){{ title }}",
            &["external/components/oops.blade.html"][..],
        ),
        (
            r#"<x-box title="external::oops" />"#,
            &["external/components/oops.blade.html"][..],
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "resources/views/page.blade.html", source);
        write(
            root.path(),
            "resources/views/components/box.blade.html",
            "@props(title: String = ''){{ title }}",
        );
        write(root.path(), "external/components/oops.blade.html", "{{");
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            })
            .with_views(|views, _| {
                views.namespace("external", "external");
            })
            .create();
        if source.starts_with("<x-box") {
            app.scope(async || {
                assert_eq!(
                    view("page", ()).render().unwrap().as_str(),
                    "external::oops"
                );
            })
            .await;
        }
        assert_console_agreement(&app, failures).await;
    }
}

#[tokio::test]
async fn consoles_discover_authored_literals_removed_by_directive_expansion() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@remove('external::oops')",
    );
    write(root.path(), "external/oops.blade.html", "{{");
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| builder.directive("remove", "").unwrap())
            }));
        })
        .with_views(|views, _| {
            views.namespace("external", "external");
        })
        .create();
    app.scope(async || {
        assert_eq!(view("page", ()).render().unwrap().as_str(), "");
    })
    .await;
    assert_console_agreement(&app, &["external/oops.blade.html"]).await;
}

#[tokio::test]
async fn console_echo_discovery_and_checking_scale_near_linearly() {
    use std::time::{Duration, Instant};

    async fn median(command: &str, count: usize) -> Duration {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "resources/views/page.blade.html",
            &"{{ 'ordinary' }}\n".repeat(count),
        );
        let mut samples = [Duration::ZERO; 3];
        for sample in &mut samples {
            let app = app(root.path(), BladeEngine::new);
            let start = Instant::now();
            let result = app.command(command).await;
            *sample = start.elapsed();
            result.assert_successful();
        }
        samples.sort_unstable();
        samples[1]
    }

    for command in ["blade:cache", "blade:check"] {
        let mut times = Vec::new();
        for count in [1_000, 2_000, 5_000, 20_000] {
            let time = median(command, count).await;
            eprintln!(
                "{command} {count:5} echoes: {:.2} ms",
                time.as_secs_f64() * 1_000.0
            );
            times.push(time);
        }
        // Ten times the input should stay well below the 100x quadratic slope.
        assert!(
            times[3] < times[1] * 30 + Duration::from_millis(100),
            "{command}: {times:?}"
        );
    }
}
