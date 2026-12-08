#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;

use laravel::{Application, testing::MakesConsoleRequests, view::view};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, oxblade::Shape)]
struct CheckedPlace {
    slug: String,
}

#[oxblade::methods]
impl CheckedPlace {
    pub fn badge(&self) -> String {
        format!("[{}]", self.slug)
    }
}

#[derive(Serialize, Deserialize, oxblade::Shape)]
struct CheckedCityModel {
    name: String,
}

#[oxblade::methods]
impl CheckedCityModel {
    pub fn score_for(&self, metric: &str) -> i64 {
        if metric == "safety" { 9 } else { 0 }
    }

    pub fn place(&self) -> CheckedPlace {
        CheckedPlace {
            slug: self.name.to_lowercase(),
        }
    }
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("city")]
struct CityView {
    city: CheckedCityModel,
}

#[tokio::test]
async fn blade_check_validates_registered_oxblade_methods_and_chained_return_shapes() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("city.blade.html"),
        "{{ city.score_for('safety') }}|{{ city.place().badge() }}",
    )
    .unwrap();

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().methods([
                    CheckedCityModel::OXBLADE_METHODS,
                    CheckedPlace::OXBLADE_METHODS,
                ])
            }));
        })
        .create();

    let rendered = app
        .scope(async || {
            view(
                "city",
                CityView {
                    city: CheckedCityModel {
                        name: "Ghent".into(),
                    },
                },
            )
            .render()
            .unwrap()
            .into_string()
        })
        .await;
    assert_eq!(rendered, "9|[ghent]");

    app.command("blade:check").await.assert_successful();

    fs::write(views.join("city.blade.html"), "{{ city.score_for(42) }}").unwrap();
    let failed = app.command("blade:check").await;
    failed.assert_failed();
    failed.assert_output_contains("argument-type");
}
