//! Verified recipes from `docs/cookbook.md` and `docs/typed-views.md`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use oxblade::{
    Shape,
    attributes::{AttributeBag, AttributeValue},
    check::{Checker, Signature},
    engine::{Environment, Limits, Options, RECOMMENDED_WORK_LIMIT},
    extend::Body,
    loader::{MemoryLoader, Source},
    shape::{Direction, TypeDesc, TypeRegistry},
    span::SourceMap,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[test]
fn recipe_layout_components_and_head_stack() {
    const LAYOUT: &str = r#"<!doctype html>
<html>
<head>
    <title>@yield('title', 'Catalog')</title>
    @stack('head')
</head>
<body>@yield('content')</body>
</html>"#;

    const PANEL: &str = r#"@props(tone: String = 'neutral')
<section {{ attributes.class(['panel', 'panel-' + tone]) }}>
    {{ slot }}
    @if (isset(footer))<footer>{{ footer }}</footer>@endif
</section>"#;

    const BOOKS: &str = r#"@extends('layouts.app')
@section('title', 'Reading list')
@push('head')<meta name="description" content="Curated books">@endpush
@section('content')
<x-panel tone="warm" class="featured">
    <ul>
    @forelse (book in books)
        <li>{{ book.title }} ({{ book.year }})</li>
    @empty
        <li>No books yet.</li>
    @endforelse
    </ul>
    <x-slot:footer>{{ books.len() }} total</x-slot:footer>
</x-panel>
@endsection"#;

    let env = Environment::builder(
        MemoryLoader::new()
            .view("layouts.app", LAYOUT)
            .view("components.panel", PANEL)
            .view("books", BOOKS),
    )
    .build();

    let html = env
        .render_json(
            "books",
            &json!({
                "books": [{ "title": "Pride & Prejudice", "year": 1813 }]
            }),
        )
        .unwrap();

    assert!(html.contains("<meta name=\"description\" content=\"Curated books\">"));
    assert!(html.contains("class=\"panel panel-warm featured\""));
    assert!(html.contains("<li>Pride &amp; Prejudice (1813)</li>"));
    assert!(html.contains("<footer>1 total</footer>"));
}

#[derive(Clone, Default)]
struct BrandConfig {
    prefix: &'static str,
}

#[derive(Deserialize, Shape)]
struct StatusBadge {
    label: String,
    #[serde(default)]
    muted: bool,
    #[serde(skip)]
    #[inject]
    brand: Arc<BrandConfig>,
}

#[oxblade::component("status-badge", except = [muted])]
impl StatusBadge {
    fn should_render(&self) -> bool {
        !self.label.is_empty()
    }

    fn with_attributes(&self, attrs: &mut AttributeBag) {
        attrs.offset_set(
            "data-state",
            AttributeValue::Text(if self.muted { "muted" } else { "active" }.into()),
        );
    }

    #[expose]
    fn formatted(&self) -> String {
        format!("{}: {}", self.brand.prefix, self.label)
    }

    fn template() -> &'static str {
        "<span {{ attributes }}>{{ formatted() }}</span>"
    }
}

#[test]
fn recipe_class_component_with_inject_and_expose() {
    let env = Environment::builder(MemoryLoader::new())
        .component_service(Arc::new(BrandConfig { prefix: "ENV" }))
        .component(StatusBadge::OXBLADE_COMPONENT)
        .build();

    let html = env
        .render_str(
            r#"<x-status-badge label="production" class="pill" />"#,
            Default::default(),
        )
        .unwrap();
    assert_eq!(
        html,
        r#"<span class="pill" data-state="active">ENV: production</span>"#
    );

    let hidden = env
        .render_str(r#"<x-status-badge label="" />"#, Default::default())
        .unwrap();
    assert!(hidden.is_empty());
}

#[test]
fn recipe_custom_inline_condition_and_lazy_block_directives() {
    let env = Environment::builder(MemoryLoader::new().view(
        "billing",
        "@plan('pro')@euro(price)@endplan @memo('skip'){{ missing_var }}@endmemo",
    ))
    .directive_fn("euro", |args, out, _| {
        let cents = args.integer(0)?;
        out.escaped(&format!("EUR {}.{:02}", cents / 100, (cents % 100).abs()))
    })
    .unwrap()
    .condition("plan", |tier: &str| tier == "pro")
    .unwrap()
    .block_directive_fn_lazy("memo", "endmemo", |args, body: Body, out, _| {
        if args.string(0)? == "render" {
            let html = body.render()?;
            out.raw(html.as_str())?;
        }
        Ok(())
    })
    .unwrap()
    .build();

    let html = env
        .render_json("billing", &json!({ "price": 4900 }))
        .unwrap();
    assert_eq!(html, "EUR 49.00 ");
}

#[derive(Serialize, oxblade::Shape)]
struct Greeting {
    name: String,
}

#[test]
fn standalone_checker_and_options_snippets() {
    let env = Environment::builder(MemoryLoader::new())
        .options(Options {
            limits: Limits {
                depth: 32,
                output: 2 * 1024 * 1024,
                iterations: 20_000,
                expansion: 20_000,
            },
            ..Options::default()
        })
        .work_limit(RECOMMENDED_WORK_LIMIT)
        .directive_fn_with_signature(
            "badge_label",
            |args, out, _| out.escaped(args.string(0)?),
            Signature::new(vec![TypeDesc::String], TypeDesc::Null),
        )
        .unwrap()
        .directive("copyright", "&copy; {{ {0} }}")
        .unwrap()
        .build();

    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(&Source::new("greeting", "Hello, {{ name }}!"), &mut sources)
        .unwrap();
    let mut registry = TypeRegistry::default();
    let shape = Greeting::describe(&mut registry, Direction::Serialize);
    let checker = Checker::new(&registry, &sources, &());
    let scope = checker.scope(shape);
    let report = checker.check(&parsed.template, &scope);
    report.assert_clean(&sources);

    let copy = env
        .render_str("@copyright(2026) · @badge_label('ok')", Default::default())
        .unwrap();
    assert_eq!(copy, "&copy; 2026 · ok");
}
