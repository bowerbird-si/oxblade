#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;

use laravel::{Application, testing::MakesConsoleRequests, view::view};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use serde::Deserialize;

#[derive(Deserialize, oxblade::Shape)]
struct Badge {
    title: String,
}

#[oxblade::component("wp51-badge")]
impl Badge {
    #[expose]
    fn label(&self) -> &str {
        &self.title
    }
}

#[tokio::test]
async fn missing_default_class_view_fails_at_the_component_call_sites() {
    let dir = tempfile::tempdir().unwrap();
    let views = dir.path().join("resources/views");
    fs::create_dir_all(views.join("components")).unwrap();
    fs::write(
        views.join("direct.blade.html"),
        "<x-wp51-badge title=\"ok\" />",
    )
    .unwrap();
    fs::write(
        views.join("dynamic.blade.html"),
        "<x-dynamic-component component=\"wp51-alias\" title=\"ok\" />",
    )
    .unwrap();
    let app = Application::configure()
        .for_testing(dir.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder
                        .component(Badge::OXBLADE_COMPONENT)
                        .alias_component("wp51-badge", "wp51-alias")
                })
            }));
        })
        .create();

    for name in ["direct", "dynamic"] {
        assert!(app.scope(async || view(name, ()).render().is_err()).await);
    }
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("missing-class-view");
    command.assert_output_contains("components.wp51-badge");
    command.assert_output_contains("direct.blade.html:1:1");
    command.assert_output_contains("dynamic.blade.html:1:1");

    fs::write(
        views.join("components/wp51-badge.blade.html"),
        "{{ label() }}",
    )
    .unwrap();
    app.command("blade:check").await.assert_successful();
    for name in ["direct", "dynamic"] {
        assert_eq!(
            app.scope(async || view(name, ()).render().unwrap().into_string())
                .await,
            "ok",
        );
    }
}
