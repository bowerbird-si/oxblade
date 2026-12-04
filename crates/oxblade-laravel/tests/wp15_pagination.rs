#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{lexer::DirectiveTable, parser::parse, span::FileId};
use oxblade_laravel::pagination::{PageElement, PaginatorKind, PaginatorView, builtin_view};
use serde_json::{Value, json};

const METHODS: &str = include_str!("../../../conformance/pagination/methods.jsonl");
const HTML: &str = include_str!("../../../conformance/pagination/html.jsonl");

fn php_array(entries: impl IntoIterator<Item = (i128, Value)>) -> Value {
    let entries: Vec<_> = entries.into_iter().collect();
    if entries
        .iter()
        .enumerate()
        .all(|(index, (key, _))| index as i128 == *key)
    {
        Value::Array(entries.into_iter().map(|(_, value)| value).collect())
    } else {
        Value::Object(
            entries
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        )
    }
}

fn php_urls(links: impl Iterator<Item = (i128, String)>) -> Value {
    php_array(links.map(|(page, url)| (page, Value::String(url))))
}

fn fixture_view(fixture: &Value) -> PaginatorView<'_> {
    let paginator = PaginatorView::try_from(&fixture["wire"]).unwrap();
    match fixture["side"].as_u64() {
        Some(side) => paginator.on_each_side(side),
        None => paginator,
    }
}

fn method_results(paginator: &PaginatorView<'_>) -> Value {
    let links = paginator.links();
    assert_eq!(
        links.view(),
        match paginator.kind() {
            PaginatorKind::LengthAware => "tailwind",
            PaginatorKind::Simple | PaginatorKind::Cursor => "simple-tailwind",
        }
    );

    let elements = php_array(links.elements().map(|(index, element)| {
        let value = match element {
            PageElement::Gap => json!("..."),
            PageElement::Pages(pages) => php_urls(pages),
        };
        (index as i128, value)
    }));

    let urls = [-2, 0, 1, 23].map(|page| paginator.url(page));
    let ranges = [(1, 3), (3, 1), (0, 0)]
        .map(|(start, end)| paginator.get_url_range(start, end).map(php_urls));
    json!({
        "items": links.paginator().items(),
        "iterated": paginator.into_iter().collect::<Vec<_>>(),
        "count": paginator.count(),
        "total": paginator.total(),
        "per_page": paginator.per_page(),
        "current_page": paginator.current_page(),
        "last_page": paginator.last_page(),
        "first_item": paginator.first_item(),
        "last_item": paginator.last_item(),
        "has_pages": paginator.has_pages(),
        "has_more_pages": paginator.has_more_pages(),
        "on_first_page": paginator.on_first_page(),
        "on_last_page": paginator.on_last_page(),
        "previous_page_url": paginator.previous_page_url(),
        "next_page_url": paginator.next_page_url(),
        "urls": urls,
        "ranges": ranges,
        "elements": elements,
    })
}

#[test]
fn paginator_method_results_match_the_php_oracle_byte_for_byte() {
    assert!(!METHODS.is_empty());
    for line in METHODS.lines() {
        let fixture: Value = serde_json::from_str(line).unwrap();
        let name = fixture["name"].as_str().unwrap();
        let expected = line
            .strip_suffix('}')
            .unwrap()
            .split_once(",\"expected\":")
            .unwrap()
            .1;
        let actual = serde_json::to_string(&method_results(&fixture_view(&fixture))).unwrap();
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
fn every_html_fixture_has_a_parseable_builtin_template() {
    let directives = DirectiveTable::new();
    let mut views = std::collections::BTreeSet::new();
    for line in HTML.lines() {
        let fixture: Value = serde_json::from_str(line).unwrap();
        let name = fixture["view"].as_str().unwrap();
        let paginator = fixture_view(&fixture);
        assert_eq!(
            fixture["html"].as_str().unwrap().trim().is_empty(),
            !paginator.has_pages(),
            "{}",
            fixture["name"]
        );
        if views.insert(name.to_owned()) {
            let source = builtin_view(name).unwrap();
            let parsed = parse(FileId(0), source, &directives);
            assert!(parsed.errors.is_empty(), "{name}: {:?}", parsed.errors);
        }
    }
    assert_eq!(views.len(), 8);
}

#[test]
fn a_large_window_is_lazy_and_does_not_wrap() {
    let wire = json!({
        "data": [],
        "path": "/",
        "first_page_url": "/?page=1",
        "per_page": 1,
        "current_page": 1,
        "last_page": u64::MAX,
        "total": u64::MAX,
        "from": null,
        "to": null,
        "prev_page_url": null,
        "next_page_url": "/?page=2"
    });
    let paginator = PaginatorView::from_json(&wire)
        .unwrap()
        .on_each_side(u64::MAX);
    let links = paginator.links();
    let (key, first) = links.elements().next().unwrap();
    assert_eq!(key, 0);
    assert_eq!(links.elements().count(), 1);
    assert_eq!(first.pages().unwrap().next(), Some((1, "/?page=1".into())));
    assert_eq!(
        paginator.url(u64::MAX).as_deref(),
        Some("/?page=18446744073709551615")
    );
}

#[test]
fn an_edge_free_cursor_page_uses_the_available_navigation() {
    let wire = json!({
        "data": [],
        "path": "/",
        "per_page": 10,
        "next_cursor": null,
        "next_page_url": null,
        "prev_cursor": null,
        "prev_page_url": null
    });
    let paginator = PaginatorView::from_json(&wire).unwrap();
    assert_eq!(paginator.kind(), PaginatorKind::Cursor);
    assert!(paginator.on_first_page());
    assert!(paginator.on_last_page());
    assert!(!paginator.has_pages());
}

#[test]
fn malformed_paginator_data_returns_an_error() {
    let error = PaginatorView::from_json(&json!({"path": "/", "per_page": 1})).unwrap_err();
    assert_eq!(error.to_string(), "invalid paginator field: prev_cursor");

    let malformed_url = json!({
        "data": [],
        "path": "/places",
        "first_page_url": "/different-path?city_page=1",
        "per_page": 2,
        "current_page": 1,
        "from": null,
        "to": null,
        "prev_page_url": null,
        "next_page_url": null
    });
    let error = PaginatorView::from_json(&malformed_url).unwrap_err();
    assert_eq!(error.to_string(), "invalid paginator field: first_page_url");
}
