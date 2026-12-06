use std::path::PathBuf;

use oxblade_conformance::{
    Case, EnvironmentRenderer, Expected, Renderer, View, fixture_check_errors,
};
use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
struct Subset {
    seed: u32,
    cases: Vec<Generated>,
}

#[derive(Deserialize)]
struct Generated {
    id: String,
    profile: String,
    family: String,
    entry: String,
    component: String,
    baseline: [usize; 2],
    pending: [usize; 2],
    expected: String,
}

#[test]
fn wp67_numeric_join_forms_a_lattice() {
    use php::Ty::{Float, Int, Number};
    for a in [Int, Float, Number] {
        assert!(php::branch(a, a) == a);
        for b in [Int, Float, Number] {
            let joined = php::branch(a, b);
            assert!(joined == if a == b { a } else { Number });
            assert!(joined == php::branch(b, a));
            for c in [Int, Float, Number] {
                assert!(php::branch(joined, c) == php::branch(a, php::branch(b, c)));
            }
        }
    }
}

#[test]
fn wp67_untyped_rhs_is_a_possible_numeric_string() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let (output, report, _) = migration::migrate(
        "@php $n = 5; $n %= $divisor; @endphp\n{{ $n }}",
        "untyped-rhs.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 0, "{output}");
    let env = Environment::builder(MemoryLoader::new().view("page", output)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({"divisor": "2e0"}))
            .unwrap(),
        "1"
    );
}

#[test]
fn wp67_generated_numeric_regression_matches_php_84() {
    // Regenerate via conformance/numeric-differential.py --write-regression.
    let subset: Subset = serde_json::from_str(include_str!(
        "../../tests/fixtures/wp67-numeric-regressions.json"
    ))
    .unwrap();
    assert_eq!(subset.seed, 0x67CDA2C);
    assert_eq!(subset.cases.len(), 300);
    let mut rendered = 0;
    let mut families = std::collections::BTreeSet::new();
    for generated in subset.cases {
        families.insert(generated.family.clone());
        let mut config = Config::default();
        config.types.insert("flag".into(), php::Ty::Bool);
        if generated.profile != "untyped" {
            let ty = match generated.profile.as_str() {
                "int" => php::Ty::Int,
                "float" => php::Ty::Float,
                "string" => php::Ty::String,
                profile => panic!("unknown profile {profile}"),
            };
            config.types.extend([("x".into(), ty), ("y".into(), ty)]);
        }
        let name = &generated.id;
        let (template, entry_report, _) =
            migration::migrate(&generated.entry, "entry.blade.php", &config);
        let (component, component_report, _) =
            migration::migrate(&generated.component, "component.blade.php", &config);
        let pending = [entry_report.pending, component_report.pending];
        let label = format!("{name} {}", generated.family);
        for (now, before) in pending.into_iter().zip(generated.baseline) {
            assert!(
                now <= before,
                "{label}: {now} pending markers, baseline {before}"
            );
        }
        assert_eq!(pending, generated.pending, "{label}: pending marker budget");
        if pending != [0, 0] {
            continue;
        }
        let case = Case {
            id: label.clone(),
            path: PathBuf::new(),
            template,
            views: vec![View {
                path: PathBuf::from(format!("components/{name}.blade.html")),
                template: component,
            }],
            prepended_views: Vec::new(),
            data: Default::default(),
            setup: Default::default(),
            expected: Expected::Html(generated.expected.into_bytes()),
        };
        assert_eq!(fixture_check_errors(&case), Ok(Vec::new()), "{label}");
        assert_eq!(
            EnvironmentRenderer.render(&case),
            Ok(case.expected),
            "{label}"
        );
        rendered += 1;
    }
    assert_eq!(families.len(), 52);
    assert_eq!(rendered, 299);
}
