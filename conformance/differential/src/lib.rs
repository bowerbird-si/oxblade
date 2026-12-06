//! Differential tests against published oxblade v0.3.3.

#[cfg(test)]
extern crate oxblade_v033 as oxblade;

#[cfg(test)]
use oxblade_conformance::{Case, Expected, Renderer, check, default_cases_dir, load_cases};

#[cfg(test)]
#[path = "../../runner/src/adapter.rs"]
mod adapter;

#[test]
fn renders_and_unregistered_work_match_the_published_corpus() -> Result<(), String> {
    let cases = load_cases(&default_cases_dir())?;
    for case in &cases {
        let baseline = adapter::EnvironmentRenderer.render(case);
        assert!(baseline.is_ok(), "{}: {baseline:?}", case.id);
        assert_eq!(
            oxblade_conformance::EnvironmentRenderer.render(case),
            baseline,
            "{} without registration",
            case.id,
        );
        compare_registered(case, &baseline);
        if let Ok(expected @ Expected::Html(_)) = &baseline {
            assert_eq!(
                minimum_work(case, expected, adapter::render_at_work_limit)?,
                minimum_work(case, expected, oxblade_conformance::render_at_work_limit)?,
                "{} minimum work ceiling",
                case.id,
            );
            assert_eq!(
                adapter::fixture_check_errors(case)?,
                oxblade_conformance::fixture_check_errors(case)?,
                "{} checker diagnostics",
                case.id,
            );
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../crates/oxblade/tests/structural/fixtures.rs"]
mod structural_fixtures;

#[test]
fn stock_and_registered_renders_match_the_marker_fixtures() {
    use serde_json::json;

    for &(name, source, _) in structural_fixtures::FIXTURES {
        let case = Case {
            id: format!("markers/{name}"),
            path: Default::default(),
            template: source.into(),
            views: vec![oxblade_conformance::View {
                path: "child.blade.html".into(),
                template: "<textarea>".into(),
            }],
            data: [
                ("rows".into(), json!([1])),
                ("a".into(), json!(1)),
                ("b".into(), json!(2)),
                ("html".into(), json!({"$html": "<textarea>"})),
                ("closer".into(), json!({"$html": "</li>"})),
            ]
            .into_iter()
            .collect(),
            setup: Default::default(),
            expected: Expected::Html(Vec::new()),
        };
        let baseline = adapter::EnvironmentRenderer.render(&case);
        assert!(baseline.is_ok(), "{name}: {baseline:?}");
        assert_eq!(
            oxblade_conformance::EnvironmentRenderer.render(&case),
            baseline,
            "{name}"
        );
        compare_registered(&case, &baseline);
    }
}

#[cfg(test)]
fn compare_registered(case: &Case, baseline: &Result<Expected, String>) {
    for enabled in [None, Some(false)] {
        assert_eq!(
            &oxblade_conformance::MarkersRenderer { enabled }.render(case),
            baseline,
            "{} with registered markers, request flag {enabled:?}",
            case.id,
        );
    }

    let actual = oxblade_conformance::MarkersRenderer {
        enabled: Some(true),
    }
    .render(case);
    if let Ok(Expected::Html(stock)) = baseline {
        let mut expected = stock.clone();
        for &(offset, count) in spaces_preserved_by_markers(&case.id).iter().rev() {
            expected.splice(offset..offset, std::iter::repeat_n(b' ', count));
        }
        assert_eq!(
            actual,
            Ok(Expected::Html(expected)),
            "{} with marker bytes stripped",
            case.id
        );
    } else {
        assert_eq!(&actual, baseline, "{} with markers enabled", case.id);
    }
}

// Markers remain in the output when Blade trims the start of each view.
// An initial comment shields following spaces from that trim, even inside a
// component. Pin the exact spaces that survive stripping those comments.
#[cfg(test)]
fn spaces_preserved_by_markers(id: &str) -> &'static [(usize, usize)] {
    match id {
        "directives/auth-alternate"
        | "directives/dump-and-dd-in-inactive-branch"
        | "directives/foreach-empty"
        | "directives/guest-alternate"
        | "directives/isset-multiple"
        | "directives/switch-default"
        | "directives/switch-fallthrough"
        | "markers/forelse-empty"
        | "markers/guest"
        | "markers/switch-default" => &[(0, 1)],
        "wp49/conditional-closers"
        | "wp55/fractional-prop"
        | "wp55/include-forwarded-prop"
        | "wp55/typed-prop"
        | "wp55/untyped-prop" => &[(0, 4)],
        "examples/b03-switch" => &[(0, 8)],
        "wp49/strict-arithmetic" => &[(0, 4), (17, 4)],
        "wp53/offset-grid" => &[(0, 4), (29, 4)],
        _ => &[],
    }
}

#[cfg(test)]
fn minimum_work(
    case: &Case,
    expected: &Expected,
    render: impl Fn(&Case, Option<usize>) -> Result<Expected, String>,
) -> Result<usize, String> {
    let (mut low, mut high) = (0, oxblade::engine::RECOMMENDED_WORK_LIMIT / 100);
    assert_eq!(&render(case, Some(high))?, expected, "{}", case.id);
    while low < high {
        let middle = low + (high - low) / 2;
        match render(case, Some(middle)) {
            Ok(actual) if &actual == expected => high = middle,
            Err(error) if error.starts_with("Limit:") && error.contains("work") => {
                low = middle + 1;
            }
            outcome => return Err(format!("{} at work ceiling {middle}: {outcome:?}", case.id)),
        }
    }
    Ok(low)
}
