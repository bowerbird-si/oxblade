#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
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

#[tokio::test]
async fn custom_links_see_the_modified_paginator_and_the_numbered_entries() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        "{{ p.appends({q:'hello world', x:'a&b'}).fragment('top').links('links', {tag:'A&B'}) }}",
    )
    .unwrap();
    fs::write(views.join("links.blade.html"), "{{ tag }}:{{ paginator.current_page() }}:{{ elements.len() }}:{{ paginator.next_page_url() }}").unwrap();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    app.scope(async || {
        let wire = json!({
            "path": "https://example.test/places", "first_page_url": "https://example.test/places?page=1",
            "prev_page_url": null, "next_page_url": "https://example.test/places?page=2",
            "current_page": 1, "per_page": 2, "last_page": 4, "total": 8,
            "from": 1, "to": 2, "data": [1, 2]
        });
        let result = view("page", json!({"p": wire})).render().unwrap();
        assert_eq!(result.as_str(), "A&amp;B:1:1:https://example.test/places?q=hello%20world&amp;x=a%26b&amp;page=2#top");
    }).await;
}

#[tokio::test]
async fn pagination_subviews_share_the_outer_render_iteration_budget() {
    use oxblade::engine::{Limits, Options};

    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(views.join("single.blade.html"), "{{ p.links('links') }}").unwrap();
    fs::write(
        views.join("double.blade.html"),
        "{{ p.links('links') }}{{ p.links('links') }}",
    )
    .unwrap();
    fs::write(
        views.join("links.blade.html"),
        "@foreach(n in [1, 2]){{ n }}@endforeach",
    )
    .unwrap();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().options(Options {
                    limits: Limits {
                        iterations: 3,
                        ..Limits::default()
                    },
                    ..Options::default()
                })
            }));
        })
        .create();
    app.scope(async || {
        let wire: Value = serde_json::from_str(BASELINE.lines().next().unwrap()).unwrap();
        let data = json!({"p": wire["wire"]});
        assert_eq!(view("single", &data).render().unwrap().as_str(), "12");
        let error = view("double", &data).render().unwrap_err().to_string();
        assert!(error.contains("loop iteration limit exceeded"), "{error}");
    })
    .await;
}
