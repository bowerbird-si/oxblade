use oxblade::check::{Diagnostic, DiagnosticKind};

use super::*;

#[test]
#[allow(clippy::unwrap_used)]
fn rendered_corpus_has_no_checker_errors() {
    let cases = crate::load_cases(&crate::default_cases_dir()).unwrap();
    let mut failures = Vec::new();
    let mut checked = 0;
    for case in &cases {
        match EnvironmentRenderer.render(case) {
            Ok(Expected::Error(actual)) => {
                if !matches!(&case.expected, Expected::Error(expected) if expected == &actual) {
                    failures.push(format!("{}: render failed: {actual}", case.id));
                }
                continue;
            }
            Ok(Expected::Html(_)) => {}
            Err(error) => {
                failures.push(format!("{}: render failed: {error}", case.id));
                continue;
            }
        }
        match super::check_fixtures::fixture_diagnostics(case) {
            Ok(diagnostics) => {
                checked += 1;
                let mut actual = error_pairs(&diagnostics);
                actual.sort_unstable();
                let mut expected = expected_checker_errors(&case.id).to_vec();
                expected.sort_unstable();
                if actual != expected {
                    failures.push(format!(
                        "{}: expected {expected:?}, found {actual:?}",
                        case.id
                    ));
                }
            }
            Err(error) => failures.push(format!("{}: {error}", case.id)),
        }
    }
    assert_eq!(
        checked,
        cases
            .iter()
            .filter(|case| matches!(case.expected, Expected::Html(_)))
            .count(),
        "every successful fixture must be checked: {}",
        failures.join("\n")
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn error_pairs(diagnostics: &[Diagnostic]) -> Vec<(&'static str, &str)> {
    diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind == DiagnosticKind::Error)
        .map(|diagnostic| (diagnostic.code, diagnostic.message.as_str()))
        .collect()
}

/// Checks a corpus case and returns its checker errors, minus the case's exact expected differences.
///
/// Each expected difference removes one matching error, so repeated or new errors remain.
pub fn fixture_check_errors(case: &crate::Case) -> Result<Vec<String>, String> {
    check_errors_with_fixture_config(case, Ok)
}

pub(crate) fn check_errors_with_fixture_config<'case>(
    case: &'case Case,
    configure: impl FnOnce(
        EnvironmentBuilder<CaseLoader<'case>>,
    ) -> Result<EnvironmentBuilder<CaseLoader<'case>>, String>,
) -> Result<Vec<String>, String> {
    let diagnostics = super::check_fixtures::diagnostics_with_fixture_config(case, configure)?;
    let mut expected = expected_checker_errors(&case.id).to_vec();
    Ok(error_pairs(&diagnostics)
        .into_iter()
        .filter(|pair| {
            if let Some(at) = expected.iter().position(|known| known == pair) {
                expected.swap_remove(at);
                false
            } else {
                true
            }
        })
        .map(|(code, message)| format!("[{code}] {message}"))
        .collect())
}

// These are intentional differences between static checking and a successful render on one input.
// Compare the whole multiset of error codes and messages: a missing, repeated, or extra error fails.
fn expected_checker_errors(case: &str) -> &'static [(&'static str, &'static str)] {
    const DEBUG: (&str, &str) = ("debug-directive", "debug directive remains in the template");
    const OPTION_EQ: (&str, &str) = (
        "operator-types",
        "Eq cannot combine Option<String> and String",
    );
    if let Some(case) = case.strip_prefix("compiler-whitespace/") {
        let suffixes = [
            "cr",
            "crlf",
            "double-lf",
            "eof",
            "inline",
            "mixed-case",
            "no-break-space",
            "padded-crlf",
            "tab",
        ];
        let variant = |base: &str| {
            case.strip_prefix(base)
                .is_some_and(|suffix| suffixes.contains(&suffix))
        };
        // Production policy forbids debug directives even in an inactive branch.
        if variant("inactive-debug-") {
            return &[DEBUG, DEBUG];
        }
        // A statically named non-optional include is checked independently of its guard.
        if variant("include-when-") || variant("include-unless-") {
            return &[("missing-include", "cannot resolve template absent")];
        }
    }
    match case {
        "directives/dump-and-dd-in-inactive-branch" => &[DEBUG, DEBUG],
        // The checker never runs should_render. It checks the first alert's view
        // without a label, although the constructor gate skips that tag in this fixture.
        "components/class-skips-slots" => &[("unknown-name", "unknown name `label`")],
        // The same hook skips the alert before it tries to load the known missing source.
        // The static contract still requires that source for any invocation that renders.
        "directives/component-skips-slot" => &[(
            "missing-class-view",
            "class component `<x-alert>` cannot resolve view `components.alert`",
        )],
        // A successful sample does not rule out false from these fallible formatting helpers.
        "formatting/number-locales-and-spelling" => &[
            (
                "operator-types",
                "Add cannot combine String | Bool and String",
            ),
            (
                "operator-types",
                "Add cannot combine String | Bool and String | Bool",
            ),
        ],
        "formatting/php-escaping-and-codecs" => &[(
            "operator-types",
            "Add cannot combine String and String | Bool",
        )],
        // PHP-style mixed arms may render for these inputs, but Rust expressions require
        // compatible branch types. php::echo does not change the type rules inside its operand.
        "issue-31/prop-echo-branches" => &[("branch-type", "branch types String and Bool differ")],
        "issue-31/untyped-props" => &[("branch-type", "branch types String and Int differ")],
        // These icon-view comparisons need to guard or unwrap their optional props.
        "spec-syntax/05-panel"
        | "spec-syntax/06-header"
        | "spec-syntax/11-alpine"
        | "spec-syntax/15-ws" => &[OPTION_EQ, OPTION_EQ],
        // A lazy fallback may avoid the TODO on this input, but the migration marker is an error.
        "wp23/attribute-bag" => &[("migration-todo", "unresolved migration TODO")],
        _ => &[],
    }
}
