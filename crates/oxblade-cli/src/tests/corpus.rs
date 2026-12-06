use std::{fs, path::Path};

use oxblade_conformance::{
    Case, EnvironmentRenderer, Expected, Renderer, default_cases_dir, fixture_check_errors,
    load_cases,
};

use super::*;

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
            _ => Ok(Vec::new()),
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
    let config = fixture_config(case);
    let migrate_view = |path: &Path| {
        let input = fs::read_to_string(path).unwrap();
        let (output, report, _) = migration::migrate(&input, path.to_str().unwrap(), &config);
        (output, report.pending)
    };
    let (template, mut todos) = migrate_view(&case.path.join("template.blade.php"));
    case.template = template;
    for (directory, views) in std::iter::once((Path::new("views"), &mut case.views)).chain(
        case.prepended_views
            .iter_mut()
            .map(|(directory, views)| (directory.as_path(), views)),
    ) {
        for view in views {
            let (template, count) = migrate_view(
                &case
                    .path
                    .join(directory)
                    .join(view.path.with_extension("php")),
            );
            view.template = template;
            todos += count;
        }
    }
    todos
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
            Ok(Vec::new()),
            "{}: {}",
            case.id,
            case.template
        );
        assert_eq!(
            EnvironmentRenderer.render(&case),
            Ok(case.expected),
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
    check_migrated_fixtures(["issue-31/converted-comparisons"]);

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
        let before = baseline.get(case.id.as_str()).copied().unwrap_or(0);
        let after = migrate_case(&mut case);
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
fn wp72_variable_flow_matches_laravel() {
    check_migrated_fixtures([
        "issue-93/conditional-index-write",
        "issue-93/nullable-loop-carried",
        "issue-93/foreach-key-value-alias",
        "issue-93/for-counter-reused",
        "issue-93/conditional-index-json-shape",
        "issue-93/conditional-nested-autovivification",
        "issue-93/sparse-array-write",
        "issue-93/for-body-mutated",
        "issue-93/for-closer-spellings",
        "issue-93/for-nonnumeric-update",
        "issue-93/sparse-foreach-integer-keys",
        "issue-93/destructured-counter",
        "issue-93/destructured-existing-locals",
        "issue-93/indexed-list-retains-type",
        "issue-93/conditional-nested-append",
        "issue-93/first-indexed-write",
        "issue-93/nested-string-offset",
        "issue-93/nested-named-write",
        "issue-93/nested-named-coalesce",
        "issue-93/nested-named-conditional",
        "issue-93/nested-named-foreach",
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
fn wp72_opaque_write_receivers_stay_pending_through_helpers_and_patterns() {
    for source in [
        "@php $c = collect(['x' => 1]); $a = array_values([$c]); $a[0]['x'] = 7; @endphp",
        "@php $c = collect(['x' => 1]); $a = array_slice([$c], 0); $a[0]['x'] = 7; @endphp",
        "@php $c = collect(['x' => 1]); $a = collect([$c])->all(); $a[0]['x'] = 7; @endphp",
        "@php $c = collect(['x' => 1]); $rows = [[$c]]; foreach ($rows as [$item]) { $item['x'] = 7; } @endphp",
        "@php $c = collect(['x' => 1]); $rows = [[$c]]; [[$item]] = $rows; $item['x'] = 7; @endphp",
        "@php $a = array_values(['é']); $a[0][0] = 'x'; @endphp",
    ] {
        let (_, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(
            report.by_kind.get("collection-method"),
            Some(&1),
            "{source}: {:?}",
            report.by_kind
        );
    }
}

#[test]
fn wp72_shared_objects_and_multibyte_writes_stay_pending() {
    for (source, kind, expected) in [
        (
            "@php $c = collect(['x' => 1]); $a = [$c]; $a[0]['x'] = 2; @endphp",
            "collection-method",
            1,
        ),
        (
            "@php $c = collect(['x' => 1]); $a = [$c]; $b = $a[0]; $b['x'] = 2; @endphp",
            "collection-method",
            1,
        ),
        (
            "@php $a = []; $a[] = collect(['x' => 1]); $a[0]['x'] = 2; @endphp",
            "collection-method",
            1,
        ),
        (
            "@php $a = $flag ? [collect(['x' => 1])] : [['x' => 1]]; $a[$key]['x'] = 2; @endphp",
            "collection-method",
            1,
        ),
        (
            "@php $a = array_reverse([collect(['x' => 1])]); $a[0]['x'] = 2; @endphp",
            "collection-method",
            1,
        ),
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
    ] {
        let (_, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, expected, "{source}");
        assert_eq!(report.by_kind.get(kind), Some(&expected), "{source}");
    }
}

#[test]
fn wp72_unproven_writes_and_destructures_stay_pending() {
    for source in [
        "@php($a = ['xy'])@php($a[0][1] = $replacement)",
        "@php($a = ['xy'])@php($a[0]['01'] = $replacement)",
        "@php($a = ['xy'])@php($a[0][' +1 '] = $replacement)",
        "@php($a = ['xy'])@php($a[0]['1x'] = $replacement)",
        "@php($a = ['xy'])@php($a[0][$key] = $replacement)",
        "@php($i = 1)@php([$i, $fresh] = $values)",
    ] {
        let (_, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{source}");
    }
}
