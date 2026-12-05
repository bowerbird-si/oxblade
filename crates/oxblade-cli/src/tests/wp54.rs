use super::*;

#[test]
fn collection_except_never_silently_keeps_nested_keys() {
    for keys in ["'person.internal'", "['person.internal']", "$key"] {
        let input = format!(
            "{{{{ collect(['person' => ['name' => 'Ada', 'internal' => 'staff']])->except({keys}) }}}}"
        );
        let config = toml::from_str::<Config>("[types]\nkey = 'string'").unwrap();
        let (output, report, _) = migration::migrate(&input, "except.blade.php", &config);
        assert_eq!(report.pending, 1, "{input} migrated to {output}");
        assert_eq!(report.todos[0].kind, "collection-method");
    }
}

const KEY_PATHS_PHP: &str =
    include_str!("../../../../conformance/cases/wp54/collection-key-paths/template.blade.php");
const KEY_PATHS_HTML: &str =
    include_str!("../../../../conformance/cases/wp54/collection-key-paths/expected.html");

#[test]
fn collection_key_paths_keep_literal_only_get_and_has_but_defer_dotted_except() {
    let (source, supported) = KEY_PATHS_PHP.split_once('\n').unwrap();
    let (literal_and_nested, supported) = supported.split_once('\n').unwrap();
    for input in [source, literal_and_nested] {
        let (output, report, _) = migration::migrate(input, "except.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{output}");
        assert_eq!(report.todos[0].kind, "collection-method");
    }
    let expected = KEY_PATHS_HTML.splitn(3, '\n').nth(2).unwrap();
    assert_eq!(
        render_migrated(supported, &Config::default(), Default::default()),
        expected
    );
}

#[test]
fn chunk_selection_and_iteration_echo_nested_collections() {
    assert_eq!(
        render_migrated(
            include_str!("../../../../conformance/cases/wp54/chunk-echo/template.blade.php"),
            &Config::default(),
            Default::default(),
        ),
        include_str!("../../../../conformance/cases/wp54/chunk-echo/expected.html")
    );
}

#[test]
fn unsupported_group_builders_and_key_mutations_are_pending() {
    for call in [
        "split(2)",
        "splitIn(2)",
        "groupBy('team')",
        "partition(fn ($item) => $item)",
        "chunkWhile(fn ($item) => $item)",
        "sliding(2)",
        "zip([1, 2])",
        "forget('person.internal')",
        "pull('person.internal')",
    ] {
        for receiver in ["collect([1, 2])", "$items"] {
            let input = format!("{{{{ {receiver}->{call} }}}}");
            let (output, report, _) =
                migration::migrate(&input, "groups.blade.php", &Config::default());
            assert_eq!(report.pending, 1, "{input} migrated to {output}");
        }
    }
    for call in [
        "Arr::forget($items, 'person.internal')",
        "Arr::pull($items, 'person.internal')",
    ] {
        let input = format!("{{{{ {call} }}}}");
        let (output, report, _) =
            migration::migrate(&input, "groups.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{input} migrated to {output}");
    }
}
