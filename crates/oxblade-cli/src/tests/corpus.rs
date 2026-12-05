use std::{fs, path::Path};

use oxblade_conformance::{
    Case, EnvironmentRenderer, Expected, Renderer, default_cases_dir, load_cases,
};

use super::*;

#[test]
fn migrated_corpus_matches_laravel() {
    let (mut clean, mut pending, mut excepted) = (0, 0, 0);
    let mut failures = Vec::new();
    for mut case in load_cases(&default_cases_dir()).unwrap() {
        let config = fixture_config(&case);
        let migrate_view = |path: &Path| {
            let input = fs::read_to_string(path).unwrap();
            let (output, report, _) = migration::migrate(&input, path.to_str().unwrap(), &config);
            (output, report.pending)
        };
        let (template, mut todos) = migrate_view(&case.path.join("template.blade.php"));
        case.template = template;
        for view in &mut case.views {
            let (template, count) = migrate_view(
                &case
                    .path
                    .join("views")
                    .join(view.path.with_extension("php")),
            );
            view.template = template;
            todos += count;
        }
        if todos != 0 {
            pending += 1;
            continue;
        }
        if let Some(reason) = exception(&case.id) {
            excepted += 1;
            eprintln!("{}: exception: {reason}", case.id);
            continue;
        }
        match EnvironmentRenderer.render(&case) {
            Ok(actual @ Expected::Html(_)) if actual == case.expected => clean += 1,
            Ok(actual @ Expected::Error(_)) if actual == case.expected => {
                excepted += 1;
                eprintln!(
                    "{}: intentional oracle error, no HTML to compare ({})",
                    case.id,
                    describe(&actual)
                );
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
        types: case
            .data
            .iter()
            .filter(|(_, value)| value.get("$collection").is_some())
            .map(|(key, _)| (crate::php::name(key), crate::php::Ty::Collection))
            .collect(),
        ..Config::default()
    }
}

fn exception(id: &str) -> Option<&'static str> {
    match id {
        "examples/h07-dynamic-and-legacy-components" | "spec-by-example/e13-dynamic" => Some(
            "PHP's named slot is an object tested for truthiness. The Rust fixture uses a slot object and filled().",
        ),
        "extensions/source-hooks" => Some(
            "The Rust precompiler protects @code, while the registered PHP precompiler replaces text inside @php.",
        ),
        "extensions/view-events" => Some(
            "The application registers a PHP ArrayObject string handler and a different Rust display adapter for the composed amount.",
        ),
        _ => None,
    }
}
