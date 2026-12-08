//! Differential tests against published oxblade v0.3.3.

#[cfg(test)]
extern crate oxblade_v033 as oxblade;

#[cfg(test)]
use oxblade_conformance::{Case, Expected, Renderer, check, default_cases_dir};

#[cfg(test)]
#[path = "../../runner/src/adapter.rs"]
mod adapter;

#[cfg(test)]
fn render_fixture_layers<'a>(
    env: &oxblade::engine::Environment<impl oxblade::loader::Loader>,
    name: &str,
    data: oxblade::value::ValueMap<'a>,
    request: &oxblade::engine::RequestContext<'a>,
    fragment: Option<&str>,
) -> oxblade::error::Result<String> {
    env.render_layers(name, [data], request, fragment)
}

#[cfg(test)]
fn has_release_baseline(case: &Case) -> bool {
    !case.setup.contains_key("shared_section_views")
        && !case.id.starts_with("issue-31/converted-")
        && !case.id.starts_with("issue-93/")
        && !case.id.starts_with("issue-122/")
        && case.id != "wp39/branch-collection-echo"
        && case.id != "wp49/strict-arithmetic"
        && case.id != "extensions/echo-source"
        && case.id != "compiler/comment-stripping-before-tags-and-directives"
        && case.id != "translations/group-and-nested-maps"
}

// The shared adapter's own tests also run against v0.3.3 in this crate.
#[cfg(test)]
fn load_cases(path: &std::path::Path) -> Result<Vec<Case>, String> {
    let mut cases = oxblade_conformance::load_cases(path)?;
    cases.retain(has_release_baseline);
    Ok(cases)
}

#[test]
fn renders_work_and_checker_errors_match_the_published_corpus() -> Result<(), String> {
    let cases = oxblade_conformance::load_cases(&default_cases_dir())?;
    for case in &cases {
        if !has_release_baseline(case) {
            // These fixtures exercise shared sections, echo-source transforms,
            // numeric lowering or migration helpers added since v0.3.3. Check every
            // registration mode against today's unregistered render.
            let baseline = oxblade_conformance::EnvironmentRenderer.render(case);
            assert!(baseline.is_ok(), "{}: {baseline:?}", case.id);
            compare_registered(case, &baseline);
            continue;
        }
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
        let stock = if has_release_baseline(&case) {
            adapter::EnvironmentRenderer.render(&case)
        } else {
            oxblade_conformance::EnvironmentRenderer.render(&case)
        };
        assert_eq!(
            instrumented.render(&case),
            stock,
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
            prepended_views: Vec::new(),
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
        if matches!(
            name,
            "relocated-closer-comment-lf"
                | "relocated-closer-comment-crlf-skipped"
                | "relocated-closer-comment-escape"
        ) {
            // #115/#119 strips Blade comments before statement scanning, matching Laravel
            // Blade's closer relocation instead of v0.3.3's space-masked behavior.
            let baseline = oxblade_conformance::EnvironmentRenderer.render(&case);
            assert!(baseline.is_ok(), "{name}: {baseline:?}");
            compare_registered(&case, &baseline);
            continue;
        }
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
        prepended_views: Vec::new(),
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
    assert_eq!(&actual, baseline, "{} with marker bytes stripped", case.id);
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

#[cfg(test)]
fn register_fixture_echo_source<L: oxblade::loader::Loader>(
    builder: oxblade::engine::EnvironmentBuilder<L>,
    _unused: bool,
) -> oxblade::engine::EnvironmentBuilder<L> {
    builder
}

#[cfg(test)]
fn shared_section_state() -> oxblade::engine::RenderState {
    unreachable!("shared section fixtures have no v0.3.3 baseline")
}

#[cfg(test)]
fn fixture_expansion_error() -> oxblade::error::Error {
    oxblade::error::Error::new(
        oxblade::error::ErrorKind::Limit,
        "collection expansion limit exceeded",
        None,
    )
}

#[test]
fn key_hook_seeds_compare_bytes_and_minimum_work() -> Result<(), String> {
    for (source, enabled_html) in [
        ("<div wire:key=\"row-{{ 'a&b' }}\">A</div>", None),
        (" wire:key='{{ 'raw' }}' wire:key=unquoted", None),
        ("<script> wire:key=\"x\" wire:key=\"x\"</script>", None),
        (
            "@forelse(row in [1]) <i wire:key=\"{{ row }}\"></i>@empty empty @endforelse",
            None,
        ),
        ("@foreach(row in [1, 2]) @mount @endforeach", None),
        ("@while(true) @mount @break @endwhile", None),
        ("<x-shell wire:key=\"bag\">@mount</x-shell>", None),
        ("@foreach(row in [])X@endforeach| @endforeach|", Some("|")),
        (
            "@foreach(row in [1])X@endforeach| @endforeach|",
            Some("X@endforeach| |"),
        ),
        (
            "@foreach(row in [1,2])X@endforeach| @endforeach|",
            Some("X@endforeach| X@endforeach| |"),
        ),
    ] {
        let case = Case {
            id: "keys".into(),
            path: Default::default(),
            template: source.into(),
            prepended_views: vec![],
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
        let framed = enabled_html.map_or(expected, |html| Expected::Html(html.as_bytes().to_vec()));
        assert_eq!(enabled.render(&case)?, framed, "{source}");
        let measure = || {
            minimum_work(&case, &framed, |case, limit| {
                enabled.render_at_work_limit(case, limit)
            })
        };
        let enabled_work = measure()?;
        assert!(
            enabled_html.is_some() || enabled_work > stock_explicit_work,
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
