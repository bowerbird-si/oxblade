use std::collections::BTreeMap;

use serde_json::Value;

pub fn check(helper: &str, mut render: impl FnMut(&str) -> String) {
    let inputs: Vec<String> = serde_json::from_str(include_str!("inputs.json")).unwrap();
    let laravel: Value = serde_json::from_str(include_str!("laravel.json")).unwrap();
    let known: Value = serde_json::from_str(include_str!("known-differences.json")).unwrap();
    let expected = laravel[helper].as_array().unwrap();
    let count = if helper == "mail" { 1076 } else { 1077 };
    assert_eq!(expected.len(), count);
    assert_eq!(inputs.len(), 1077);

    let mut deviations = BTreeMap::new();
    for (issue, cases) in known.as_object().unwrap() {
        for case in cases.as_array().unwrap() {
            let case_helper = case["helper"].as_str().unwrap();
            assert!(matches!(case_helper, "markdown" | "inline_markdown"));
            if case_helper != helper {
                continue;
            }
            let index = usize::try_from(case["case"].as_u64().unwrap()).unwrap();
            assert!(index < count, "{issue}: unknown {helper} case {index}");
            let php = case["php"].as_str().unwrap();
            let alternate = case["format_0_1_5"].as_str().unwrap();
            assert_ne!(
                php, alternate,
                "{issue}: remove exact {helper} case {index}"
            );
            assert!(deviations.insert(index, (issue, php, alternate)).is_none());
        }
    }

    let mut failures = Vec::new();
    let mut exact = 0;
    let mut documented = 0;
    for (index, (input, laravel)) in inputs.iter().zip(expected).enumerate() {
        let laravel = laravel.as_str().unwrap();
        let actual = render(input);
        if let Some((issue, php, alternate)) = deviations.get(&index) {
            assert_eq!(
                laravel, *php,
                "{issue}: recorded PHP bytes for {helper} case {index} drifted"
            );
            if actual == laravel {
                failures.push(format!(
                    "{helper} case {index} now matches Laravel. Remove its deviation from {issue}."
                ));
            } else if actual == *alternate {
                documented += 1;
            } else {
                failures.push(format!(
                    "{helper} case {index}, input {input:?} ({issue})\n  Laravel: {laravel:?}\n  known alternate: {alternate:?}\n  actual: {actual:?}"
                ));
            }
        } else if actual == laravel {
            exact += 1;
        } else {
            failures.push(format!(
                "{helper} case {index}, input {input:?}\n  Laravel: {laravel:?}\n  actual: {actual:?}"
            ));
        }
    }
    if helper == "mail" {
        let cases = laravel["mail_table_cells"].as_object().unwrap();
        assert_eq!(cases.len(), 75);
        for (case, fixture) in cases {
            let input = fixture["input"].as_str().unwrap();
            let expected = fixture["expected"].as_str().unwrap();
            let actual = render(input);
            if actual == expected {
                exact += 1;
            } else {
                failures.push(format!(
                    "mail table-cell {case}, input {input:?}\n  Laravel: {expected:?}\n  actual: {actual:?}"
                ));
            }
        }
    }
    println!(
        "{helper}: {exact} exact Laravel matches, {documented} known deviations, {} unexpected results, 0 pending",
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
