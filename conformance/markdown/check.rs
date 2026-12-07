use serde_json::Value;

pub fn check(helper: &str, mut render: impl FnMut(&str) -> String) {
    let inputs: Vec<String> = serde_json::from_str(include_str!("inputs.json")).unwrap();
    let laravel: Value = serde_json::from_str(include_str!("laravel.json")).unwrap();
    let known: Value = serde_json::from_str(include_str!("known-differences.json")).unwrap();
    let pending = &known["pending_format_0_1_5"][helper];
    let expected = laravel[helper].as_array().unwrap();
    let count = if helper == "mail" { 1076 } else { 1077 };
    assert_eq!(expected.len(), count);
    assert_eq!(inputs.len(), 1077);

    let allow_pending = format_core_before_0_1_5();
    let mut failures = Vec::new();
    for (index, (input, laravel)) in inputs.iter().zip(expected).enumerate() {
        let index_key = index.to_string();
        let laravel = laravel.as_str().unwrap();
        let prior = known["legacy"][helper][&index_key].as_str().or_else(|| {
            if allow_pending {
                pending[&index_key].as_str()
            } else {
                None
            }
        });
        let actual = render(input);
        if actual != prior.unwrap_or(laravel) {
            failures.push(format!(
                "{helper} case {index}, input {input:?}\n  Laravel: {laravel:?}\n  known alternate: {prior:?}\n  actual: {actual:?}"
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
            if actual != expected {
                failures.push(format!(
                    "mail table-cell {case}, input {input:?}\n  Laravel: {expected:?}\n  actual: {actual:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn format_core_before_0_1_5() -> bool {
    let lock = include_str!("../../Cargo.lock");
    let version = lock
        .split("[[package]]")
        .find_map(|package| {
            package
                .trim_start()
                .strip_prefix("name = \"laravel-rust-format-core\"\nversion = \"")
                .and_then(|version| version.split_once('"').map(|(version, _)| version))
        })
        .unwrap();
    let mut components = version.split('.').map(|part| part.parse::<u32>().unwrap());
    (
        components.next().unwrap(),
        components.next().unwrap(),
        components.next().unwrap(),
    ) < (0, 1, 5)
}
