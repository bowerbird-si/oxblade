//! Differential tests against published oxblade v0.3.3.

#[cfg(test)]
extern crate oxblade_v033 as oxblade;

#[cfg(test)]
use oxblade_conformance::{Case, Expected, Renderer, check, default_cases_dir, load_cases};

#[cfg(test)]
#[path = "../../runner/src/adapter.rs"]
mod adapter;

#[test]
fn unregistered_and_disabled_renders_match_the_published_corpus() -> Result<(), String> {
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
        assert_eq!(
            oxblade_conformance::DisabledMarkersRenderer.render(case),
            baseline,
            "{} with marker writes disabled",
            case.id,
        );
        if matches!(baseline, Ok(Expected::Html(_))) {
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
fn unregistered_and_disabled_renders_match_the_marker_fixtures() {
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
        assert_eq!(
            oxblade_conformance::DisabledMarkersRenderer.render(&case),
            baseline,
            "{name}"
        );
    }
}
