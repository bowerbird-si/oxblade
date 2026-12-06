#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    check::{Checker, Scope},
    engine::Environment,
    loader::{MemoryLoader, Source},
    shape::TypeRegistry,
    span::SourceMap,
};

#[test]
fn string_signature_regressions_match_rendering() {
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut sources = SourceMap::new();
    let registry = TypeRegistry::default();
    for (source, expected) in [
        ("{{ 'abc'.substr_replace('x') }}", Some("x")),
        ("{{ 'a__b'.deduplicate().upper() }}", Some("A__B")),
        ("{{ 'abc'.ascii(None) }}", None),
    ] {
        let template = env
            .parse_source(&Source::new("probe", source), &mut sources)
            .unwrap()
            .template;
        let report = Checker::new(&registry, &sources, &()).check(&template, &Scope::new());
        assert_eq!(
            report.is_clean(),
            expected.is_some(),
            "{source}: {}",
            report.render(&sources)
        );
        assert_eq!(
            env.render_str(source, Default::default()).ok().as_deref(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn markdown_signatures_match_the_render_feature() {
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut failures = Vec::new();
    for expression in [
        "str::markdown('**bold**')",
        "str::inline_markdown('**bold**')",
        "'**bold**'.markdown()",
        "'**bold**'.inline_markdown()",
    ] {
        check_pair(
            &env,
            &format!("{{{{ {expression} }}}}"),
            cfg!(feature = "markdown"),
            &mut failures,
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn check_pair(
    env: &Environment<MemoryLoader>,
    source: &str,
    accepted: bool,
    failures: &mut Vec<String>,
) {
    let mut sources = SourceMap::new();
    let registry = TypeRegistry::default();
    let parsed = env
        .parse_source(&Source::new("probe", source), &mut sources)
        .unwrap();
    assert!(parsed.errors.is_empty(), "{source}: {:?}", parsed.errors);
    let report = Checker::new(&registry, &sources, &()).check(&parsed.template, &Scope::new());
    let rendered = env.render_str(source, Default::default());
    if report.is_clean() != accepted || rendered.is_ok() != accepted {
        failures.push(format!(
            "{source}: expected accepted={accepted}, renderer={rendered:?}, checker={}\n{}",
            report.is_clean(),
            report.render(&sources)
        ));
    }
}

#[test]
fn optional_and_overloaded_string_methods_check_the_same_calls_they_render() {
    // Use @let so a list, map, or union result need not itself be printable. Each row
    // exercises the omitted/short form, explicit positional arguments and excess arity.
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut failures = Vec::new();
    for (aliases, min, args) in [
        ("length", 0, &["'UTF-8'"][..]),
        ("word_count word_count_with", 0, &["'_'"][..]),
        (
            "contains contains_any doesnt_contain is",
            1,
            &["'A'", "true"][..],
        ),
        ("contains_all", 1, &["['A']", "true"][..]),
        ("is_url", 0, &["['https']"][..]),
        ("is_uuid", 0, &["4"][..]),
        (
            "trim trim_with ltrim ltrim_with rtrim rtrim_with",
            0,
            &["'A'"][..],
        ),
        (
            "transliterate transliterate_with ascii ascii_with",
            0,
            &["'en'"][..],
        ),
        ("snake snake_with", 0, &["'_'"][..]),
        ("ucwords ucwords_with", 0, &["' '"][..]),
        ("deduplicate deduplicate_with", 0, &["['A']"][..]),
        (
            "studly studly_with pascal pascal_with initials initials_with from_base64 from_base64_with",
            0,
            &["false"][..],
        ),
        ("convert_case convert_case_with", 0, &["0"][..]),
        (
            "replace replace_with replace_many",
            2,
            &["'A'", "'b'", "true"][..],
        ),
        ("wrap unwrap", 1, &["'A'", "'B'"][..]),
        ("remove remove_with", 1, &["'A'", "false"][..]),
        ("limit limit_with", 0, &["3", "'…'", "true"][..]),
        ("words words_with", 0, &["2", "'…'"][..]),
        ("plural plural_studly plural_pascal", 0, &["2"][..]),
        ("slug slug_with", 0, &["'-'", "'en'", "{ A: 'B' }"][..]),
        ("mask mask_with", 2, &["'*'", "0", "2"][..]),
        (
            "pad_left pad_left_with pad_right pad_right_with pad_both pad_both_with",
            1,
            &["5", "'_'"][..],
        ),
        ("substr", 1, &["0", "2", "'UTF-8'"][..]),
        (
            "substr_replace substr_replace_values",
            1,
            &["'x'", "1", "2"][..],
        ),
        ("substr_count", 1, &["'A'", "0", "2"][..]),
        ("position", 1, &["'A'", "0", "'UTF-8'"][..]),
        ("excerpt", 0, &["'A'", "{ radius: 2 }"][..]),
        ("replace_matches", 2, &["'/A/'", "'x'", "1"][..]),
        ("word_wrap word_wrap_with", 0, &["3", "' '", "false"][..]),
        ("explode", 1, &["' '", "2"][..]),
        #[cfg(feature = "markdown")]
        (
            "markdown inline_markdown",
            0,
            &["{ html_input: 'strip' }"][..],
        ),
    ] {
        for name in aliases.split_whitespace() {
            let receiver = if name.starts_with("from_base64") {
                "'YWJj'"
            } else {
                "'Ab c'"
            };
            for arity in 0..=args.len() {
                let call = format!(
                    "@let(result = {receiver}.{name}({}))",
                    args[..arity].join(", ")
                );
                check_pair(&env, &call, arity >= min, &mut failures);
            }
            let call = format!(
                "@let(result = {receiver}.{name}({}, None))",
                args.join(", ")
            );
            check_pair(&env, &call, false, &mut failures);
        }
    }

    for (call, accepted) in [
        ("'abc'.append()", true),
        ("'abc'.append('x', 1)", true),
        ("'abc'.append(None)", false),
        ("'abc'.prepend()", true),
        ("'abc'.prepend('x', 1)", true),
        ("'abc'.prepend(None)", false),
        ("'abc'.ascii(None)", false),
        ("'abc'.ascii(7)", false),
        ("'abc'.snake(None)", false),
        ("'abc'.ucwords().upper()", true),
        ("'abc'.trim(None)", true),
        ("'abc'.trim(7)", false),
        ("'abc'.substr_replace(None, None, None)", true),
        ("'abc'.substr_replace(7)", false),
        ("'abc'.substr_replace(['x']).upper()", true),
        ("'abc'.substr_replace({ first: 'x' }).upper()", true),
        ("'abc'.substr_replace([None]).upper()", true),
        ("'abc'.substr_replace({ first: None }).upper()", true),
        ("'abc'.substr_replace(Some([None])).upper()", true),
        ("'abc'.substr_replace(Some({ first: 'x' })).upper()", true),
        ("'abc'.substr_replace(['x'], [0])", false),
        ("'abc'.ucwords(None).upper()", true),
        ("'abc'.replace(['a'], ['x'])", false),
        ("'abc'.replace_with(['a'], ['x'])", true),
        ("str::substr_replace('abc', { first: None }).upper()", true),
        ("str::substr_replace('abc', 'x', [0])", false),
        ("str::substr_replace(['abc'], ['x'], [0]).join(',')", true),
        ("'abc'.substr_replace('x', false)", false),
        ("'abc'.deduplicate('_')", true),
        ("'abc'.deduplicate(None)", false),
        ("'abc'.deduplicate(7)", false),
        ("'abc'.deduplicate('').upper()", false),
        ("str::deduplicate('a__b').upper()", true),
        ("str::deduplicate('abc', '').upper()", false),
        ("'abc'.transliterate_strict(|text| text)", true),
        ("'abc'.transliterate_strict(None, |text| text)", true),
        ("'abc'.transliterate_strict()", false),
        ("'abc'.starts_with('a')", true),
        ("'abc'.starts_with(['a', 'b'])", false),
        ("str::starts_with('abc', ['a', 'b'])", true),
        ("'abc'.ends_with(['a', 'c'])", false),
        ("'abc'.contains(['a', 'b'])", false),
        ("'abc'.contains(['a', 'b'], true)", true),
        ("'abc'.starts_with(1)", false),
        ("'42'.parse::<i64>()", true),
        ("'42'.parse::<f64>()", true),
        ("'42'.parse::<String>()", false),
    ] {
        check_pair(
            &env,
            &format!("@let(result = {call})"),
            accepted,
            &mut failures,
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn optional_numeric_date_and_collection_calls_have_rendered_counterparts() {
    // All arities use actual domain values (a locale, a calendar unit, or a closure),
    // instead of probing with None and counting argument errors as a dispatch match.
    let env = Environment::builder(MemoryLoader::new())
        .clock(std::sync::Arc::new(|| {
            "2026-01-03T00:00:00Z[UTC]".parse().unwrap()
        }))
        .build();
    let mut failures = Vec::new();
    let date = "date('2026-01-01T00:00:00Z')";
    for (receiver, aliases, min, args) in [
        (
            "(3)",
            "format format_with percentage percentage_with spell spell_with",
            0,
            &["2", "3", "'en'", "None"][..],
        ),
        (
            "(3)",
            "file_size file_size_with abbreviate abbreviate_with",
            0,
            &["2", "3"][..],
        ),
        (
            "(3)",
            "for_humans for_humans_with",
            0,
            &["2", "3", "false"][..],
        ),
        (
            "(3)",
            "currency currency_with",
            0,
            &["'USD'", "2", "None", "'en'"][..],
        ),
        ("(3)", "ordinal spell_ordinal", 0, &["'en'", "None"][..]),
        (date, "locale", 0, &["'en'"][..]),
        (
            date,
            "translated_format translated_format_in iso_format iso_format_in",
            1,
            &["'YYYY'", "'en'"][..],
        ),
        (
            date,
            "calendar calendar_in diff_for_humans diff_for_humans_in",
            0,
            &[date, "'en'"][..],
        ),
        (date, "min max average is_birthday", 0, &[date][..]),
        (
            date,
            "first_of_month first_of_quarter first_of_year last_of_month last_of_quarter last_of_year start_of_week start_of_week_on end_of_week end_of_week_on",
            0,
            &["1"][..],
        ),
        (
            date,
            "is_start_of_day is_end_of_day is_start_of_day_with_precision is_end_of_day_with_precision",
            0,
            &["true"][..],
        ),
        (
            date,
            "is_same_month_with_year is_same_quarter_with_year",
            1,
            &[date, "true"][..],
        ),
        (date, "set_time", 2, &["1", "2", "3", "4"][..]),
        (date, "set_iso_date", 2, &["2026", "1", "3"][..]),
        (date, "between", 2, &[date, date, "true"][..]),
        (
            date,
            "add_day sub_days add_month_no_overflow sub_months_with_overflow",
            0,
            &["1"][..],
        ),
        (date, "add_unit sub_unit", 1, &["'day'", "1"][..]),
        (
            date,
            "add_unit_with_overflow sub_unit_no_overflow",
            1,
            &["'month'", "1", "false"][..],
        ),
        (date, "diff_in_days", 0, &[date, "false", "true"][..]),
        (
            date,
            "diff_in_unit",
            1,
            &["'day'", date, "false", "true"][..],
        ),
        ("[1, 2]", "filter reject", 0, &["|n| n > 1"][..]),
        (
            "[1, 2]",
            "sum avg average min max median mode count_by",
            0,
            &["|n| n"][..],
        ),
        ("[1, 2]", "sort", 0, &["|a, b| a - b"][..]),
        ("[1, 2]", "chunk", 1, &["2", "true"][..]),
        ("[1, 2]", "nth slice", 1, &["1", "1"][..]),
        ("[1, 2]", "get", 1, &["0", "1"][..]),
        (
            "[1, 2]",
            "reduce reduce_with_keys",
            1,
            &["|acc, item| item", "0"][..],
        ),
        ("[[1], [2]]", "flatten", 0, &["1"][..]),
        ("['a', 'b']", "join", 1, &["', '", "' and '"][..]),
        ("[{ n: 1 }, { n: 2 }]", "pluck", 1, &["'n'", "'n'"][..]),
        ("[{ n: 1 }, { n: 2 }]", "group_by", 1, &["'n'", "true"][..]),
    ] {
        for name in aliases.split_whitespace() {
            for arity in min..=args.len() {
                let call = format!(
                    "@let(result = {receiver}.{name}({}))",
                    args[..arity].join(", ")
                );
                check_pair(&env, &call, true, &mut failures);
            }
            let call = format!(
                "@let(result = {receiver}.{name}({}, None))",
                args.join(", ")
            );
            check_pair(&env, &call, false, &mut failures);
        }
    }
    for (call, accepted) in [
        ("collect('blue').first()", true),
        ("collect('blue').map(|x| x).first()", true),
        (
            "collect({ first: 'blue' }).filter(None).map(|x| x).get('first')",
            true,
        ),
        (
            "collection::from_json('[1,2]').map(|x| x).values().join(',')",
            true,
        ),
        ("collect('blue').first(None, false)", true),
        ("collect('blue').get('missing', false)", true),
        ("collect([1, 2]).reject(1).join(',', None)", true),
        ("collect([{ n: 1 }]).sole('n', '==', 1)", true),
        ("collect([{ n: 1 }]).every('n', 1)", true),
        ("collect([{ n: 1 }]).partition('n', 1)", true),
        (
            "collect([{ n: 1 }]).where_in('n', { first: 1 }, true)",
            true,
        ),
        ("collect([1, 2]).sliding()", true),
        ("collect([1, 2]).cross_join()", true),
        ("collect([1, 2]).contains_one_item(|x| x == 2)", true),
        (
            "collect([[1], [2]]).map_spread(|item, key| item + key)",
            true,
        ),
        ("collect('blue').map(|| 'red').join(',')", true),
        ("collect('blue').map()", false),
        ("collect('blue').unknown()", false),
        ("collect('blue').map(|x| x).join(',', 1)", false),
        ("collect([{ n: 1 }]).where_strict('n')", false),
        ("collect([{ n: 1 }]).contains_strict('n', '==', 1)", false),
        ("collect('blue').get(true)", false),
    ] {
        check_pair(
            &env,
            &format!("@let(result = {call})"),
            accepted,
            &mut failures,
        );
    }
    for name in [
        "contains",
        "some",
        "doesnt_contain",
        "doesnt_contain_strict",
    ] {
        for (args, accepted) in [
            ("'n', 1", true),
            ("'n', '==', 1", true),
            ("'n', '==', 1, None", false),
        ] {
            let call = format!("@let(result = [{{ n: 1 }}, {{ n: 2 }}].{name}({args}))");
            check_pair(&env, &call, accepted, &mut failures);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn attribute_and_slot_optional_forms_match_runtime() {
    let mut failures = Vec::new();
    for (call, accepted) in [
        ("attributes.all()", true),
        ("attributes.all(None)", true),
        ("attributes.all(['class'])", true),
        ("attributes.all(3)", false),
        ("attributes.merge()", true),
        ("attributes.merge({ class: 'base' })", true),
        ("attributes.merge({ class: 'base' }, false)", true),
        ("attributes.merge({ class: 'base' }, None)", false),
        ("attributes.get('class')", true),
        ("attributes.get('class', || 'base')", true),
        ("attributes.get(None, 'base')", false),
        ("attributes.first()", true),
        ("attributes.first('base')", true),
        ("attributes.first('base', 'extra')", false),
        ("attributes.when(true, |bag| bag)", true),
        ("attributes.when(false, |bag| bag, |bag| bag)", true),
        ("attributes.when(1, |bag| bag)", false),
        ("attributes.unless(true, |bag| bag)", true),
        ("attributes.unless(false, |bag| bag, |bag| bag)", true),
        ("attributes.unless(None, |bag| bag)", false),
        ("slot.has_actual_content()", true),
        ("slot.has_actual_content(|text| text.len() > 0)", true),
    ] {
        let source = format!("@props(attributes: AttributeBag, slot: Slot)\n@let(result = {call})");
        let env =
            Environment::builder(MemoryLoader::new().view("components.probe", source.as_str()))
                .build();
        let mut sources = SourceMap::new();
        let registry = TypeRegistry::default();
        let template = env
            .parse_source(&Source::new("probe", source.as_str()), &mut sources)
            .unwrap()
            .template;
        let report = Checker::new(&registry, &sources, &()).check(&template, &Scope::new());
        let rendered = env.render_str("<x-probe>body</x-probe>", Default::default());
        if report.is_clean() != accepted || rendered.is_ok() != accepted {
            failures.push(format!("{call}: {rendered:?}\n{}", report.render(&sources)));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
