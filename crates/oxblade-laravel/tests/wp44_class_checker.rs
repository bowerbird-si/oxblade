#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;

use laravel::{Application, testing::MakesConsoleRequests, view::view};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use serde::Deserialize;

#[derive(Deserialize, oxblade::Shape)]
struct Badge {
    #[serde(rename = "caption")]
    title: String,
}

#[oxblade::component("badge")]
impl Badge {
    #[expose]
    fn label(&self) -> String {
        self.title.to_uppercase()
    }

    #[expose]
    fn filled(&self) -> &'static str {
        "from component"
    }
}

#[tokio::test]
async fn check_accepts_an_exposed_callable_in_a_registered_class_view() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(views.join("components")).unwrap();
    fs::write(
        views.join("components/badge.blade.html"),
        "{{ label() }}|@include('badge-fragment')",
    )
    .unwrap();
    fs::write(
        views.join("badge-fragment.blade.html"),
        "@props(size = 2){{ filled() }}|{{ title.upper() }}|{{ size }}",
    )
    .unwrap();
    fs::write(
        views.join("page.blade.html"),
        "<x-dynamic-component component=\"badge\" caption=\"ok\" />",
    )
    .unwrap();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| builder.component(Badge::OXBLADE_COMPONENT))
            }));
        })
        .create();
    assert_eq!(
        app.scope(async || view("page", ()).render().unwrap().into_string())
            .await,
        "OK|from component|OK|2"
    );
    let command = app.command("blade:check").await;
    command.assert_successful();

    fs::write(
        views.join("ordinary.blade.html"),
        "@include('components.badge', { title: 'ok' })",
    )
    .unwrap();
    assert!(
        app.scope(async || view("ordinary", ()).render().is_err())
            .await
    );
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("unknown helper `label`");
    command.assert_output_contains("`filled` expects 1 arguments, received 0");
    fs::remove_file(views.join("ordinary.blade.html")).unwrap();

    fs::write(
        views.join("components/badge.blade.html"),
        "{{ todo('convert me') }}{{ typo() }}{{ label(1) }}@include('badge-fragment')",
    )
    .unwrap();
    fs::write(
        views.join("badge-fragment.blade.html"),
        "@props(size = 2){{ title.unknown() }}",
    )
    .unwrap();
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("migration-todo");
    command.assert_output_contains("no method `unknown` on String");
    command.assert_output_contains("unknown helper `typo`");
    command.assert_output_contains("expects 0 arguments, received 1");
}
