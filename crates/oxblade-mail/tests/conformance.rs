#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{lexer::DirectiveTable, parser, span::FileId};
use oxblade_mail::{
    HTML_COMPONENTS, TEXT_COMPONENTS, parse_markdown, render_html, render_html_with_theme,
    render_text, strip_tags,
};
use serde_json::Value;

fn fixtures() -> Value {
    serde_json::from_str(include_str!("../../../conformance/mail/fixtures.json")).unwrap()
}

fn assert_bytes(label: &str, actual: &str, expected: &str) {
    if actual == expected {
        return;
    }
    let byte = actual
        .bytes()
        .zip(expected.bytes())
        .position(|(actual, expected)| actual != expected)
        .unwrap_or(actual.len().min(expected.len()));
    let line = expected.bytes().take(byte).filter(|&b| b == b'\n').count();
    let excerpt = |value: &str| {
        value
            .lines()
            .skip(line.saturating_sub(1))
            .take(3)
            .collect::<Vec<_>>()
            .join("\n")
    };
    panic!(
        "{label} diverges at byte {byte}, line {}\nactual:   {:?}\nexpected: {:?}",
        line + 1,
        excerpt(actual),
        excerpt(expected),
    );
}

#[test]
fn markdown_matches_laravel() {
    for (name, fixture) in fixtures()["markdown"].as_object().unwrap() {
        let actual = parse_markdown(fixture["input"].as_str().unwrap());
        assert_bytes(name, &actual, fixture["expected"].as_str().unwrap());
    }
}

#[test]
fn messages_match_laravel_in_both_formats() {
    for (name, fixture) in fixtures()["messages"].as_object().unwrap() {
        let input = fixture["html_input"].as_str().unwrap();
        let actual = match fixture["theme"].as_str() {
            Some(theme) => render_html_with_theme(input, theme),
            None => render_html(input),
        };
        assert_bytes(name, &actual, fixture["html_expected"].as_str().unwrap());
        let actual = render_text(fixture["text_input"].as_str().unwrap());
        assert_bytes(name, &actual, fixture["text_expected"].as_str().unwrap());
    }
}

#[test]
fn text_helpers_match_php() {
    for (index, fixture) in fixtures()["texts"].as_array().unwrap().iter().enumerate() {
        let input = fixture["input"].as_str().unwrap();
        let label = format!("text case {index}");
        assert_bytes(
            &label,
            &strip_tags(input),
            fixture["stripped"].as_str().unwrap(),
        );
        assert_bytes(
            &label,
            &render_text(input),
            fixture["expected"].as_str().unwrap(),
        );
    }
}

#[test]
fn bundled_components_parse_as_oxblade() {
    for (format, components) in [("html", HTML_COMPONENTS), ("text", TEXT_COMPONENTS)] {
        for (name, source) in components {
            let parsed = parser::parse(FileId(0), source, &DirectiveTable::new());
            assert!(
                parsed.errors.is_empty(),
                "{format}/{name}: {:?}",
                parsed.errors
            );
        }
    }
}
