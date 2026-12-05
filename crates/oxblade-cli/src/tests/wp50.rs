use super::*;

#[test]
fn unsupported_collection_comparisons_and_mutations_are_pending() {
    for call in [
        "random(1)",
        "whereIn('id', ['1'])",
        "sortBy('unknown')",
        "unique()",
        "forget(0)",
        "push('new')",
        "map('trim')",
    ] {
        let input = format!("{{{{ collect(['a', 'b'])->{call} }}}}");
        let (output, report, _) =
            migration::migrate(&input, "collection.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{input} migrated to {output}");
        assert!(output.contains("todo("), "{output}");
    }
}

#[test]
fn numeric_offsets_on_untyped_receivers_are_pending() {
    for input in [
        "{{ $chars['1'] ?? 'fallback' }}",
        "{{ $chars[1] }}",
        "{{ $chars['1suffix'] ?? 'fallback' }}",
        "{{ 'abc'[1] ?? 'fallback' }}",
    ] {
        let (output, report, _) = migration::migrate(input, "offset.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{input} migrated to {output}");
        assert_eq!(report.todos[0].kind, "string-offset");
    }
}

#[test]
fn unused_collection_loop_key_does_not_add_a_helper() {
    let source = "@foreach(collect(['a','b'])->skip(1) as $key => $value){{ $value }}@endforeach";
    let (output, report, _) = migration::migrate(source, "loop.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{output}");
    assert!(output.contains("(key, value) in "), "{output}");
    assert!(!output.contains("php::collection_entries"), "{output}");
}

#[test]
fn declaring_a_list_distinguishes_numeric_array_keys_from_string_offsets() {
    let config = toml::from_str::<Config>("[types]\nchars = 'list'").unwrap();
    let result = render_migrated(
        "{{ $chars['1'] ?? 'fallback' }}",
        &config,
        [(
            "chars".into(),
            oxblade::value::Value::List(vec![
                oxblade::value::Value::string("a"),
                oxblade::value::Value::string("b"),
            ]),
        )]
        .into(),
    );
    assert_eq!(result, "b");
}

#[test]
fn an_untyped_collection_receiver_is_not_assumed_to_reindex() {
    let source = "{{ $items->skip(1) }}";
    let (output, report, _) =
        migration::migrate(source, "collection.blade.php", &Config::default());
    assert_eq!(report.pending, 1, "{output}");
    assert_eq!(report.todos[0].kind, "collection-method");
    let config = toml::from_str::<Config>("[types]\nitems = 'list'").unwrap();
    let (output, report, _) =
        migration::migrate("{{ $items->random(1) }}", "random.blade.php", &config);
    assert_eq!(report.pending, 1, "{output}");
    let data = [(
        "items".into(),
        oxblade::value::Value::List(vec![
            oxblade::value::Value::string("a"),
            oxblade::value::Value::string("b"),
        ]),
    )]
    .into();
    assert_eq!(
        render_migrated(source, &config, data),
        "{&quot;1&quot;:&quot;b&quot;}"
    );
}

#[test]
fn nullable_collection_helpers_do_not_evaluate_arguments_on_null() {
    let source = "{{ $items?->slice(expensive()) ?? 'safe' }}";
    let config = toml::from_str::<Config>(
        "[types]\nitems = 'collection'\n[helpers]\nexpensive = 'fail_if_called'",
    )
    .unwrap();
    let data = [("items".into(), oxblade::value::Value::Null)].into();
    // The Rust helper is deliberately unregistered. It would fail if evaluated.
    assert_eq!(render_migrated(source, &config, data), "safe");
}

#[test]
fn empty_translation_replacements_migrate_as_maps() {
    let source = "{{ __('message', [], 'en') }}|@lang('message', [], 'en')|{{ trans_choice('message', 2, [], 'en') }}|@choice('message', 2, [], 'en')";
    let (output, report, _) =
        migration::migrate(source, "translation.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(
        output,
        "{{ __('message', {}, 'en') }}|@lang('message', {}, 'en')|{{ trans_choice('message', 2, {}, 'en') }}|@choice('message', 2, {}, 'en')",
    );
}
