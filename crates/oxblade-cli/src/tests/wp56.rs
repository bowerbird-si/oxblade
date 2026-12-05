use super::*;

fn pending_collection(input: &str, config: &Config) {
    let (output, report, _) = migration::migrate(input, "collections.blade.php", config);
    assert_eq!(
        report.by_kind.get("collection-method"),
        Some(&1),
        "{input} migrated to {output}"
    );
}

#[test]
fn unproven_collection_receivers_require_literal_top_level_keys() {
    let config = toml::from_str::<Config>("[types]\nkey = 'string'").unwrap();
    for receiver in [
        "$items",
        "(true ? collect(['blue' => 1]) : false)",
        "(true ? collect(['blue' => 1]) : [])",
        "(true ? collect(['blue' => 1]) : null)",
    ] {
        for method in ["except", "only", "forget", "pull"] {
            for key in ["$key", "'person.internal'", "['person.internal']"] {
                let input = format!("{{{{ {receiver}->{method}({key}) }}}}");
                let (output, report, _) =
                    migration::migrate(&input, "collections.blade.php", &config);
                assert_eq!(report.pending, 1, "{input} migrated to {output}");
            }
        }
    }

    pending_collection(
        "@php($items = true ? collect(['blue' => 1]) : false){{ $items->except($key) }}",
        &config,
    );
}

#[test]
fn ambiguous_chunk_elements_are_pending_for_iteration_and_selection() {
    for groups in [
        "(true ? collect(['a','b'])->chunk(1) : collect([]))",
        "(true ? collect(['a','b'])->chunk(1) : false)",
        "(collect(['a','b'])->chunk(1) ?? collect([]))",
    ] {
        for input in [
            format!("@foreach({groups} as $group){{{{ $group }}}}@endforeach"),
            format!("@forelse({groups} as $group){{{{ $group }}}}@empty empty @endforelse"),
            format!("{{{{ {groups}->first() }}}}"),
            format!("{{{{ {groups}->get(0) }}}}"),
            format!("{{{{ {groups}[0] }}}}"),
            format!(
                "@php($groups = {groups})@foreach($groups as $group){{{{ $group }}}}@endforeach"
            ),
        ] {
            pending_collection(&input, &Config::default());
        }
    }
}

#[test]
fn chunk_object_type_checks_and_identity_are_pending() {
    for input in [
        "@foreach(collect(['a','b'])->chunk(1) as $group){{ is_array($group) }}@endforeach",
        "{{ collect(['a','b'])->chunk(1)->first() === ['a'] }}",
        "{{ collect(['a','b'])->chunk(1)[0] !== ['a'] }}",
        "{{ is_array(true ? collect(['a'])->chunk(1)->first() : ['b']) }}",
        "{{ (true ? collect(['a'])->chunk(1)->first() : ['b']) === ['a'] }}",
    ] {
        pending_collection(input, &Config::default());
    }
}
