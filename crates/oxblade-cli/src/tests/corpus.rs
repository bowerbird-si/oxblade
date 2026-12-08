use std::{fs, path::Path};

use oxblade_conformance::{
    Case, EnvironmentRenderer, Expected, Renderer, default_cases_dir, fixture_check_errors,
    load_cases,
};

use super::*;

// These legacy writes and untyped ordering comparisons retain a v0.3.3 visible
// failure, not a new pending marker or silent coercion. Unproven ordering
// operands are #123; template-created collection handles (#122) now resolve
// the caller-write-* fixtures cleanly to `7|7`.
fn legacy_migration_render_error(id: &str) -> Option<&'static str> {
    if id == "issue-31/converted-comparisons" {
        return Some("expected integer, got string");
    }
    Some(match id.strip_prefix("issue-93/")? {
        "review-data-get-object-default"
        | "review-data-get-null-wildcard"
        | "switch-cast-default" => "unknown function `data_get`",
        "switch-shadowed-counter" => "`i` is not a mutable local binding",
        "conditional-index-json-shape" | "conditional-nested-autovivification" => {
            "`n` is not a mutable local binding"
        }
        "conditional-nested-append" => "undefined variable or constant `a`",
        "first-indexed-write" => "`a` is not a mutable local binding",
        "nested-named-write" => "`field` is not a mutable local binding",
        "nested-named-coalesce" => "`widget` is not a mutable local binding",
        "nested-named-foreach" => "`details` is not a mutable local binding",
        _ => return None,
    })
}

fn without_location(message: &str) -> &str {
    message
        .split_once(" at ")
        .map_or(message, |(message, _)| message)
}

fn check_legacy_migration_render_error(case: &mut Case, expected: &str) -> String {
    case.setup.insert(
        "expected_render_error".into(),
        serde_json::Value::String(expected.into()),
    );
    let actual = EnvironmentRenderer.render(case);
    let Ok(Expected::Error(message)) = actual else {
        panic!("{}: expected {expected}, got {actual:?}", case.id);
    };
    assert_eq!(
        without_location(&message),
        expected,
        "{}: {}",
        case.id,
        case.template
    );
    message
}

// These are results on main, not new PHP parity claims.
fn main_render_difference(id: &str) -> Option<&'static str> {
    Some(match id {
        "issue-93/switch-escaped-key" => "0\n",
        "issue-93/nested-named-attribute-keys" => {
            "2=\"ignore\"    title=\"Name\"    class=\"form-control\"    2=\"object\""
        }
        _ => return None,
    })
}

fn legacy_migration_checker_errors(id: &str) -> Vec<String> {
    let missing_data_get = match id {
        "issue-93/review-data-get-null-wildcard" | "issue-93/switch-cast-default" => 1,
        "issue-93/review-data-get-object-default" => 2,
        _ => 0,
    };
    if missing_data_get != 0 {
        return vec!["[unknown-helper] unknown helper `data_get`".into(); missing_data_get];
    }
    if id == "issue-93/switch-shadowed-counter" {
        return vec![
            "[immutable-binding] `i` must be declared with `let mut` before mutation".into(),
        ];
    }
    let (binding, count) = match id.strip_prefix("issue-93/") {
        Some("caller-write-aware" | "caller-write-partial-tree") => ("bag", 1),
        Some("nested-named-coalesce") => ("widget", 3),
        Some("nested-named-conditional") => ("field", 1),
        Some("nested-named-foreach") => ("details", 2),
        Some("nested-named-write") => ("field", 2),
        _ => return Vec::new(),
    };
    vec![
        format!("[immutable-binding] `{binding}` must be declared with `let mut` before mutation");
        count
    ]
}

#[test]
fn migrated_corpus_matches_laravel() {
    let (mut clean, mut pending, mut excepted) = (0, 0, 0);
    let mut failures = Vec::new();
    for mut case in load_cases(&default_cases_dir()).unwrap() {
        let todos = migrate_case(&mut case);
        if todos != 0 {
            pending += 1;
            continue;
        }
        if let Some(expected) = legacy_migration_render_error(&case.id) {
            check_legacy_migration_render_error(&mut case, expected);
            excepted += 1;
            continue;
        }
        if let Some(expected) = main_render_difference(&case.id) {
            assert_eq!(
                EnvironmentRenderer.render(&case),
                Ok(Expected::Html(expected.as_bytes().into())),
                "{}",
                case.id
            );
            excepted += 1;
            continue;
        }
        match EnvironmentRenderer.render(&case) {
            Ok(actual @ Expected::Html(_))
                if case.id != "extensions/source-hooks" && actual == case.expected =>
            {
                clean += 1;
            }
            Ok(Expected::Html(actual))
                if case.id == "extensions/source-hooks"
                    && source_hook_difference(&case.expected, &actual) =>
            {
                excepted += 1;
            }
            Ok(actual @ Expected::Error(_)) if actual == case.expected => {
                excepted += 1;
                let reason = if case.setup.contains_key("expected_render_error") {
                    "documented oxblade divergence"
                } else {
                    "intentional oracle error"
                };
                eprintln!("{}: {reason} ({})", case.id, describe(&actual));
            }
            result => failures.push(format!(
                "{}: expected {}, got {}\n{}",
                case.id,
                describe(&case.expected),
                result.map_or_else(|error| error, |actual| describe(&actual)),
                case.template
            )),
        }
    }
    eprintln!(
        "Migrated corpus: {clean} clean, {pending} pending, {excepted} excepted, {} failures",
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn migrated_corpus_checks_clean() {
    let mut failures = Vec::new();
    let mut count = 0;
    for mut case in load_cases(&default_cases_dir()).unwrap() {
        if migrate_case(&mut case) != 0 {
            continue;
        }
        count += 1;
        let actual = fixture_check_errors(&case);
        // Some migrated fixtures intentionally retain an error. Require the
        // exact corresponding diagnostic.
        let expected = match (case.id.as_str(), &case.expected) {
            ("compiler-whitespace/switch-no-break-space", Expected::Error(class))
                if class == "ParseError" =>
            {
                Err("non-ASCII whitespace before the first switch arm".to_owned())
            }
            ("placeholder-tokens/verbatim-raw-echo", Expected::Error(_)) => Ok(vec![
                "[untrusted-html] raw echo requires trusted HTML, found String".to_owned(),
            ]),
            ("directives/expected-missing-view", Expected::Error(class))
                if class == "InvalidArgumentException" =>
            {
                Ok(vec![
                    "[missing-include] cannot resolve template missing".to_owned(),
                ])
            }
            _ => Ok(legacy_migration_checker_errors(&case.id)),
        };
        if actual != expected {
            if let (Ok(errors), Ok(expected)) = (&actual, &expected)
                && expected.is_empty()
            {
                failures.extend(errors.iter().map(|error| format!("{}: {error}", case.id)));
            } else {
                failures.push(format!(
                    "{}: expected {expected:?}, got {actual:?}",
                    case.id
                ));
            }
        }
    }
    eprintln!("Checker ran on {count} zero-pending migrations");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn migrate_case(case: &mut Case) -> usize {
    migrate_case_with_fallback(case).0
}

fn migrate_case_with_fallback(case: &mut Case) -> (usize, bool) {
    let mut config = fixture_config(case);
    let entry = case.path.join("template.blade.php");
    config.view_bindings.extend(
        &fs::read_to_string(&entry).unwrap(),
        &config.extensions.rename,
    );
    for (directory, views) in std::iter::once((Path::new("views"), &case.views)).chain(
        case.prepended_views
            .iter()
            .map(|(directory, views)| (directory.as_path(), views)),
    ) {
        for view in views {
            let source = fs::read_to_string(
                case.path
                    .join(directory)
                    .join(view.path.with_extension("php")),
            )
            .unwrap();
            config
                .view_bindings
                .extend(&source, &config.extensions.rename);
        }
    }
    let migrate_view = |path: &Path| {
        let input = fs::read_to_string(path).unwrap();
        let (output, report, _) = migration::migrate(&input, path.to_str().unwrap(), &config);
        (output, report.pending, report.object_fallback)
    };
    let (template, mut todos, mut fallback) = migrate_view(&entry);
    case.template = template;
    for (directory, views) in std::iter::once((Path::new("views"), &mut case.views)).chain(
        case.prepended_views
            .iter_mut()
            .map(|(directory, views)| (directory.as_path(), views)),
    ) {
        for view in views {
            let (template, count, object) = migrate_view(
                &case
                    .path
                    .join(directory)
                    .join(view.path.with_extension("php")),
            );
            view.template = template;
            todos += count;
            fallback |= object;
        }
    }
    (todos, fallback)
}

#[test]
fn placeholder_templates_migrate_byte_for_byte() {
    let ids = [
        "placeholder-tokens/verbatim-escaped-echo",
        "placeholder-tokens/verbatim-raw-echo",
        "placeholder-tokens/verbatim-comment",
        "placeholder-tokens/verbatim-spaced-echo",
        "placeholder-tokens/parent-render-local",
        "placeholder-tokens/parent-shared",
    ];
    let mut count = 0;
    for case in load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .filter(|case| ids.contains(&case.id.as_str()))
    {
        count += 1;
        let sources = std::iter::once(case.path.join("template.blade.php")).chain(
            case.views.iter().map(|view| {
                case.path
                    .join("views")
                    .join(view.path.with_extension("php"))
            }),
        );
        for path in sources {
            let input = fs::read_to_string(&path).unwrap();
            let (output, report, _) =
                migration::migrate(&input, path.to_str().unwrap(), &Config::default());
            assert_eq!(report.pending, 0, "{}: {output}", path.display());
            assert_eq!(output, input, "{}", path.display());
        }
    }
    assert_eq!(count, ids.len());
}

#[test]
fn wp50_regression_fixtures_migrate_without_pending_work() {
    for mut case in load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .filter(|case| {
            matches!(
                case.id.as_str(),
                "wp50/key-preserving-collections"
                    | "wp50/collection-keys"
                    | "wp47/collection-method-echo"
                    | "examples/h07-dynamic-and-legacy-components"
                    | "spec-by-example/e13-dynamic"
                    | "extensions/view-events"
                    | "extensions/source-hooks"
            )
        })
    {
        assert_eq!(migrate_case(&mut case), 0, "{}: {}", case.id, case.template);
    }
}

#[test]
fn wp52_registered_fixtures_migrate_and_match_laravel() {
    check_migrated_fixtures([
        "examples/l02-custom-directives-and-conditions",
        "spec-by-example/e17-directives",
        "compiler/include-alias-nested-data",
        "directives/include-alias",
        "extensions/include-alias",
    ]);
}

#[test]
fn wp52_dynamic_numeric_fixtures_check_and_match_laravel() {
    check_migrated_fixtures([
        "components/tag-attributes-and-typed-literals",
        "examples/h05-shorthand-alpine-and-bare-attributes",
        "examples/n01-a-city-card-in-a-loop",
        "spec-syntax/10-format",
        "wp49/strict-arithmetic",
    ]);
}

#[test]
fn wp53_render_regressions_match_laravel_and_check_clean() {
    check_migrated_fixtures([
        "wp53/guarded-member-list",
        "wp53/offset-grid",
        "wp53/status-badge",
        "wp53/attribute-offsets",
        "wp53/dynamic-offsets",
        "wp53/common-collection-methods",
        "spec-syntax/06-header",
    ]);
}

#[test]
fn wp55_migrated_bounds_and_array_search_match_laravel() {
    check_migrated_fixtures([
        "wp55/untyped-prop",
        "wp55/include-forwarded-prop",
        "wp55/fractional-prop",
        "wp55/typed-prop",
        "wp55/range-comparisons",
        "wp55/numeric-while",
        "wp55/php-helpers",
    ]);
}

#[test]
fn wp55_non_numeric_prop_reports_the_same_located_error_after_migration() {
    let mut case = load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .find(|case| case.id == "wp55/non-numeric-prop")
        .unwrap();
    assert_eq!(
        EnvironmentRenderer.render(&case).as_ref(),
        Ok(&case.expected)
    );

    assert_eq!(migrate_case(&mut case), 0);
    assert_eq!(fixture_check_errors(&case), Ok(Vec::new()));
    assert_eq!(EnvironmentRenderer.render(&case), Ok(case.expected));
}

fn check_migrated_fixtures<const N: usize>(ids: [&str; N]) {
    let mut count = 0;
    for mut case in load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .filter(|case| ids.contains(&case.id.as_str()))
    {
        count += 1;
        assert_eq!(migrate_case(&mut case), 0, "{}: {}", case.id, case.template);
        assert_eq!(
            fixture_check_errors(&case),
            Ok(legacy_migration_checker_errors(&case.id)),
            "{}: {}",
            case.id,
            case.template
        );
        assert_eq!(
            EnvironmentRenderer.render(&case),
            Ok(
                main_render_difference(&case.id).map_or(case.expected, |value| Expected::Html(
                    value.as_bytes().into()
                ))
            ),
            "{}",
            case.id
        );
    }
    assert_eq!(count, N);
}

fn describe(outcome: &Expected) -> String {
    match outcome {
        Expected::Html(bytes) => format!("{:?}", String::from_utf8_lossy(bytes)),
        Expected::Error(class) => format!("error {class}"),
    }
}

fn fixture_config(case: &Case) -> Config {
    // The oracle tags collection objects in the view model. Rust receives
    // them as lists/maps and needs the same [types] contract as an app.
    Config {
        extensions: fixture_extensions(
            case.setup
                .get("register")
                .and_then(serde_json::Value::as_str)
                == Some("extensions"),
        ),
        types: case
            .data
            .iter()
            .filter(|(_, value)| value.get("$collection").is_some())
            .map(|(key, _)| (crate::php::name(key), crate::php::Ty::Collection))
            .collect(),
        ..Config::default()
    }
}

fn source_hook_difference(expected: &Expected, actual: &[u8]) -> bool {
    // Rust precompilers intentionally protect @code. Both hook pipelines must still
    // transform the top line, preserve @verbatim and remove the Blade comment.
    let Expected::Html(expected) = expected else {
        return false;
    };
    expected.strip_suffix(b"WP14_PREPARED.\n") == actual.strip_suffix(b"WP14_COMPILED.\n")
        && expected.ends_with(b"WP14_PREPARED.\n")
}

fn check_wp49(name: &str) {
    let id = format!("wp49/{name}");
    let mut case = load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .find(|case| case.id == id)
        .unwrap();
    let migrate = |path: &Path| {
        let input = fs::read_to_string(path).unwrap();
        let (output, report, _) =
            migration::migrate(&input, path.to_str().unwrap(), &Config::default());
        assert_eq!(report.pending, 0, "{output}");
        output
    };
    case.template = migrate(&case.path.join("template.blade.php"));
    for view in &mut case.views {
        view.template = migrate(
            &case
                .path
                .join("views")
                .join(view.path.with_extension("php")),
        );
    }
    let rendered = EnvironmentRenderer.render(&case);
    assert!(
        rendered.as_ref().is_ok_and(|value| *value == case.expected),
        "expected {}, got {}\n{}",
        describe(&case.expected),
        rendered.map_or_else(|error| error, |actual| describe(&actual)),
        case.template
    );
}

#[test]
fn wp49_match_array_arms_compile() {
    check_wp49("match-map");
}

#[test]
fn wp49_php_conditional_closers_compile() {
    check_wp49("conditional-closers");
}

#[test]
fn wp49_component_event_attributes_migrate_echoes() {
    check_wp49("component-events");
}

#[test]
fn wp49_complete_branches_share_php_variables() {
    check_wp49("branch-assignments");
}

#[test]
fn wp49_strict_arithmetic_preserves_runtime_numeric_types() {
    check_wp49("strict-arithmetic");

    let input = include_str!(
        "../../../../conformance/cases/wp49/strict-arithmetic/views/components/arithmetic.blade.php"
    );
    let (output, _, _) = migration::migrate(input, "arithmetic.blade.php", &Config::default());
    assert_eq!(
        output,
        include_str!(
            "../../../../conformance/cases/wp49/strict-arithmetic/views/components/arithmetic.blade.html"
        )
    );

    let (output, report, _) = migration::migrate(
        "{{ ($first + $second) !== $third }}",
        "reverse.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(
        output,
        "{{ php::echo(![php::add(first, second)].contains_strict(third)) }}"
    );
}

#[test]
fn wp67_migrated_row_arithmetic_matches_laravel() {
    check_migrated_fixtures([
        "issue-31/converted-row-arithmetic",
        "issue-31/converted-row-non-numeric",
    ]);

    let input = include_str!(
        "../../../../conformance/cases/issue-31/converted-row-arithmetic/views/components/zz/rows.blade.php"
    );
    let (output, report, _) = migration::migrate(input, "rows.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(
        output,
        include_str!(
            "../../../../conformance/cases/issue-31/converted-row-arithmetic/views/components/zz/rows.blade.html"
        )
    );
}

#[test]
fn wp67_emits_explicit_php_arithmetic_and_comparisons() {
    let (output, report, _) = migration::migrate(
        "{{ $a + $b }} {{ $a - $b }} {{ $a * $b }} {{ $a / $b }} {{ $a % $b }} {{ -$b }} {{ +$b }} {{ -$a }} \
         @if($a < $b || $a <= 2 || 1.0 > 2 || '3' >= '2' || $a == 2 || $b != '2.5') yes @endif",
        "operators.blade.php",
        &Config {
            types: [
                ("a".into(), crate::php::Ty::Int),
                ("b".into(), crate::php::Ty::String),
            ]
            .into(),
            ..Config::default()
        },
    );
    assert_eq!(report.pending, 0, "{output}");
    for expected in [
        "php::add(a, b)",
        "php::sub(a, b)",
        "php::mul(a, b)",
        "php::div(a, b)",
        "php::rem(a, b)",
        "php::neg(b)",
        "{{ -a }}",
        "php::pos(b)",
        "php::rel('<', a, b)",
        "a <= 2",
        "php::rel('>', 1.0, 2)",
        "php::rel('>=', '3', '2')",
        "a == 2",
        "!php::loose_eq(b, '2.5')",
    ] {
        assert!(output.contains(expected), "missing {expected} in {output}");
    }
}

#[test]
fn wp67_converted_comparisons_match_laravel() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    // Untyped caller inputs keep v0.3.3's visible render error (#123).
    let mut case = load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .find(|case| case.id == "issue-31/converted-comparisons")
        .unwrap();
    assert_eq!(migrate_case(&mut case), 0, "{}", case.template);
    check_legacy_migration_render_error(&mut case, "expected integer, got string");

    let (output, report, _) = migration::migrate(
        "{{ '2' <=> '10' }} {{ 2 <=> '3' }} {{ 2.0 <=> 2 }}",
        "comparisons.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(
        output,
        "{{ php::spaceship('2', '10') }} {{ php::spaceship(2, '3') }} {{ php::spaceship(2.0, 2) }}"
    );

    // Proven-plain literal pairs still lower through php::spaceship and php::rel.
    let proven = "@foreach ([['2', '10'], [2, '3'], [2, 2.5], [2.5, 2], [2.0, 2], [2, '10 apples'], ['!', 2]] as $pair)\
{{ $pair[0] <=> $pair[1] }}:{{ $pair[0] < $pair[1] ? 'LT' : '-' }}|\
@endforeach";
    let (migrated, report, _) = migration::migrate(proven, "proven.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{migrated}");
    assert!(migrated.contains("php::spaceship("), "{migrated}");
    assert!(migrated.contains("php::rel('<',"), "{migrated}");
    let env = Environment::builder(MemoryLoader::new().view("page", migrated)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({})).unwrap(),
        "-1:LT|-1:LT|-1:LT|1:-|0:-|1:-|-1:LT|"
    );
}

#[test]
fn wp67_typed_integer_arithmetic_keeps_loop_initializers_and_bounds() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let (output, report, _) = migration::migrate(
        "@for($i = $a + 0; $i < $a * 3 - 1; $i++){{ $i }}@endfor",
        "typed-loop.blade.php",
        &Config {
            types: [("a".into(), crate::php::Ty::Int)].into(),
            ..Config::default()
        },
    );
    assert_eq!(report.pending, 0, "{output}");
    assert!(output.contains("i in a + 0..a * 3 - 1"), "{output}");
    let env = Environment::builder(MemoryLoader::new().view("page", output)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({"a": 2}))
            .unwrap(),
        "234"
    );
}

#[test]
fn wp67_numeric_consumers_and_while_bounds_match_laravel() {
    check_migrated_fixtures([
        "issue-31/converted-numeric-consumers",
        "issue-31/converted-numeric-while",
        "issue-31/converted-non-numeric-while-bound",
    ]);
}

#[test]
fn wp67_dynamic_numeric_updates_preserve_the_number_kind() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let (output, report, _) = migration::migrate(
        "@php $n = +$value; ++$n; $n--; $n += 2; $n *= 2; $n -= 1; $n %= 6; @endphp{{ $n }}",
        "numeric-updates.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 0, "{output}");
    let env = Environment::builder(MemoryLoader::new().view("page", output)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({"value": "2.5"}))
            .unwrap(),
        "2"
    );
}

#[test]
fn wp67_rhs_number_and_match_join_match_laravel() {
    check_migrated_fixtures(["issue-31/converted-numeric-joins"]);
}

#[test]
fn wp67_break_preserves_the_assignment_on_the_exit_edge() {
    check_migrated_fixtures(["issue-31/converted-loop-exit"]);
}

#[test]
fn wp67_php_jumps_can_target_enclosing_blade_control_flow() {
    check_migrated_fixtures(["issue-31/converted-blade-jumps"]);
}

#[test]
fn wp67_php_jump_without_a_target_stays_pending() {
    let source = "@php if ($flag) { continue; } @endphp";
    let (_, report, _) = migration::migrate(source, "bad-jump.blade.php", &Config::default());
    assert_eq!(report.pending, 1);
    assert_eq!(report.todos[0].kind, "php-raw");
}

#[test]
fn wp67_possibly_unset_local_preserves_view_lookup() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let source = "@if($flag)@php($n = 2)@endif{{ $n }}";
    let (output, report, _) =
        migration::migrate(source, "maybe-unset.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{output}");
    let env = Environment::builder(MemoryLoader::new().view("page", output)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({"flag": true}))
            .unwrap(),
        "2"
    );
    assert_eq!(
        env.render_json("page", &serde_json::json!({"flag": false, "n": 4}))
            .unwrap(),
        "4"
    );
    let error = env
        .render_json("page", &serde_json::json!({"flag": false}))
        .unwrap_err();
    assert!(error.to_string().contains("undefined variable"), "{error}");
}

#[test]
fn wp67_pending_markers_do_not_increase_from_v033() {
    let baseline: std::collections::BTreeMap<_, usize> =
        include_str!("../../tests/fixtures/wp67-pending-v0.3.3.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| {
                let (id, count) = line.split_once('\t').unwrap();
                (id, count.parse().unwrap())
            })
            .collect();
    let mut increases = Vec::new();
    for mut case in load_cases(&default_cases_dir()).unwrap() {
        let (after, fallback) = migrate_case_with_fallback(&mut case);
        if fallback {
            // The object path has a separate, exact main baseline.
            continue;
        }
        if case.id == "issue-93/deep-multibyte-byte-write" {
            assert_eq!(after, 2, "{}", case.id);
            continue;
        }
        let before = baseline.get(case.id.as_str()).copied().unwrap_or(0);
        if after != before {
            let change = format!("{}: {before} -> {after}", case.id);
            eprintln!("{change}");
            if after > before {
                increases.push(change);
            }
        }
    }
    assert!(increases.is_empty(), "{}", increases.join("\n"));
}

#[test]
fn wp49_unknown_directives_and_css_stay_literal() {
    check_wp49("literal-directives");
}

#[test]
fn wp49_unclosed_if_is_pending() {
    let (_, report, _) = migration::migrate(
        "Example: `@if(true)`",
        "example.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 1);
    assert_eq!(report.todos[0].original, "@if(true)");
}

#[test]
fn wp72_original_issue_cases_stay_on_the_plain_path() {
    let ids = [
        "issue-93/conditional-index-write",
        "issue-93/nullable-loop-carried",
        "issue-93/foreach-key-value-alias",
        "issue-93/for-counter-reused",
    ];
    let mut checked = 0;
    for mut case in load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .filter(|case| ids.contains(&case.id.as_str()))
    {
        assert_eq!(
            migrate_case_with_fallback(&mut case),
            (0, false),
            "{}",
            case.id
        );
        assert_eq!(
            EnvironmentRenderer.render(&case),
            Ok(case.expected),
            "{}",
            case.id
        );
        checked += 1;
    }
    assert_eq!(checked, ids.len());
}

#[test]
fn wp72_implicit_blade_bindings_keep_main_lowering_and_php_output() {
    let ids = [
        "attributes",
        "component",
        "context-value",
        "each-key",
        "each-item",
        "elements",
        "errors",
        "loop",
        "loop-parent",
        "message",
        "named-slot",
        "paginator",
        "session-key",
        "session-value",
        "slot",
    ];
    let mut checked = 0;
    for mut case in load_cases(&default_cases_dir()).unwrap() {
        let Some(binding) = case.id.strip_prefix("issue-93/implicit-") else {
            continue;
        };
        if !ids.contains(&binding) {
            continue;
        }
        assert_eq!(
            migrate_case_with_fallback(&mut case),
            (0, true),
            "{}",
            case.id
        );
        assert_eq!(
            EnvironmentRenderer.render(&case),
            Ok(case.expected),
            "{}",
            case.id
        );
        checked += 1;
    }
    assert_eq!(checked, ids.len());
}

#[test]
fn wp72_variable_flow_matches_laravel() {
    check_migrated_fixtures([
        "issue-93/conditional-index-write",
        "issue-93/nullable-loop-carried",
        "issue-93/foreach-key-value-alias",
        "issue-93/for-counter-reused",
        "issue-93/sparse-array-write",
        "issue-93/for-body-mutated",
        "issue-93/for-closer-spellings",
        "issue-93/for-nonnumeric-update",
        "issue-93/sparse-foreach-integer-keys",
        "issue-93/destructured-counter",
        "issue-93/destructured-existing-locals",
        "issue-93/indexed-list-retains-type",
        "issue-93/nested-string-offset",
        "issue-93/nested-named-conditional",
        "issue-93/nested-named-attribute-keys",
        "issue-93/reverse-index-one",
        "issue-93/nested-integer-write",
        "issue-93/nested-positional-destructure",
        "issue-93/mixed-positional-destructure",
        "issue-93/sparse-nested-keys",
        "issue-93/destructure-loop-mutable",
        "issue-93/false-nested-autovivify",
        "issue-93/coolify-indexed-tuple",
        "issue-93/coolify-match-pair",
        "issue-93/coolify-match-triple",
        "issue-93/coolify-method-fallback",
        "issue-93/coolify-offset-fallback",
        "issue-93/coolify-collection-append",
        "issue-93/computed-destructure-slot",
        "issue-93/computed-destructure-scalar",
        "issue-93/computed-destructure-keyed-nested",
        "issue-93/computed-destructure-loop-pair",
    ]);
}

#[test]
fn wp72_keyed_foreach_data_get_and_filament_getter_match_laravel() {
    check_migrated_fixtures([
        "issue-93/foreach-reversed-integer-keys",
        "issue-93/data-get-nested-write",
        "issue-93/filament-extra-attributes",
    ]);
}

#[test]
fn wp72_new_value_lowerings_require_proven_plain_operands() {
    let mut checked = 0;
    for mut case in load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .filter(|case| case.path.join("v0.3.3-migrated.txt").is_file())
    {
        checked += 1;
        let pending = migrate_case(&mut case);
        let old = fs::read_to_string(case.path.join("v0.3.3-migrated.txt")).unwrap();
        let expected = match case.id.as_str() {
            "issue-93/review-data-get-object-default" => {
                old.replace("missing', [])", "missing', php::collect([]))")
            }
            "issue-93/review-keyed-object" => {
                old.replace("{ key: [] }", "{ key: php::collect([]) }")
            }
            _ => old.clone(),
        };
        assert_eq!(case.template, expected, "{}", case.id);
        match legacy_migration_render_error(&case.id) {
            Some(error) => {
                assert_eq!(pending, 0, "{}", case.id);
                check_legacy_migration_render_error(&mut case, error);
            }
            None => assert_eq!(
                pending,
                old.matches("RUST-BLADE-TODO(").count() + old.matches(" in todo(").count(),
                "{}",
                case.id
            ),
        }
    }
    assert_eq!(checked, 4);
    check_migrated_fixtures(["issue-93/review-data-get-supported-paths"]);
}

#[test]
fn wp72_data_get_endpoints_do_not_hide_scalar_errors() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    for (source, expected) in [
        (
            "{{ data_get(3, '{first}', 'fallback') }}",
            Err("data_get endpoint selectors require an array"),
        ),
        ("{{ data_get([9], '{last}', 'fallback') }}", Ok("9")),
        ("{{ data_get([], '{last}', 'fallback') }}", Ok("fallback")),
    ] {
        let (output, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, 0, "{output}");
        let env = Environment::builder(MemoryLoader::new().view("page", output)).build();
        let actual = env
            .render_json("page", &serde_json::json!({}))
            .map_err(|error| error.message);
        assert_eq!(
            actual
                .as_deref()
                .map_err(|message| without_location(message)),
            expected
        );
    }
}

#[test]
fn wp122_caller_owned_collection_writes_match_laravel() {
    let ids = [
        ("caller-write-partial-tree", "child.blade.html"),
        ("caller-write-aware", "components/inner.blade.html"),
        ("caller-write-dynamic-each", "child.blade.html"),
    ];
    let mut fixtures: std::collections::BTreeMap<_, _> = load_cases(&default_cases_dir())
        .unwrap()
        .into_iter()
        .map(|case| (case.id.clone(), case))
        .collect();
    for (id, child) in ids {
        let mut case = fixtures.remove(&format!("issue-93/{id}")).unwrap();
        assert_eq!(migrate_case(&mut case), 0, "{id}");
        let expected_child = fs::read_to_string(case.path.join("v0.3.3-child.txt")).unwrap();
        let actual_child = case
            .views
            .iter()
            .find(|view| view.path == Path::new(child))
            .unwrap();
        assert_eq!(actual_child.template, expected_child, "{id}");
        assert_eq!(
            EnvironmentRenderer.render(&case),
            Ok(Expected::Html(b"7|7".to_vec())),
            "{id}"
        );
    }

    for (source, write) in [
        (
            "@foreach($rows as $item)@php($item['x'] = 7)@endforeach",
            "item['x'] = 7",
        ),
        (
            "@php([$item] = [$rows[0]])@php($item['x'] = 7)",
            "item['x'] = 7",
        ),
        (
            "@foreach($rows as [$item])@php($item['x'] = 7)@endforeach",
            "item['x'] = 7",
        ),
        (
            "@php($copy = $rows)@php($copy[0]['x'] = 7)",
            "copy[0]['x'] = 7",
        ),
    ] {
        let (output, report, _) = migration::migrate(source, "child.blade.php", &Config::default());
        assert_eq!(report.pending, 0, "{output}");
        assert!(output.contains(write), "{output}");
        assert!(!output.contains("php::array_set"), "{output}");
    }
}

#[test]
fn wp72_caller_write_uses_the_old_binding_mutability() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let (typed, report, _) = migration::migrate(
        "@php($copy = $rows)@php($copy[0] = 7)@json($copy)",
        "page.blade.php",
        &Config {
            types: [("rows".into(), php::Ty::Collection)].into(),
            ..Config::default()
        },
    );
    assert_eq!(report.pending, 0, "{typed}");
    assert!(typed.contains("@code(copy[0] = 7)"), "{typed}");

    for (source, rows, expected) in [
        (
            "@php($copy = $rows)@php($copy[0] = 7)@json($copy)",
            serde_json::json!([3]),
            Ok("[7]"),
        ),
        (
            "@php($item = ['x' => 1])@foreach($rows as $item)@php($item['x'] = 7)@endforeach",
            serde_json::json!([{"x": 3}]),
            Err("`item` is not a mutable local binding"),
        ),
        (
            "@php($item = ['x' => 1])@php([$item] = [$rows[0]])@php($item['x'] = 7)",
            serde_json::json!([{"x": 3}]),
            Err("`item` is not a mutable local binding"),
        ),
        (
            "@php($item = ['x' => 1])@foreach($rows as [$item])@php($item['x']++)@endforeach",
            serde_json::json!([[{"x": 3}]]),
            Err("`item` is not a mutable local binding"),
        ),
    ] {
        let (output, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, 0, "{output}");
        let env = Environment::builder(MemoryLoader::new().view("page", output)).build();
        let actual = env
            .render_json("page", &serde_json::json!({"rows": rows}))
            .map_err(|error| error.message);
        assert_eq!(
            actual.as_deref().map_err(|error| without_location(error)),
            expected,
            "{source}"
        );
    }
}

#[test]
fn wp72_depth_limiting_does_not_lose_the_multibyte_hazard() {
    let input = include_str!(
        "../../../../conformance/cases/issue-93/deep-multibyte-byte-write/template.blade.php"
    );
    let (_, report, _) = migration::migrate(input, "page.blade.php", &Config::default());
    assert_eq!(report.by_kind.get("string-offset"), Some(&2));
}

#[test]
fn wp72_object_write_receivers_take_the_main_path() {
    for source in [
        "@php $c = collect(['x' => 1]); $a = array_values([$c]); $a[0]['x'] = 7; @endphp",
        "@php $c = collect(['x' => 1]); $a = array_slice([$c], 0); $a[0]['x'] = 7; @endphp",
        "@php $c = collect(['x' => 1]); $a = collect([$c])->all(); $a[0]['x'] = 7; @endphp",
        "@php $c = collect(['x' => 1]); $rows = [[$c]]; foreach ($rows as [$item]) { $item['x'] = 7; } @endphp",
        "@php $c = collect(['x' => 1]); $rows = [[$c]]; [[$item]] = $rows; $item['x'] = 7; @endphp",
    ] {
        assert_native_object_write(source);
    }
}

fn assert_native_object_write(source: &str) {
    let config = Config::default();
    let (output, report, _) = migration::migrate(source, "page.blade.php", &config);
    assert!(report.object_fallback, "{source}");
    assert_eq!(report.pending, 0, "{source}");
    assert!(output.contains(" = 7;"), "{output}");
    assert!(!output.contains("php::array_set"), "{output}");
}

#[test]
fn wp72_plain_multibyte_writes_stay_pending() {
    for (source, kind, expected) in [
        (
            "@php $a = ['é']; $a[0][0] = 'x'; $a[0][1] = 'y'; @endphp",
            "string-offset",
            2,
        ),
        (
            "@php $a = ['é']; $b = $a[0]; $b[0] = 'x'; @endphp",
            "string-offset",
            1,
        ),
        (
            "@php $a = array_values(['é']); $a[0][0] = 'x'; @endphp",
            "collection-method",
            1,
        ),
    ] {
        let (_, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, expected, "{source}");
        assert_eq!(report.by_kind.get(kind), Some(&expected), "{source}");
    }
}

#[test]
fn wp72_unproven_writes_keep_byte_guards_and_destructures_keep_legacy_binding() {
    for source in [
        "@php($a = ['xy'])@php($a[0][1] = $replacement)",
        "@php($a = ['xy'])@php($a[0]['01'] = $replacement)",
        "@php($a = ['xy'])@php($a[0][' +1 '] = $replacement)",
        "@php($a = ['xy'])@php($a[0]['1x'] = $replacement)",
        "@php($a = ['xy'])@php($a[0][$key] = $replacement)",
    ] {
        let (_, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{source}");
    }
    let (output, report, _) = migration::migrate(
        "@php($i = 1)@php([$i, $fresh] = $values)",
        "page.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 0, "{output}");
    assert!(output.contains("@let([i, fresh] = values)"), "{output}");
}

#[test]
fn wp122_migrated_collection_handles_match_laravel() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    check_migrated_fixtures([
        "issue-122/shared-copy-write",
        "issue-122/shared-array-element-write",
        "issue-122/shared-array-values-write",
        "issue-122/shared-array-slice-write",
        "issue-122/shared-all-write",
        "issue-122/shallow-copy-collect",
        "issue-122/empty-truthiness-if-ternary",
        "issue-122/empty-truthiness-class-style",
        "issue-122/string-conversion-concat-coalesce",
        "issue-122/string-conversion-concat-assign",
        "issue-122/collection-factories-empty-wrap-make",
        "issue-122/filter-empty-remains-truthy",
        "issue-122/nested-collection-write",
        "issue-122/append-element-handle",
        "issue-122/chunk-inner-truthiness-and-string",
    ]);

    for (source, expected) in [
        (
            "@php\n$c = collect(['x' => 1]);\n$rows = [[$c]];\nforeach ($rows as [$item]) { $item['x'] = 7; }\n@endphp\n{{ $c['x'] }}",
            Ok("7"),
        ),
        (
            "@php\n$c = collect(['x' => 1]);\n$rows = [[$c]];\n[[$item]] = $rows;\n$item['x'] = 7;\n@endphp\n{{ $c['x'] }}",
            Ok("7"),
        ),
        (
            "@php\n$outer = collect(['sub' => ['k' => 1]]);\n$outer['sub']['k'] = 9;\n@endphp\n",
            Err("indirect modification of overloaded Collection element has no effect"),
        ),
        (
            "@php\n$c = collect([]);\n$c['self'] = $c;\n@endphp\n{{ $c }}",
            Err("Recursion detected"),
        ),
    ] {
        let (output, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, 0, "{source} -> {output}");
        let env = Environment::builder(MemoryLoader::new().view("page", output)).build();
        let actual = env
            .render_json("page", &serde_json::json!({}))
            .map_err(|error| error.message);
        assert_eq!(
            actual.as_deref().map_err(|error| without_location(error)),
            expected,
            "{source}"
        );
    }

    let (parent, parent_report, _) = migration::migrate(
        "@php($c = collect(['x' => 1]))<x-box :bag=\"[$c]\" />|{{ $c['x'] }}",
        "page.blade.php",
        &Config::default(),
    );
    let (box_comp, comp_report, _) = migration::migrate(
        "@props(['bag'])@php($bag[0]['x'] = 7){{ $bag[0]['x'] }}",
        "components/box.blade.php",
        &Config::default(),
    );
    assert_eq!(parent_report.pending, 0, "{parent}");
    assert_eq!(comp_report.pending, 0, "{box_comp}");
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", parent)
            .view("components.box", box_comp),
    )
    .build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({})).unwrap(),
        "7|7"
    );
}
