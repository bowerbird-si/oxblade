#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    error::Error as _,
    fs,
    path::{Path, PathBuf},
};

use laravel::{
    Application,
    testing::MakesConsoleRequests,
    view::{TemplateError, view},
};
use oxblade::error::{Error, ErrorKind};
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
}

#[cfg(unix)]
#[tokio::test]
async fn prepended_files_follow_the_same_symlink_policy_as_app_files() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    write(root.path(), "target.blade.html", "symlink target");
    write(
        root.path(),
        "resources/views/page.blade.html",
        "@include('app-link')|@include('nested/theme-link.blade.html')",
    );
    fs::create_dir_all(root.path().join("theme/nested")).unwrap();
    for name in [
        "resources/views/app-link.blade.html",
        "theme/nested/theme-link.blade.html",
    ] {
        symlink(
            root.path().join("target.blade.html"),
            root.path().join(name),
        )
        .unwrap();
    }
    let app = app(root.path(), || BladeEngine::new().prepend_location("theme"));
    app.scope(async || {
        assert_eq!(
            view("page", ()).render().unwrap().as_str(),
            "symlink target|symlink target"
        );
    })
    .await;
}

#[tokio::test]
async fn console_discovers_theme_only_views_and_checks_the_winning_source() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "resources/views/panel.blade.html", "app");
    write(root.path(), "first/panel.blade.html", "{{");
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
        .assert_output_contains("Checked 3 Blade templates");
    app.command("blade:cache")
        .await
        .assert_successful()
        .assert_output_contains("Compiled 3 Blade templates");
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
    app.command("blade:check")
        .await
        .assert_failed()
        .assert_output_contains("resources/views/panel.blade.html");
    app.command("blade:cache")
        .await
        .assert_failed()
        .assert_error_output_contains("resources/views/panel.blade.html");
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
    app.command("blade:check")
        .await
        .assert_failed()
        .assert_output_contains("resources/views/card.compact.blade.html");
    app.command("blade:cache")
        .await
        .assert_failed()
        .assert_error_output_contains("resources/views/card.compact.blade.html");
}
