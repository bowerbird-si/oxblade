use std::fs;

use laravel::{Application, view::view};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use serde_json::{Value, json};

const BASELINE: &str = include_str!("../../../conformance/pagination/html.jsonl");
const HTML: &str = include_str!("../../../conformance/pagination/render.jsonl");

async fn assert_pagination(overrides: bool) {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        concat!(
            "@let(paginator = if isset(side) { paginator.on_each_side(side) } else { paginator })\n",
            "@if (!isset(style)){{ paginator.links() }}",
            "@elseif (with_data){{ paginator.links(style, data) }}",
            "@else{{ paginator.links(style) }}@endif"
        ),
    )
    .unwrap();
    if overrides {
        let vendor = views.join("vendor/pagination");
        fs::create_dir_all(&vendor).unwrap();
        fs::write(
            vendor.join("tailwind.blade.html"),
            include_str!(
                "../../../conformance/pagination/views/vendor/pagination/tailwind.blade.html"
            ),
        )
        .unwrap();
        fs::write(
            vendor.join("simple-tailwind.blade.html"),
            include_str!(
                "../../../conformance/pagination/views/vendor/pagination/simple-tailwind.blade.html"
            ),
        )
        .unwrap();
    }
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    app.scope(async || {
        let mut checked = 0;
        for line in BASELINE.lines().chain(HTML.lines()) {
            let fixture: Value = serde_json::from_str(line).unwrap();
            let name = fixture["name"].as_str().unwrap();
            if name.starts_with("override/") != overrides {
                continue;
            }

            let style = fixture["view"]
                .as_str()
                .map(|name| format!("pagination::{name}"));
            let actual = view(
                "page",
                json!({
                    "paginator": fixture["wire"],
                    "style": style,
                    "side": fixture["side"],
                    "with_data": overrides,
                    "data": fixture["data"],
                }),
            )
            .render()
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
            assert_eq!(actual.as_str(), fixture["html"].as_str().unwrap(), "{name}");
            checked += 1;
        }
        assert_eq!(checked, if overrides { 5 } else { 176 });
    })
    .await;
}

#[tokio::test]
async fn every_stock_pagination_view_matches_laravel() {
    assert_pagination(false).await;
}

#[tokio::test]
async fn published_pagination_views_override_the_stock_views() {
    assert_pagination(true).await;
}
