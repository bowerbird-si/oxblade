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

#[tokio::test]
async fn pagination_keeps_the_environment_work_and_output_ceilings() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(views.join("single.blade.html"), "{{ p.links('links') }}").unwrap();
    fs::write(
        views.join("double.blade.html"),
        "{{ p.links('links') }}{{ p.links('links') }}",
    )
    .unwrap();
    fs::write(views.join("links.blade.html"), "{{ 1 }}".repeat(20)).unwrap();

    for (work, output, message) in [
        (
            75,
            oxblade::engine::Limits::default().output,
            "render work limit exceeded",
        ),
        (
            oxblade::engine::DEFAULT_WORK_LIMIT,
            40,
            "render output limit exceeded",
        ),
    ] {
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(move |providers| {
                providers.add(BladeServiceProvider::new(move |_| {
                    BladeEngine::new().extend(move |builder| {
                        builder.work_limit(work).options(oxblade::engine::Options {
                            limits: oxblade::engine::Limits {
                                output,
                                ..Default::default()
                            },
                            ..Default::default()
                        })
                    })
                }));
            })
            .create();
        app.scope(async || {
            let wire: Value = serde_json::from_str(BASELINE.lines().next().unwrap()).unwrap();
            let data = json!({"p": wire["wire"]});
            assert_eq!(
                view("single", &data).render().unwrap().as_str(),
                "1".repeat(20)
            );
            let error = view("double", &data).render().unwrap_err().to_string();
            assert!(error.contains(message), "{error}");
        })
        .await;
    }
}

#[test]
fn checked_paginator_methods_render_with_the_declared_types() {
    use oxblade::{
        check::{Checker, Scope},
        engine::Environment,
        error::Result,
        loader::MemoryLoader,
        shape::{TypeDesc, TypeRegistry},
        span::SourceMap,
        value::ValueMap,
    };
    use oxblade_laravel::pagination::{PaginationRuntime, template_value};

    struct Links;

    impl<'a> PaginationRuntime<'a> for Links {
        fn render_links(&self, name: &str, data: ValueMap<'a>) -> Result<String> {
            let tag = data.get("tag").and_then(oxblade::value::Value::as_str);
            Ok(format!("<{name}>{}</{name}>", tag.unwrap_or_default()))
        }
    }

    let numbered = json!({
        "path": "/places", "first_page_url": "/places?page=1",
        "prev_page_url": "/places?page=1", "next_page_url": "/places?page=3",
        "current_page": 2, "per_page": 2, "last_page": 4, "total": 8,
        "from": 3, "to": 4, "data": [3, 4]
    });
    let cursor = json!({
        "path": "/places", "per_page": 2, "prev_cursor": null, "next_cursor": null,
        "prev_page_url": null, "next_page_url": null, "data": []
    });
    let mut simple = numbered.clone();
    simple.as_object_mut().unwrap().remove("total");
    simple.as_object_mut().unwrap().remove("last_page");

    let cases = [
        (&numbered, "{{ p.len() }}", "2"),
        (
            &numbered,
            "@let(urls = p.get_url_range(2, 1))@if (isset(urls)){{ urls[1] ?? 'absent' }}|{{ urls[3] ?? 'absent' }}@endif",
            "/places?page=1|absent",
        ),
        (
            &numbered,
            "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls.get(1) ?? 'absent' }}|{{ urls.get(3, 'fallback') }}|{{ urls.get(3, 0) }}|{{ urls.get(3) ?? 'absent' }}@endif",
            "/places?page=1|fallback|0|absent",
        ),
        (
            &numbered,
            "@let(urls = p.get_url_range(1, 2))@if (isset(urls))@bool(urls.contains_key(1))|@bool(urls.contains_key(3))@endif",
            "true|false",
        ),
        (
            &numbered,
            "@let(urls = p.get_url_range(1, 2))@if (isset(urls))@bool(urls.is_not_empty())|@bool(urls.is_empty())|{{ urls.len() }}@endif",
            "true|false|2",
        ),
        (
            &numbered,
            concat!(
                "@let(urls = p.get_url_range(2, 1))@if (isset(urls))",
                "{{ urls.get(2) ?? 'absent' }}|",
                "{{ (urls.keys()[0] ?? 0) + 10 }}|{{ urls.values().join(',') }}|",
                "@foreach ((page, url) in urls){{ page + 10 }}:{{ url }};@endforeach\n",
                "@endif",
            ),
            "/places?page=2|12|/places?page=2,/places?page=1|12:/places?page=2;11:/places?page=1;",
        ),
        (
            &numbered,
            concat!(
                "{{ p.count() }}|@bool(p.is_empty())|@bool(p.is_not_empty())|",
                "{{ p.total() }}|{{ p.per_page() }}|{{ p.current_page() }}|{{ p.last_page() }}|",
                "{{ p.first_item() }}|{{ p.last_item() }}|",
                "@bool(p.has_pages())|@bool(p.has_more_pages())|@bool(p.on_first_page())|@bool(p.on_last_page())|",
                "{{ p.previous_page_url() }}|{{ p.next_page_url() }}|{{ p.url(2) }}|",
                "@foreach (item in p.items()){{ item + 1 }}@endforeach",
            ),
            "2|false|true|8|2|2|4|3|4|true|true|false|false|/places?page=1|/places?page=3|/places?page=2|45",
        ),
        (
            &numbered,
            concat!(
                "{{ p.appends({q:'x'}).fragment('top').url(2) }}|",
                "{{ p.appends(['x']).url(2) }}|{{ p.appends('q', 'x').url(2) }}|",
                "{{ p.appends('q').url(2) }}|{{ p.appends(None).url(2) }}|",
                "{{ p.fragment('top').fragment() }}|{{ p.fragment(None) ?? 'none' }}|",
                "@let(urls = p.get_url_range(1, 2))@if (isset(urls))",
                "@foreach ((page, url) in urls){{ page }}:{{ url }}|@endforeach\n",
                "@endif\n",
                "{{ p.on_each_side(1).links() }}|{{ p.links('custom') }}|{{ p.links('custom', {tag:'test'}) }}",
            ),
            concat!(
                "/places?q=x&amp;page=2#top|/places?0=x&amp;page=2|/places?q=x&amp;page=2|",
                "/places?page=2|/places?page=2|top|none|",
                "1:/places?page=1|2:/places?page=2|",
                "<pagination::tailwind></pagination::tailwind>|<custom></custom>|<custom>test</custom>",
            ),
        ),
        (
            &simple,
            "{{ p.total() ?? 0 }}|{{ p.last_page() ?? 0 }}|{{ p.current_page() }}",
            "0|0|2",
        ),
        (
            &cursor,
            "{{ p.current_page() ?? 0 }}|{{ p.url(2) ?? 'absent' }}|@let(urls = p.get_url_range(1, 2))@bool(isset(urls))",
            "0|absent|false",
        ),
    ];

    let scope = Scope::from([("p".into(), TypeDesc::Ref("Page"))]);
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut mismatches = Vec::new();
    for (wire, source, expected) in cases {
        let mut sources = SourceMap::new();
        let parsed = env
            .parse_source(&oxblade::loader::Source::new("page", source), &mut sources)
            .unwrap();
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        let types = TypeRegistry::default();
        let mut checker = Checker::new(&types, &sources, &());
        checker.paginators.insert("Page".into(), TypeDesc::Int);
        let report = checker.check(&parsed.template, &scope);
        if !report.diagnostics.is_empty() {
            mismatches.push(format!("{source}: {:#?}", report.diagnostics));
        }
        let paginator = template_value(wire, &Links).unwrap();
        let result = env.render_str(source, ValueMap::from([("p".into(), paginator)]));
        if result.as_deref().ok() != Some(expected) {
            mismatches.push(format!("{source}: expected {expected:?}; got {result:?}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));

    for source in [
        "{{ p.total() + 1 }}",
        "{{ p.last_page() + 1 }}",
        "{{ p.current_page() + 1 }}",
        "{{ p.url(2).len() }}",
        "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls.reverse().len() }}@endif",
        "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls.implode(',') }}@endif",
        "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls.only([1]).len() }}@endif",
        "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls.rev().len() }}@endif",
        "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls.map(|url| url).len() }}@endif",
        "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls.to_json() }}@endif",
        "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls['1'] ?? 'absent' }}@endif",
        "@let(urls = p.get_url_range(1, 2))@if (isset(urls)){{ urls.get('1') }}@endif",
    ] {
        let mut sources = SourceMap::new();
        let parsed = env
            .parse_source(&oxblade::loader::Source::new("page", source), &mut sources)
            .unwrap();
        let types = TypeRegistry::default();
        let mut checker = Checker::new(&types, &sources, &());
        checker.paginators.insert("Page".into(), TypeDesc::Int);
        let report = checker.check(&parsed.template, &scope);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.kind == oxblade::check::DiagnosticKind::Error),
            "{source}: {:#?}",
            report.diagnostics
        );
    }
}
