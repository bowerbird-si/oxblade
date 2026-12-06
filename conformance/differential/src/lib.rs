//! Differential tests against published oxblade v0.3.3.

#[cfg(test)]
extern crate oxblade_v033 as oxblade;

#[cfg(test)]
use oxblade_conformance::{Case, Expected, Renderer, check, default_cases_dir, load_cases};

#[cfg(test)]
#[path = "../../runner/src/adapter.rs"]
mod adapter;

#[test]
fn renders_work_and_checker_errors_match_the_published_corpus() -> Result<(), String> {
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
        if matches!(baseline, Ok(Expected::Error(_))) {
            compare_render_diagnostics(case)?;
        }
        if let Ok(expected @ Expected::Html(_)) = &baseline {
            let minimum = minimum_work(case, expected, adapter::render_at_work_limit)?;
            assert_eq!(
                minimum_work(case, expected, oxblade_conformance::render_at_work_limit)?,
                minimum,
                "{} unregistered minimum work ceiling",
                case.id,
            );
            // Match the stock request shape. An explicit flag requires an inherited
            // budget, which can select a different render path even without markers.
            // Two probes at the known boundary suffice instead of another search.
            let renderer = oxblade_conformance::MarkersRenderer {
                enabled: None,
                keys: false,
            };
            assert_eq!(
                renderer.render_at_work_limit(case, Some(minimum)).as_ref(),
                Ok(expected),
                "{} registered at work ceiling {minimum}",
                case.id,
            );
            if let Some(below) = minimum.checked_sub(1) {
                let result = renderer.render_at_work_limit(case, Some(below));
                assert!(
                    matches!(&result, Err(error) if is_work_limit(error)),
                    "{} registered at work ceiling {below}: {result:?}",
                    case.id,
                );
            }

            // Compare multisets rather than relying on diagnostic traversal order.
            let mut checker_errors = adapter::fixture_check_errors(case)?;
            checker_errors.sort_unstable();
            for (registration, mut actual) in [
                (
                    "without registration",
                    oxblade_conformance::fixture_check_errors(case)?,
                ),
                (
                    "with registration",
                    oxblade_conformance::registered_fixture_check_errors(case)?,
                ),
            ] {
                actual.sort_unstable();
                assert_eq!(
                    actual, checker_errors,
                    "{} checker diagnostics {registration}",
                    case.id
                );
            }
        }
    }
    Ok(())
}

#[test]
fn frames_on_corpus_matches_stock() -> Result<(), String> {
    let instrumented = oxblade_conformance::MarkersRenderer {
        enabled: Some(false),
        keys: true,
    };
    for case in load_cases(&default_cases_dir())? {
        assert_eq!(
            instrumented.render(&case),
            adapter::EnvironmentRenderer.render(&case),
            "{} with frames on",
            case.id,
        );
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

#[test]
fn registered_but_off_expansion_preserves_the_published_error_location() -> Result<(), String> {
    let case = Case {
        id: "markers/generated-render-error".into(),
        path: Default::default(),
        template: "@demo()".into(),
        views: Vec::new(),
        data: Default::default(),
        setup: [("register".into(), serde_json::json!("differential-demo"))]
            .into_iter()
            .collect(),
        expected: Expected::Error(String::new()),
    };
    let diagnostic = compare_render_diagnostics(&case)?;
    assert!(
        diagnostic
            .as_deref()
            .is_some_and(|message| message.ends_with("/template.blade.html:2:13")),
        "{diagnostic:?}"
    );
    Ok(())
}

#[cfg(test)]
fn compare_render_diagnostics(case: &Case) -> Result<Option<String>, String> {
    let baseline = adapter::fixture_render_diagnostic(case)?;
    assert!(
        baseline.is_some(),
        "{} did not produce a render diagnostic",
        case.id
    );
    assert_eq!(
        oxblade_conformance::fixture_render_diagnostic(case)?,
        baseline,
        "{} without registration",
        case.id
    );
    for enabled in [None, Some(false)] {
        assert_eq!(
            oxblade_conformance::MarkersRenderer {
                enabled,
                keys: false
            }
            .render_diagnostic(case)?,
            baseline,
            "{} error location with registered markers, request flag {enabled:?}",
            case.id,
        );
    }
    Ok(baseline)
}

#[cfg(test)]
fn compare_registered(case: &Case, baseline: &Result<Expected, String>) {
    for enabled in [None, Some(false)] {
        assert_eq!(
            &oxblade_conformance::MarkersRenderer {
                enabled,
                keys: false
            }
            .render(case),
            baseline,
            "{} with registered markers, request flag {enabled:?}",
            case.id,
        );
    }

    let actual = oxblade_conformance::MarkersRenderer {
        enabled: Some(true),
        keys: false,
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
        | "markers/directive-null-literal"
        | "markers/directive-tag-literal"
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
            Err(error) if is_work_limit(&error) => {
                low = middle + 1;
            }
            outcome => return Err(format!("{} at work ceiling {middle}: {outcome:?}", case.id)),
        }
    }
    Ok(low)
}

#[cfg(test)]
fn is_work_limit(error: &str) -> bool {
    error.starts_with("Limit:") && error.contains("work")
}

#[test]
fn key_hook_seeds_compare_bytes_and_minimum_work() -> Result<(), String> {
    for source in [
        "<div wire:key=\"row-{{ 'a&b' }}\">A</div>",
        " wire:key='{{ 'raw' }}' wire:key=unquoted",
        "<script> wire:key=\"x\" wire:key=\"x\"</script>",
        "@forelse(row in [1]) <i wire:key=\"{{ row }}\"></i>@empty empty @endforelse",
        "@foreach(row in [1, 2]) @mount @endforeach",
        "@while(true) @mount @break @endwhile",
        "<x-shell wire:key=\"bag\">@mount</x-shell>",
    ] {
        let case = Case {
            id: "keys".into(),
            path: Default::default(),
            template: source.into(),
            views: vec![oxblade_conformance::View {
                path: "components/shell.blade.html".into(),
                template: "{{ slot }}".into(),
            }],
            data: Default::default(),
            setup: [("register".into(), serde_json::json!("smart-keys"))]
                .into_iter()
                .collect(),
            expected: Expected::Html(Vec::new()),
        };
        let baseline = adapter::EnvironmentRenderer.render(&case);
        assert!(baseline.is_ok(), "{source}: {baseline:?}");
        assert_eq!(
            oxblade_conformance::EnvironmentRenderer.render(&case),
            baseline,
            "{source}"
        );
        let expected = baseline?;
        let stock_work = minimum_work(&case, &expected, adapter::render_at_work_limit)?;
        assert_eq!(
            minimum_work(&case, &expected, oxblade_conformance::render_at_work_limit)?,
            stock_work,
            "{source}: unregistered work",
        );

        // A request-owned budget can change fast-path eligibility. Compare the
        // explicitly flagged request against the release with the same budget shape.
        let stock_explicit_work = minimum_work(&case, &expected, |case, limit| {
            adapter::render_with_fixture_config(case, limit, Ok, |request| {
                use oxblade::engine::{Limits, RenderBudget};
                if request.budget.is_none() {
                    request.budget = Some(RenderBudget::new(Limits::default()));
                }
            })
        })?;
        for (enabled, expected_work) in [(None, stock_work), (Some(false), stock_explicit_work)] {
            let registered = oxblade_conformance::MarkersRenderer {
                enabled,
                keys: false,
            };
            assert_eq!(registered.render(&case)?, expected, "{source}");
            assert_eq!(
                minimum_work(&case, &expected, |case, limit| registered
                    .render_at_work_limit(case, limit))?,
                expected_work,
                "{source}: registered keys must not cost work with marker flag {enabled:?}",
            );
        }

        let enabled = oxblade_conformance::MarkersRenderer {
            enabled: Some(false),
            keys: true,
        };
        assert_eq!(enabled.render(&case)?, expected, "{source}");
        let measure = || {
            minimum_work(&case, &expected, |case, limit| {
                enabled.render_at_work_limit(case, limit)
            })
        };
        let enabled_work = measure()?;
        assert!(
            enabled_work > stock_explicit_work,
            "{source}: enabled keys must charge work"
        );
        assert_eq!(
            measure()?,
            enabled_work,
            "{source}: enabled work is deterministic"
        );
    }
    Ok(())
}
