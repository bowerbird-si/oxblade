#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;

use laravel::{Application, testing::MakesConsoleRequests, view::view};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use serde::Deserialize;

#[derive(Deserialize, oxblade::Shape)]
struct Badge {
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
    fs::write(views.join("badge-fragment.blade.html"), "{{ filled() }}").unwrap();
    fs::write(
        views.join("page.blade.html"),
        "<x-dynamic-component component=\"badge\" title=\"ok\" />",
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
        "OK|from component"
    );
    let command = app.command("blade:check").await;
    command.assert_successful();
    command.assert_output_contains("runtime-component-call");

    // A genuinely unknown helper in an ordinary view is still a proven error.
    fs::write(views.join("ordinary.blade.html"), "{{ label() }}").unwrap();
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("unknown helper `label`");
}
