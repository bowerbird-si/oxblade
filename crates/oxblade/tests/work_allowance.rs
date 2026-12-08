#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{
        DEFAULT_WORK_LIMIT, Environment, Limits, RECOMMENDED_WORK_LIMIT, RenderBudget,
        RequestContext, SharedBudget, UNLIMITED_WORK_LIMIT,
    },
    error::{Error, ErrorKind, LimitKind},
    extend::PrefixComponentRender,
    loader::MemoryLoader,
    value::{Value, ValueMap},
};
use serde_json::json;

fn work_error(label: &str, error: Error) {
    assert_eq!(error.kind, ErrorKind::Limit, "{label}: {error}");
    assert!(
        error.message.starts_with("render work limit exceeded"),
        "{label}: {error}"
    );
    assert!(error.span.is_some(), "{label}: {error}");
}

#[test]
fn evaluation_cannot_hide_work_from_the_allowance() {
    let source = json!({
        "rows": (0..96).map(|id| json!({"pair": [0, id]})).collect::<Vec<_>>(),
        "text": "a".repeat(1024),
        "patterns": vec!["/z/"; 12],
        "pieces": vec!["x"; 40],
        "needles": vec!["no"; 12],
        "swap_keys": (0..32).map(|k| (format!("{}z", "a".repeat(k)), "x")).collect::<std::collections::BTreeMap<_,_>>(),
        "affixes": vec!["a".repeat(511) + "z"; 12],
        "growth": "x".repeat(256),
        "small": "a".repeat(16),
        "translation": ":x ".repeat(512),
        "replacements": { "x": "x".repeat(2048) },
        "replacements_list": vec!["x".repeat(256); 16],
        "query": { "long key ": { "nested": "<>".repeat(512) } },
    });
    let cases = [
        ("recursive dedup", "{{ rows.unique().len() }}".into(), 800),
        ("recursive equality", "{{ rows == rows }}".into(), 120),
        ("padding", "{{ str::pad_right('a', 8192) }}".into(), 400),
        ("repeat", "{{ str::repeat('a', 8192) }}".into(), 400),
        ("join", "{{ pieces.join('separator') }}".into(), 200),
        (
            "multi-pattern matching",
            "{{ text.is_match(patterns) }}".into(),
            3000,
        ),
        (
            "multi-pattern replacement",
            "{{ text.replace_matches(patterns, 'b') }}".into(),
            3000,
        ),
        (
            "sprintf width",
            "{{ php::sprintf('%1024.65536s', 'Tea') }}".into(),
            300,
        ),
        ("JSON encoding", "{{ json(rows) }}".into(), 300),
        ("JS encoding", "{{ js(rows) }}".into(), 300),
        (
            "translation replacements",
            "{{ __(':x', replacements) }}".into(),
            300,
        ),
        (
            "translation formatting",
            "{{ __(translation, { x: 'Tea' }) }}".into(),
            2000,
        ),
        (
            "each string search",
            "{{ text.contains_any(needles) }}".into(),
            3000,
        ),
        (
            "regex replacement growth",
            "{{ small.replace_matches(['/a/', '/z/'], growth) }}".into(),
            14000,
        ),
        (
            "range construction",
            "{{ collection::range(1, 2000).len() }}".into(),
            300,
        ),
        (
            "times construction",
            "{{ collection::times(2000).len() }}".into(),
            300,
        ),
        (
            "PHP array fill",
            "{{ php::array_fill(0, 1000, 'abc').len() }}".into(),
            400,
        ),
        (
            "array string replacement",
            "{{ str::replace_array('a', replacements_list, small) }}".into(),
            1800,
        ),
        (
            "each prefix comparison",
            "{{ str::starts_with(text, affixes) }}".into(),
            3000,
        ),
        ("read-only error fallback", "{{ errors }}".into(), 250),
        ("swap dictionary", "{{ text.swap(swap_keys) }}".into(), 3000),
        (
            "deduplicate scans",
            "{{ text.deduplicate_with(needles) }}".into(),
            3000,
        ),
        (
            "case-insensitive growth",
            "{{ str::replace('A', growth, text, false) }}".into(),
            10000,
        ),
        (
            "query path and encoded bytes",
            "{{ query.query().len() }}".into(),
            300,
        ),
        ("region dispatch", "@part() @endpart ".repeat(20), 8),
        ("owned binding read", "{{ ignore(owned) }}".repeat(20), 800),
        ("component dispatch", "<x-blank />".repeat(16), 10),
        ("directive dispatch", "@noop() ".repeat(16), 10),
    ];
    for (name, template, allowance) in cases {
        let env = Environment::builder(
            MemoryLoader::new()
                .view("page", template)
                .view("components.blank", ""),
        )
        .work_limit(allowance)
        .helper("ignore", std::sync::Arc::new(|_| Ok(Value::Null)))
        .region_fn(
            "part",
            "endpart",
            oxblade::region::Registration::new("fixture.part", "1"),
            |_| Ok(()),
        )
        .unwrap()
        .directive_fn("noop", |_, _, _| Ok(()))
        .unwrap()
        .build();
        let mut data = source
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), Value::Json(v)))
            .collect::<ValueMap<'_>>();
        data.insert(
            "owned".into(),
            Value::List(vec![
                Value::List(vec![Value::string("owned".repeat(8)); 4]);
                4
            ]),
        );
        let mut request = RequestContext::default();
        if name == "read-only error fallback" {
            request.errors.insert(
                "bag".into(),
                Value::List(vec![Value::string("data".repeat(100)); 10]),
            );
        }
        work_error(
            name,
            env.render_layers("page", [data], &request, None)
                .unwrap_err(),
        );
    }
}

fn nested(request: &RequestContext<'_>) -> oxblade::error::Result<()> {
    let mut request = request.clone();
    request.budget = request.budget.as_ref().map(|budget| {
        budget
            .with_work_limit(budget.remaining_work())
            .with_work_limit(usize::MAX)
    });
    let env = Environment::builder(MemoryLoader::new().view("child", "{{ 1 }}{{ 2 }}")).build();
    env.render_layers("child", [ValueMap::new()], &request, None)?;
    Ok(())
}

#[test]
fn callbacks_inherit_implicit_and_explicit_work_ceilings() {
    for (name, template) in [
        ("directive", "@child()"),
        ("eager block", "@descend()@enddescend"),
        ("lazy block", "@later()@endlater"),
        ("component", "<x-nested-child />"),
    ] {
        for limit in [3, 1] {
            let env = Environment::builder(MemoryLoader::new().view("page", template))
                .work_limit(limit)
                .directive_fn("child", move |_, _, cx| nested(cx.request()))
                .unwrap()
                .block_directive_fn("descend", "enddescend", move |_, _, _, cx| {
                    nested(cx.request())
                })
                .unwrap()
                .block_directive_fn_lazy("later", "endlater", move |_, _, _, cx| {
                    nested(cx.request())
                })
                .unwrap()
                .component_prefix("nested", move |_, _, cx, _| {
                    nested(cx.request())?;
                    Ok(PrefixComponentRender::Direct)
                })
                .build();
            work_error(name, env.render("page", ValueMap::new()).unwrap_err());

            let root = RenderBudget::new(Limits::default()).with_work_limit(limit + 10);
            let request = RequestContext::default().with_budget(root.clone());
            work_error(
                name,
                env.render_layers("page", [ValueMap::new()], &request, None)
                    .unwrap_err(),
            );
            assert_eq!(root.remaining_work(), 10, "{name}");
        }
    }
}

#[test]
fn sequential_roots_share_work_and_failed_debits_do_not_refund() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("one", "{{ 1 }}")
            .view("two", "{{ 1 }}{{ 2 }}"),
    )
    .build();
    let shared = SharedBudget::new(Limits::default()).with_work_limit(4);
    let render = |name, shared: &SharedBudget| {
        let request = RequestContext::default().with_budget(RenderBudget::from_shared(shared));
        env.render_layers(name, [ValueMap::new()], &request, None)
    };
    assert_eq!(render("one", &shared).unwrap(), "1");
    let child = shared.with_work_limit(2).with_work_limit(usize::MAX);
    work_error("second render", render("two", &child).unwrap_err());
    let exhausted = shared.with_work_limit(0).with_work_limit(usize::MAX);
    work_error("exhausted", render("one", &exhausted).unwrap_err());
    assert_eq!(RenderBudget::from_shared(&shared).remaining_work(), 0);
}

#[test]
fn borrowed_collection_metadata_is_constant_work() {
    let source = json!({ "rows": (0..16_384).collect::<Vec<_>>() });
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", "@foreach(row in rows){{ rows.len() }}@endforeach")
            .view(
                "metadata",
                "{{ rows.first() }}{{ rows.last() }}{{ rows.is_empty() }}",
            ),
    )
    .work_limit(oxblade::engine::RECOMMENDED_WORK_LIMIT)
    .build();
    let output = env.render_json("page", &source).unwrap();
    assert_eq!(output.len(), 81_920);
    assert_eq!(output, "16384".repeat(16_384));

    let request = RequestContext::default()
        .with_budget(RenderBudget::new(Limits::default()).with_work_limit(30));
    let data = ValueMap::from_iter([("rows".into(), Value::Json(&source["rows"]))]);
    assert_eq!(
        env.render_layers("metadata", [data], &request, None)
            .unwrap(),
        "016383false"
    );
}

#[test]
fn readonly_user_is_borrowed() {
    let owned = Value::List(vec![Value::string("data".repeat(100)); 10]);
    let env = Environment::builder(MemoryLoader::new().view("name", "{{ user.name }}".repeat(10)))
        .work_limit(250)
        .build();
    let request = RequestContext::default().with_user(Value::Map(ValueMap::from_iter([
        ("name".into(), Value::string("Tea")),
        ("details".into(), owned),
    ])));
    assert_eq!(
        env.render_layers("name", [ValueMap::new()], &request, None)
            .unwrap(),
        "Tea".repeat(10)
    );
}

#[test]
fn string_precision_only_charges_the_actual_text() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@for(i in 0..1024){{ php::sprintf('%.65536s', 'Tea') }}@endfor",
    ))
    .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "Tea".repeat(1024)
    );
}

#[test]
fn standalone_and_inline_regions_charge_one_dispatch() {
    use oxblade::region::{RegionState, Registration};
    use std::sync::{Arc, Mutex};

    let saved = Arc::new(Mutex::new(None));
    let capture = Arc::clone(&saved);
    let env = Environment::builder(MemoryLoader::new().view("page", "@part()@endpart"))
        .region_view("page")
        .region_fn(
            "part",
            "endpart",
            Registration::new("fixture.part", "1"),
            move |region| {
                if let Some(selection) = region.selection() {
                    *capture.lock().unwrap() = Some(selection.clone());
                }
                Ok(())
            },
        )
        .unwrap()
        .build();
    let request = RequestContext::default()
        .with_budget(RenderBudget::new(Limits::default()).with_work_limit(1));
    assert_eq!(
        env.render_layers("page", [ValueMap::new()], &request, None)
            .unwrap(),
        ""
    );
    let selection = saved.lock().unwrap().take().unwrap();
    work_error(
        "standalone region",
        env.render_region(&selection, &RegionState::default(), &request)
            .unwrap_err(),
    );
}

#[test]
fn metered_regex_preserves_byte_oriented_static_sequences() {
    let source = json!({ "subject": "é!", "patterns": [r"/\xC3/", r"/\xA9/"] });
    let env = Environment::builder(
        MemoryLoader::new().view("page", "{{ subject.replace_matches(patterns, '') }}"),
    )
    .build();
    assert_eq!(env.render_json("page", &source).unwrap(), "!");
}

#[test]
fn ambient_work_cannot_be_bypassed_by_installing_an_explicit_budget() {
    let child = Environment::builder(MemoryLoader::new().view("child", "{{ 1 }}{{ 2 }}"))
        .work_limit(UNLIMITED_WORK_LIMIT)
        .build();
    let env = Environment::builder(MemoryLoader::new().view("parent", "@child()"))
        .work_limit(3)
        .directive_fn("child", move |_, _, cx| {
            assert!(cx.request().budget.is_none());
            let request = cx
                .request()
                .clone()
                .with_budget(RenderBudget::new(Limits::default().unlimited_work()));
            child
                .render_layers("child", [ValueMap::new()], &request, None)
                .map(|_| ())
        })
        .unwrap()
        .build();
    work_error(
        "explicit budget inside an implicit callback",
        env.render("parent", ValueMap::new()).unwrap_err(),
    );
}

#[derive(serde::Serialize, oxblade::Shape, oxblade::View)]
#[view("show")]
struct DisplayProbe {
    #[shape(display = "month")]
    month: String,
}

#[test]
fn delegating_values_keep_work_limits() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("show", "{{ month.repeat(2000).len() }}")
            .view("slot", "<x-probe>Tea</x-probe>")
            .view("components.probe", "{{ slot.repeat(2000).len() }}"),
    )
    .stringable("month", |_| "December".into())
    .work_limit(300)
    .build();
    work_error(
        "typed display",
        env.render_model(&DisplayProbe { month: "12".into() })
            .unwrap_err(),
    );
    work_error(
        "component slot",
        env.render("slot", ValueMap::new()).unwrap_err(),
    );
}

#[test]
fn error_bag_checks_do_not_collect_messages() {
    let source = json!({"email": vec!["invalid"; 50_000], "empty": []});
    let request = RequestContext::default()
        .with_errors(ValueMap::from([("default".into(), Value::Json(&source))]));
    let env = Environment::builder(MemoryLoader::new()
        .view("check", "{{ errors.any() }}:{{ errors.has('email') }}:{{ errors.has('empty') }}:{{ errors.first('email') }}")
        .view("all", "{{ errors.all().len() }}"))
        .work_limit(128)
        .build();
    let render = |name| env.render_layers(name, [ValueMap::new()], &request, None);
    assert_eq!(render("check").unwrap(), "true:true:false:invalid");
    work_error("collecting all messages", render("all").unwrap_err());
}

#[test]
fn tiny_output_does_not_hide_traversal_cost() {
    let source = json!({
        "text": "a".repeat(8192) + "z",
        "spaces": " ".repeat(8192) + "z",
        "utf8": "é".repeat(8192) + "z",
        "json_text": " ".repeat(8192) + "false",
        "identifiers": "a".repeat(8192),
        "list": (0..512).collect::<Vec<_>>(),
        "array": (0..512).rev().collect::<Vec<_>>(),
        "rows": (0..512).map(|id| json!({"id": id, "value": id})).collect::<Vec<_>>(),
        "false_row": (0..512).map(|i| i + usize::from(i == 511)).collect::<Vec<_>>(),
        "map": (0..512).map(|i| (format!("item{i}"), json!(i))).collect::<serde_json::Map<_, _>>(),
        "nested": { "nested key": { "key": "<&".repeat(4096) } },
        "needle": "a".repeat(2048),
        "dictionary": { "aa": "x", "aaaa": "y" },
        "noop_terms": vec!["no"; 20],
        "slug_terms": (0..20).map(|id| (format!("no{id}"), json!("x"))).collect::<serde_json::Map<_,_>>(),
        "noop_regex": vec!["/no/"; 20],
        "short": "a".repeat(128),
        "replacement": "a".repeat(480),
        "numeric": "0".repeat(8192) + "1",
        "nonzero_tail": "0".repeat(8192) + "2",
        "prefix_subject": "a".repeat(8192),
        "prefix_search": "A".repeat(128) + "z",
        "long_suffix": "z".to_owned() + &"a".repeat(8192),
        "short_labels": vec!["a"; 128],
        "callback_default": "m".repeat(8192),
        "wrap_separator": "|".repeat(512),
        "long_rules": (0..64).map(|i| format!("absent-{i}")).collect::<Vec<_>>(),
        "growing_terms": ["x", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9"],
    });
    let cases = [
        (
            "callback target scan",
            "str::parse_callback(text).len()",
            400,
        ),
        (
            "callback scanned target and copied fields",
            "str::parse_callback(text).len()",
            20_000,
        ),
        (
            "callback copies a borrowed default",
            "str::parse_callback('Controller', callback_default).len()",
            400,
        ),
        (
            "PHP wraps copy each inserted separator",
            "php::wordwrap('abcd', 1, wrap_separator, true).len()",
            400,
        ),
        (
            "Laravel wraps copy each inserted separator",
            "str::word_wrap('東京大阪', 1, wrap_separator, true).len()",
            400,
        ),
        (
            "PHP lowercase conversion",
            "php::strtolower(text).len()",
            400,
        ),
        (
            "PHP uppercase conversion",
            "php::strtoupper(text).len()",
            400,
        ),
        (
            "PHP uppercase first copies the input",
            "php::ucfirst(text).len()",
            400,
        ),
        (
            "PHP lowercase first copies the input",
            "php::lcfirst(text).len()",
            400,
        ),
        (
            "PHP uppercase words conversion",
            "php::ucwords(text).len()",
            400,
        ),
        (
            "PHP uppercase words scans custom separators",
            "php::ucwords('tea', callback_default).len()",
            400,
        ),
        (
            "PHP str_replace visits rules longer than the subject",
            "php::str_replace(long_rules, 'x', short_labels).len()",
            2000,
        ),
        (
            "PHP str_ireplace visits rules longer than the subject",
            "php::str_ireplace(long_rules, 'x', short_labels).len()",
            2000,
        ),
        (
            "PHP explode searches even when nothing is returned",
            "php::explode(',', text, -1).len()",
            400,
        ),
        (
            "Laravel explode pays for an unread tail it copies",
            "text.explode(',', 1).first().len()",
            400,
        ),
        (
            "PHP mb_str_split copies selected fields",
            "php::mb_str_split(text, 100000).first().len()",
            12_000,
        ),
        (
            "directional search scans a long prefix",
            "text.before('z').len()",
            400,
        ),
        (
            "reverse search scans a long suffix",
            "long_suffix.after_last('z').len()",
            400,
        ),
        ("blank scan", "blank(spaces)", 400),
        ("filled scan", "filled(spaces)", 400),
        ("empty scan", "empty(spaces)", 400),
        (
            "prefix-heavy case-insensitive search",
            "php::str_ireplace(prefix_search, '', prefix_subject).len()",
            2000,
        ),
        (
            "PHP numeric string offset",
            "php::offset_get('ok', numeric)",
            400,
        ),
        ("full numeric predicate", "php::is_numeric(numeric)", 400),
        ("PHP numeric prefix cast", "php::intval(numeric)", 400),
        ("PHP floating prefix cast", "php::floatval(numeric)", 400),
        ("PHP numeric arithmetic", "php::add(numeric, 1)", 400),
        (
            "PHP increment scans numeric strings",
            "php::inc(numeric)",
            400,
        ),
        (
            "PHP indexed writes account for key length",
            "php::array_set([], [numeric], 4).len()",
            400,
        ),
        ("PHP numeric ordering", "php::rel('<', numeric, 1)", 400),
        (
            "PHP spaceship",
            "php::spaceship(numeric, nonzero_tail)",
            400,
        ),
        (
            "PHP string equality",
            "php::loose_eq(numeric, nonzero_tail)",
            400,
        ),
        (
            "native range bound",
            "@for(i in numeric..2){{ i }}@endfor",
            400,
        ),
        (
            "PHP numeric-string comparison",
            "php::loose_eq(numeric, 1)",
            400,
        ),
        (
            "PHP nested numeric comparison",
            "php::loose_eq([numeric], [1])",
            400,
        ),
        (
            "PHP weak int parsing",
            "php::array_fill(numeric, 1, 'a').len()",
            400,
        ),
        ("localized numeric parse", "number::parse_int(numeric)", 400),
        ("native ordered comparison", "numeric < nonzero_tail", 400),
        // Traversals that compute a position or count rather than emit the input.
        (
            "PHP mb_substr forward",
            "php::mb_substr(utf8, 8192, 1)",
            400,
        ),
        (
            "PHP mb_substr backward",
            "php::mb_substr(utf8, -8192, 1)",
            400,
        ),
        (
            "PHP mb_strimwidth",
            "php::mb_strimwidth(utf8, 8192, 1)",
            400,
        ),
        ("PHP mb_strlen", "php::mb_strlen(utf8)", 400),
        ("PHP mb_strpos", "php::mb_strpos(utf8, 'z')", 400),
        ("PHP mb_strwidth", "php::mb_strwidth(utf8)", 400),
        (
            "PHP mb_str_split",
            "php::mb_str_split(utf8, 100000).len()",
            400,
        ),
        ("PHP substr_count", "php::substr_count(text, 'z')", 400),
        ("PHP str_word_count", "php::str_word_count(text)", 400),
        (
            "Laravel substring forward",
            "str::substr(utf8, 8192, 1)",
            400,
        ),
        (
            "Laravel substring negative length",
            "str::substr(utf8, 0, -8192)",
            400,
        ),
        (
            "UTF-8 alias slice",
            "str::substr(utf8, 8192, 1, 'UTF8')",
            400,
        ),
        (
            "UTF-16 decoding",
            "str::substr(utf8, 0, 0, 'UTF-16LE').len()",
            400,
        ),
        ("fluent character offset", "utf8.char_at(8192)", 400),
        (
            "positive and negative take",
            "utf8.take(8192).take(-8192).len()",
            400,
        ),
        ("Laravel character length", "str::length(utf8)", 400),
        ("Laravel position", "utf8.position('z')", 400),
        (
            "Laravel substring replacement",
            "text.substr_replace('', 0).len()",
            400,
        ),
        (
            "Laravel limit walks whitespace",
            "spaces.limit(8192, '').len()",
            400,
        ),
        (
            "Laravel limit strips markup/whitespace",
            "spaces.limit(1, '', true).len()",
            400,
        ),
        ("Laravel word limit", "spaces.words(1, '').len()", 400),
        ("prefix/suffix work", "text.unwrap(needle).len()", 400),
        ("before", "text.before('z').len()", 400),
        ("after", "text.after('z').len()", 400),
        ("between", "text.between('?', 'z').len()", 400),
        ("excerpt", "text.excerpt('z', {radius: 0}).len()", 400),
        ("contains", "str::contains(text, 'absent')", 400),
        ("contains_all", "text.contains_all(['a', 'z'])", 400),
        ("starts_with", "str::starts_with(text, needle)", 400),
        ("ends_with", "str::ends_with(text, needle)", 400),
        ("wildcard", "str::is('a*', text)", 400),
        ("is_json", "str::is_json(json_text)", 400),
        ("is_ascii", "str::is_ascii(identifiers)", 400),
        ("regex is_match", "text.is_match('/z/')", 400),
        ("regex match_first", "text.match('/z/')", 400),
        ("regex match_all", "text.match_all('/z/').len()", 400),
        (
            "regex callback replacement",
            "text.replace_matches(['/a+/', '/z/'], |_| '').len()",
            400,
        ),
        // The per-pass allowance is larger than one input, so these rows
        // detect missing late or no-match passes rather than the first debit.
        (
            "PHP str_replace no-match list",
            "php::str_replace(noop_terms, '', short).len()",
            1900,
        ),
        (
            "PHP str_ireplace no-match list",
            "php::str_ireplace(noop_terms, '', short).len()",
            1900,
        ),
        (
            "PHP str_replace intermediate growth",
            "php::str_replace(growing_terms, [replacement], 'x').len()",
            3000,
        ),
        (
            "PHP str_ireplace intermediate growth",
            "php::str_ireplace(growing_terms, [replacement], 'X').len()",
            3000,
        ),
        (
            "PHP strtr dictionary",
            "php::strtr(text, dictionary).len()",
            400,
        ),
        (
            "Laravel replace passes",
            "str::replace(noop_terms, '', short).len()",
            1900,
        ),
        (
            "Laravel replace insensitive",
            "str::replace(noop_terms, 'x', short, false).len()",
            1900,
        ),
        (
            "Laravel remove passes",
            "str::remove(noop_terms, short).len()",
            1900,
        ),
        (
            "Laravel deduplicate passes",
            "short.deduplicate_with(noop_terms).len()",
            1900,
        ),
        ("Laravel swap", "text.swap(dictionary).len()", 400),
        (
            "slug dictionary passes",
            "short.slug('-', None, slug_terms).len()",
            1900,
        ),
        ("regex pattern attempts", "short.is_match(noop_regex)", 1900),
        (
            "regex replacement stages",
            "short.replace_matches(noop_regex, '').len()",
            1900,
        ),
        // Formatter construction and encoders. Render only length or count.
        ("repeat", "str::repeat('a', 8192).len()", 400),
        ("PHP repeat", "php::str_repeat('a', 8192).len()", 400),
        ("padding", "str::pad_right('a', 8192).len()", 400),
        ("PHP padding", "php::str_pad('a', 8192).len()", 400),
        (
            "sprintf produced width",
            "php::sprintf('%8192s','a').len()",
            400,
        ),
        ("append", "'x'.append(text).len()", 400),
        ("prepend", "'x'.prepend(text).len()", 400),
        ("case transform", "text.upper().len()", 400),
        ("trim", "spaces.trim().len()", 400),
        #[cfg(feature = "markdown")]
        ("Markdown", "str::markdown(text).len()", 400),
        ("base64", "php::base64_encode(text).len()", 400),
        ("URL encoding", "php::urlencode(utf8).len()", 400),
        ("escaping", "php::htmlspecialchars(text).len()", 400),
        ("CRC32", "php::crc32(text)", 400),
        ("json encoding", "json(text).to_string().len()", 400),
        ("js encoding", "js(text).to_string().len()", 400),
        (
            "PHP query encoding",
            "php::http_build_query(nested).len()",
            400,
        ),
        ("query path and encoding", "nested.query().len()", 400),
        (
            "translation replacements",
            "__(':key', {key: text}).len()",
            400,
        ),
        // Collection materialization, recursive comparison, selection, ordering,
        // transforms, aggregation, callbacks, mutation and construction.
        ("late unequal item", "list == false_row", 120),
        ("recursive equivalence", "list == array.sort()", 120),
        ("deduplicate", "list.unique().len()", 120),
        ("set comparisons", "list.diff(array).len()", 120),
        ("sort", "array.sort().len()", 120),
        ("flatten", "rows.flatten().len()", 120),
        ("group", "rows.group_by('id').len()", 120),
        ("select", "rows.where('id', 511).len()", 120),
        ("pluck", "rows.pluck('value').len()", 120),
        ("map callback", "list.map(|i| i + 1).len()", 120),
        ("filter callback", "list.filter(|i| i == 511).len()", 120),
        (
            "reduce callback",
            "list.reduce(|total, i| total + i, 0)",
            120,
        ),
        ("ordinary aggregation", "list.sum()", 120),
        ("join", "list.join(',').len()", 120),
        ("PHP implode", "php::implode(',', list).len()", 120),
        ("native collection JSON", "rows.to_json().len()", 120),
        ("dot paths", "map.dot().len()", 120),
        ("range", "collection::range(0, 8192).len()", 400),
        ("times", "collection::times(8192).len()", 400),
        ("PHP array fill", "php::array_fill(0, 8192, 'a').len()", 400),
    ];
    for (helper, expression, limit) in cases {
        let template = if expression.starts_with('@') {
            expression.to_owned()
        } else {
            format!("{{{{ {expression} }}}}")
        };
        let loader = || MemoryLoader::new().view("page", template.clone());
        let ordinary = Environment::builder(loader())
            .build()
            .render_json("page", &source)
            .unwrap_or_else(|error| panic!("{helper} ({expression}): {error}"));
        assert!(ordinary.len() <= 16, "{helper}: {ordinary}");
        let restricted = Environment::builder(loader())
            .work_limit(limit)
            .build()
            .render_json("page", &source)
            .unwrap_err();
        work_error(helper, restricted);
    }
}

#[test]
fn metadata_and_nearby_boundaries_do_not_scan_the_input() {
    let input = "a".repeat(65_536) + "z";
    let rows = (0..16_384).collect::<Vec<_>>();
    let other = std::iter::once(-1).chain(1..16_384).collect::<Vec<_>>();
    let source = json!({"text": input, "rows": rows, "different_first": other, "text_other": "b".to_owned() + &"a".repeat(65_535) + "z"});
    for (expression, expected) in [
        ("text.len()", "65537"),
        ("php::strlen(text)", "65537"),
        ("str::length(text, '8bit')", "65537"),
        ("rows.len()", "16384"),
        ("rows.is_empty()", "false"),
        ("rows.first()", "0"),
        ("rows.last()", "16383"),
        ("rows == different_first", "false"),
        ("rows == [0]", "false"),
        ("text == 'a'", "false"),
        ("text == text_other", "false"),
        ("php::substr(text, -1, 1)", "z"),
        ("str::substr(text, 0, 1, '8bit')", "a"),
        ("str::substr(text, -1, 1)", "z"),
        ("text.char_at(-1)", "z"),
        ("text.take(1)", "a"),
        ("php::mb_substr(text, -1, 1)", "z"),
        ("php::mb_strimwidth(text, 0, 1)", "a"),
    ] {
        let template = format!("{{{{ {expression} }}}}");
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .work_limit(128)
            .build();
        assert_eq!(
            env.render_json("page", &source).unwrap(),
            expected,
            "{expression}"
        );
    }
}

#[test]
fn empty_php_rules_are_filtered_once_and_keep_their_replacement_slots() {
    let source = json!({
        "searches": vec![""; 8192].into_iter().chain(["a"]).collect::<Vec<_>>(),
        "replacements": vec!["wrong"; 8192].into_iter().chain(["b"]).collect::<Vec<_>>(),
        "subjects": vec!["A"; 4096],
    });
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "{{ php::str_ireplace(searches, replacements, subjects).first() }}",
    ))
    .work_limit(120_000)
    .build();
    assert_eq!(env.render_json("page", &source).unwrap(), "b");
}

#[test]
fn early_predicates_do_not_debit_unread_suffixes() {
    let source = json!({
        "text": "a".repeat(65_536) + "z",
        "invalid": "x".to_owned() + &"a".repeat(65_536),
        "non_ascii": "é".to_owned() + &"a".repeat(65_536),
        "numeric_prefix": "1x".to_owned() + &"9".repeat(65_536),
    });
    for (expression, expected) in [
        ("filled(text)", "true"),
        ("blank(text)", "false"),
        ("empty(text)", "false"),
        ("str::contains(text, 'aa')", "true"),
        ("text.contains('aa')", "true"),
        ("str::starts_with(text, invalid)", "false"),
        ("text.cmp(invalid)", "-1"),
        ("text < invalid", "true"),
        ("str::is('z*', text)", "false"),
        ("str::is('*', text)", "true"),
        ("str::is_json(invalid)", "false"),
        ("str::is_ascii(non_ascii)", "false"),
        ("str::is_ulid(text)", "false"),
        ("str::is_uuid(text)", "false"),
        ("text.is_match('/aa/')", "true"),
        ("text.match('/aa/')", "aa"),
        ("php::loose_eq(true, text)", "true"),
        ("php::loose_eq(1, invalid)", "false"),
        ("php::intval(numeric_prefix)", "1"),
        ("php::is_numeric(numeric_prefix)", "false"),
    ] {
        let env = Environment::builder(
            MemoryLoader::new().view("page", format!("{{{{ {expression} }}}}")),
        )
        .work_limit(128)
        .build();
        assert_eq!(
            env.render_json("page", &source).unwrap(),
            expected,
            "{expression}"
        );
    }
}

#[test]
fn slot_content_predicate_charges_through_the_first_non_comment() {
    for (content, work, expected) in [
        ("x".repeat(8192), 128, Some("true")),
        (format!("<!--{}-->", "x".repeat(8192)), 128, None),
    ] {
        let body = format!("<x-probe>{content}</x-probe>");
        let env = Environment::builder(
            MemoryLoader::new()
                .view("page", body)
                .view("components.probe", "{{ slot.has_actual_content() }}"),
        )
        .work_limit(work)
        .build();
        let actual = env.render("page", ValueMap::new());
        if let Some(expected) = expected {
            assert_eq!(actual.unwrap(), expected);
        } else {
            work_error("slot comment scan", actual.unwrap_err());
        }
    }
}

#[test]
fn realistic_render_cost_is_within_recommended_margin() {
    use oxblade::engine::RECOMMENDED_WORK_LIMIT;

    let cases = [
        (
            "8 MiB report body",
            "@for(i in 0..1024){{ chunk.upper() }}@endfor",
            json!({"chunk": "a".repeat(8192)}),
            Limits::default().output,
        ),
        (
            "10,000 rows, shared 4–6 KiB notices",
            concat!(
                "@foreach(row in rows)<tr><td>{{ row }}</td>",
                "<td>{{ notice.before('\\n') }}</td><td>{{ flags.after_last('|') }}</td>",
                "<td>{{ str::contains(notice, 'alert!') }}</td>",
                "<td>{{ str::length(summary) }}</td><td>{{ summary.position('ref=') }}</td></tr>@endforeach"
            ),
            json!({
                "rows": (0..10_000).collect::<Vec<_>>(),
                "notice": format!("Ready\n{}alert!", "notes.  ".repeat(512)),
                "flags": format!("{}|Healthy", "check ".repeat(680)),
                "summary": format!("{}ref=45", "résumé ".repeat(680)),
            }),
            908_890,
        ),
    ];
    let mut largest = 0;
    for (name, template, data, expected_bytes) in cases {
        let budget = RenderBudget::new(Limits::default()).with_work_limit(RECOMMENDED_WORK_LIMIT);
        let request = RequestContext::default().with_budget(budget.clone());
        let fields = data
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), Value::Json(value)))
            .collect();
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .work_limit(RECOMMENDED_WORK_LIMIT)
            .build();
        let rendered = env
            .render_layers("page", [fields], &request, None)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let used = RECOMMENDED_WORK_LIMIT - budget.remaining_work();
        println!(
            "WP63-MEASURE {name}: {} bytes, {used} work units",
            rendered.len()
        );
        assert_eq!(rendered.len(), expected_bytes, "{name}");
        largest = largest.max(used);
    }
    assert!(largest <= RECOMMENDED_WORK_LIMIT / 4, "largest: {largest}");
}

#[test]
fn directional_slices_and_bounded_searches_skip_unread_bytes() {
    let source = json!({
        "heading": "Ready\n".to_owned() + &"x".repeat(65_536),
        "tail": "x".repeat(65_536) + "\nReady",
        "tags": "[Ready]".to_owned() + &"x".repeat(65_536),
    });
    for (expression, expected) in [
        ("str::before(heading, '\\n')", "Ready"),
        ("heading.before('\\n')", "Ready"),
        ("tail.after_last('\\n')", "Ready"),
        ("tags.between_first('[', ']')", "Ready"),
        ("php::substr_count(heading, 'e', 0, 5)", "1"),
        ("php::substr_count(tail, 'e', -5, 5)", "1"),
        ("php::mb_strpos(heading, 'Ready')", "0"),
        ("php::mb_strpos(tail, 'Ready', -5, '8bit')", "65537"),
        ("str::position(heading, 'Ready')", "0"),
        (
            "tail.replace_last('Ready', '').after_last('\\n').len()",
            "0",
        ),
    ] {
        // A replace still copies its retained bytes. The inexpensive probes
        // above actually return a tiny slice, metadata value, or position.
        let budget = if expression.starts_with("tail.replace_last") {
            150_000
        } else {
            128
        };
        let env = Environment::builder(
            MemoryLoader::new().view("page", format!("{{{{ {expression} }}}}")),
        )
        .work_limit(budget)
        .build();
        assert_eq!(
            env.render_json("page", &source).unwrap(),
            expected,
            "{expression}"
        );
    }
}

#[test]
fn words_report_fits_the_recommended_allowance() {
    use oxblade::engine::RECOMMENDED_WORK_LIMIT;
    let data = json!({
        "rows": (0..10_000).collect::<Vec<_>>(),
        "policy": format!("Please review policies {}", "section ".repeat(14_000)),
    });
    let template =
        "@foreach(row in rows)<tr><td>{{ row }}</td><td>{{ policy.words(3) }}</td></tr>@endforeach";
    let env = Environment::builder(MemoryLoader::new().view("page", template))
        .work_limit(RECOMMENDED_WORK_LIMIT)
        .build();
    let budget = RenderBudget::new(Limits::default()).with_work_limit(RECOMMENDED_WORK_LIMIT);
    let request = RequestContext::default().with_budget(budget.clone());
    let fields = data
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), Value::Json(value)))
        .collect();
    let output = env.render_layers("page", [fields], &request, None).unwrap();
    let expected: String = (0..10_000)
        .map(|row| format!("<tr><td>{row}</td><td>Please review policies...</td></tr>"))
        .collect();
    assert_eq!(output.len(), 558_890);
    assert_eq!(output, expected);
    let used = RECOMMENDED_WORK_LIMIT - budget.remaining_work();
    println!(
        "WP63-MEASURE 10,000 policy teasers: {} bytes, {used} work units",
        output.len()
    );
    assert!(used < RECOMMENDED_WORK_LIMIT / 100);
}

#[test]
fn prefix_helpers_meter_only_the_deciding_prefix_and_copies() {
    let source = json!({
        "policy": format!("Please review policies {}", "section ".repeat(14_000)),
        "wide": format!("東京 {}", "x".repeat(100_000)),
        "multi": format!("Tea\n{}", "x".repeat(100_000)),
        "single": "x".repeat(100_000),
        "bad64": format!("ZA==A{}", "A".repeat(100_000)),
        "bad_json": format!(r#""\q{}"#, "x".repeat(100_000)),
        "bad_token": format!("?{}", "x".repeat(100_000)),
        "marker": "x".repeat(100_000),
    });
    for (expression, expected) in [
        ("policy.words(3)", "Please review policies..."),
        ("str::words(policy, 1, '!')", "Please!"),
        ("wide.limit(3)", "東..."),
        ("policy.limit(9, '!', true)", "Please!"),
        ("multi.excerpt('Tea') == None", "true"),
        ("bad64.from_base64(true)", "false"),
        ("php::base64_decode(bad64, true)", "false"),
        ("php::json_decode(bad_json) == None", "true"),
        ("php::json_decode(bad_token) == None", "true"),
        ("single.excerpt('Tea', {radius: 1e30}) == None", "true"),
    ] {
        let env = Environment::builder(
            MemoryLoader::new().view("page", format!("{{{{ {expression} }}}}")),
        )
        .work_limit(128)
        .build();
        assert_eq!(
            env.render_json("page", &source).unwrap(),
            expected,
            "{expression}"
        );
    }
    for expression in ["policy.word_wrap(1, '')", "php::wordwrap(policy, 1, '')"] {
        let env = Environment::builder(
            MemoryLoader::new().view("page", format!("{{{{ {expression} }}}}")),
        )
        .work_limit(128)
        .build();
        let error = env.render_json("page", &source).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Render);
        assert!(error.message.contains("must not be empty"), "{error}");
    }
    for expression in [
        "policy.words(0).len()",
        "policy.words(3, marker).len()",
        "wide.limit(3, marker).len()",
    ] {
        let env = Environment::builder(
            MemoryLoader::new().view("page", format!("{{{{ {expression} }}}}")),
        )
        .work_limit(128)
        .build();
        work_error(expression, env.render_json("page", &source).unwrap_err());
    }
}

#[test]
fn forgetting_front_entries_is_metered_and_compacts_once() {
    let source =
        json!({"rows": (0..12_000).collect::<Vec<_>>(), "remove": (0..3000).collect::<Vec<_>>()});
    let loader = || {
        MemoryLoader::new()
            .view("one", "{{ arr::forget(rows, [0]).len() }}")
            .view(
                "bulk",
                "{{ arr::forget(rows, remove).first() }} / {{ arr::forget(rows, remove).len() }}",
            )
    };
    let small = Environment::builder(loader()).work_limit(30_000).build();
    work_error(
        "front removal moves the retained entries",
        small.render_json("one", &source).unwrap_err(),
    );
    let linear = Environment::builder(loader()).work_limit(160_000).build();
    assert_eq!(linear.render_json("bulk", &source).unwrap(), "3000 / 9000");
}

#[test]
fn native_replacement_and_strict_transliteration_keep_the_work_meter() {
    let source = json!({
        "text": "a".repeat(8192),
        "non_ascii": "é".repeat(8192),
        "replacement": "a".repeat(8192),
    });
    for (expression, limit, expected) in [
        ("text.replace('a', 'b').len()", 10_000, "8192"),
        ("text.replace('a', '').len()", 1000, "0"),
        ("text.replace('z', '').len()", 10_000, "8192"),
        ("text.transliterate_strict(|s| s).len()", 1000, "8192"),
        ("str::transliterate_strict(text, |s| s).len()", 1000, "8192"),
        (
            "str::transliterate_strict(non_ascii, |s| replacement).len()",
            40_000,
            "8192",
        ),
    ] {
        let loader = || MemoryLoader::new().view("page", format!("{{{{ {expression} }}}}"));
        let small = Environment::builder(loader()).work_limit(limit).build();
        work_error(expression, small.render_json("page", &source).unwrap_err());
        assert_eq!(
            Environment::builder(loader())
                .build()
                .render_json("page", &source)
                .unwrap(),
            expected,
            "{expression}"
        );
    }
}

#[test]
fn wrap_work_tracks_inserted_separator_bytes_not_unused_separator_length() {
    const CAP: usize = 32_000;
    for (expression, breaks) in [
        ("php::wordwrap('abcd', 1, separator, true).len()", 3),
        ("'abcd'.word_wrap(1, separator, true).len()", 3),
        ("str::word_wrap('東京大阪', 1, separator, true).len()", 3),
        ("php::wordwrap('abcd', 20, separator, true).len()", 0),
        ("str::word_wrap('東京大阪', 20, separator, true).len()", 0),
    ] {
        let env = Environment::builder(
            MemoryLoader::new().view("page", format!("{{{{ {expression} }}}}")),
        )
        .build();
        let spent = |size| {
            let input = json!("|".repeat(size));
            let fields = ValueMap::from([("separator".into(), Value::Json(&input))]);
            let budget = RenderBudget::new(Limits::default()).with_work_limit(CAP);
            let request = RequestContext::default().with_budget(budget.clone());
            env.render_layers("page", [fields], &request, None).unwrap();
            CAP - budget.remaining_work()
        };
        // Both separators exceed the input length, so only copies can account
        // for the difference. Keep the rendered length decimal width the same
        // to avoid counting the final displayed number as extra work.
        assert_eq!(spent(512) - spent(400), breaks * 112, "{expression}");
    }
}

#[test]
fn large_string_comparisons_use_pointer_eq_and_memcmp_with_exact_work_metering() {
    use std::time::{Duration, Instant};

    let mib = 1 << 20;
    let same = "a".repeat(mib);
    let distinct = "a".repeat(mib);
    let source = json!({
        "s": same,
        "t": distinct,
        "early_diff": format!("{}b{}", "a".repeat(5_000), "a".repeat(mib - 5_001)),
    });

    // (a) Default Limits (finite DEFAULT_WORK_LIMIT): issue #113's 100,000-iteration loop
    // comparing a 1 MiB string stops well under a second with LimitKind::Work.
    let template = "@for(i in 0..100000)@if(s == s)@endif\n@endfor";
    let default_env = Environment::builder(MemoryLoader::new().view("page", template)).build();
    let started = Instant::now();
    let default_err = default_env.render_json("page", &source).unwrap_err();
    let default_elapsed = started.elapsed();
    work_error("default work limit (#113)", default_err.clone());
    assert_eq!(default_err.limit_kind(), Some(LimitKind::Work));
    assert!(
        default_elapsed < Duration::from_millis(500),
        "default work limit (#113) took {default_elapsed:?}"
    );

    // Distinct-allocation 1 MiB string comparison loop also stops well under a second
    // under default Limits.
    let distinct_loop = "@for(i in 0..100000)@if(s == t)@endif\n@endfor";
    let default_distinct_env =
        Environment::builder(MemoryLoader::new().view("page", distinct_loop)).build();
    let started = Instant::now();
    let distinct_default_err = default_distinct_env
        .render_json("page", &source)
        .unwrap_err();
    let distinct_default_elapsed = started.elapsed();
    work_error(
        "default work limit distinct (#113)",
        distinct_default_err.clone(),
    );
    assert_eq!(distinct_default_err.limit_kind(), Some(LimitKind::Work));
    assert!(
        distinct_default_elapsed < Duration::from_millis(500),
        "default work limit distinct (#113) took {distinct_default_elapsed:?}"
    );

    // Explicit UNLIMITED_WORK_LIMIT: pointer-eq still makes 100,000 self-comparisons of a 1 MiB
    // string finish promptly instead of scanning 100 GiB byte-by-byte.
    let unlimited = Environment::builder(MemoryLoader::new().view("page", template))
        .work_limit(UNLIMITED_WORK_LIMIT)
        .build();
    let started = Instant::now();
    assert_eq!(unlimited.render_json("page", &source).unwrap(), "");
    let self_eq_elapsed = started.elapsed();
    assert!(
        self_eq_elapsed < Duration::from_secs(5),
        "100k self-comparisons of a 1 MiB string took {self_eq_elapsed:?}"
    );

    // (b) Explicit finite work limits (1 MiB, DEFAULT_WORK_LIMIT / RECOMMENDED_WORK_LIMIT):
    // pointer-eq still charges exact byte-weighted work and fails promptly with LimitKind::Work.
    assert_eq!(DEFAULT_WORK_LIMIT, RECOMMENDED_WORK_LIMIT);
    for (label, limit) in [
        ("1 MiB work limit", mib),
        ("recommended work limit", RECOMMENDED_WORK_LIMIT),
    ] {
        let limited = Environment::builder(MemoryLoader::new().view("page", template))
            .work_limit(limit)
            .build();
        let started = Instant::now();
        let error = limited.render_json("page", &source).unwrap_err();
        let elapsed = started.elapsed();
        work_error(label, error.clone());
        assert_eq!(error.limit_kind(), Some(LimitKind::Work), "{label}");
        assert!(
            elapsed < Duration::from_millis(500),
            "{label} took {elapsed:?}"
        );
    }

    // (c) Distinct-allocation 1 MiB strings compare at memcmp speed when unlimited and fail
    // promptly under a small or 1 MiB work limit, while preserving exact mismatch work accounting.
    let distinct_template = "@for(i in 0..200)@if(s == t)@endif\n@endfor";
    let unlimited_distinct =
        Environment::builder(MemoryLoader::new().view("page", distinct_template))
            .work_limit(UNLIMITED_WORK_LIMIT)
            .build();
    let started = Instant::now();
    assert_eq!(unlimited_distinct.render_json("page", &source).unwrap(), "");
    let distinct_elapsed = started.elapsed();
    assert!(
        distinct_elapsed < Duration::from_secs(1),
        "200 distinct 1 MiB comparisons took {distinct_elapsed:?}"
    );

    for (label, limit) in [("small work limit", 8_192), ("1 MiB work limit", mib)] {
        let limited_distinct =
            Environment::builder(MemoryLoader::new().view("page", distinct_template))
                .work_limit(limit)
                .build();
        let started = Instant::now();
        let error = limited_distinct.render_json("page", &source).unwrap_err();
        let elapsed = started.elapsed();
        work_error(label, error.clone());
        assert_eq!(error.limit_kind(), Some(LimitKind::Work), "{label}");
        assert!(
            elapsed < Duration::from_millis(500),
            "{label} took {elapsed:?}"
        );
    }

    // Exact mismatch accounting: mismatch at byte 5,000 charges 5,001 comparison work units
    // (succeeds at 6,000, fails at 4,500) rather than scanning or charging all 1 MiB.
    let mismatch_env = |limit| {
        Environment::builder(MemoryLoader::new().view("page", "{{ s == early_diff }}"))
            .work_limit(limit)
            .build()
    };
    assert_eq!(
        mismatch_env(6_000).render_json("page", &source).unwrap(),
        "false"
    );
    let mismatch_err = mismatch_env(4_500)
        .render_json("page", &source)
        .unwrap_err();
    work_error("mismatch at byte 5000", mismatch_err.clone());
    assert_eq!(mismatch_err.limit_kind(), Some(LimitKind::Work));

    // Exact byte-weighted charge for pointer-equal vs distinct-equal: both spend the exact same
    // work units for equal 1 MiB strings.
    let measure = |expr: &str| {
        let env =
            Environment::builder(MemoryLoader::new().view("page", format!("{{{{ {expr} }}}}")))
                .build();
        let budget = RenderBudget::new(Limits::default()).with_work_limit(2 * mib);
        let request = RequestContext::default().with_budget(budget.clone());
        let fields = source
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), Value::Json(v)))
            .collect();
        assert_eq!(
            env.render_layers("page", [fields], &request, None).unwrap(),
            "true"
        );
        2 * mib - budget.remaining_work()
    };
    assert_eq!(measure("s == s"), measure("s == t"));
    assert!(measure("s == s") >= mib);
}

#[derive(Debug)]
struct DeepEntries {
    depth: usize,
    deep_key: bool,
}

impl DeepEntries {
    fn nested_list<'a>(depth: usize) -> Value<'a> {
        let mut value = Value::Int(1);
        for _ in 0..depth {
            value = Value::List(vec![value]);
        }
        value
    }
}

impl<'a> oxblade::value::Object<'a> for DeepEntries {
    fn type_name(&self) -> &'static str {
        "DeepEntries"
    }

    fn entries(&self, _limit: usize) -> oxblade::error::Result<Vec<(Value<'a>, Value<'a>)>> {
        let deep = Self::nested_list(self.depth);
        if self.deep_key {
            Ok(vec![(deep, Value::string("ok"))])
        } else {
            Ok(vec![(Value::string("ok"), deep)])
        }
    }
}

#[test]
fn keyed_tuple_loop_binding_and_borrowed_row_output_enforce_owned_depth_when_unlimited() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("tuple_loop", "@foreach((k, v) in items){{ k }}@endforeach")
            .view(
                "borrowed_rows",
                "@foreach(item in user){{ item }}@endforeach",
            ),
    )
    .work_limit(UNLIMITED_WORK_LIMIT)
    .build();

    // Unlimited budget: keyed tuple loop_binding must still reject owned values deeper than 128.
    for (label, deep_key) in [("deep value", false), ("deep key", true)] {
        let data = ValueMap::from([(
            "items".into(),
            Value::object(DeepEntries {
                depth: 130,
                deep_key,
            }),
        )]);
        let err = env.render("tuple_loop", data).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit, "{label}: {err}");
        assert_eq!(
            err.limit_kind(),
            Some(LimitKind::NestingDepth),
            "{label}: {err}"
        );
        assert!(
            err.message
                .starts_with("owned render data depth limit exceeded"),
            "{label}: {err}"
        );
    }

    // Unlimited budget: borrowed row_output on injected Value::List must still reject depth > 128.
    let request = RequestContext::default().with_user(DeepEntries::nested_list(130));
    let err = env
        .render_layers("borrowed_rows", [ValueMap::new()], &request, None)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "borrowed_rows: {err}");
    assert_eq!(
        err.limit_kind(),
        Some(LimitKind::NestingDepth),
        "borrowed_rows: {err}"
    );
    assert!(
        err.message
            .starts_with("owned render data depth limit exceeded"),
        "borrowed_rows: {err}"
    );
}

#[test]
fn text_work_compare_small_remaining_budget_on_1mib_strings() {
    use std::time::{Duration, Instant};

    let mib = 1 << 20;
    let a = "a".repeat(mib);
    let b = format!("{}b{}", "a".repeat(4096), "a".repeat(mib - 4097));
    let source = json!({ "a": a, "b": b });

    for expr in ["a == b", "a < b"] {
        let env =
            Environment::builder(MemoryLoader::new().view("page", format!("{{{{ {expr} }}}}")))
                .build();
        // Measure overhead of evaluating `a` and `b` before string comparison by using a short mismatch.
        let short_source = json!({ "a": "x", "b": "y" });
        let probe = RenderBudget::new(Limits::default()).with_work_limit(1000);
        let probe_req = RequestContext::default().with_budget(probe.clone());
        let short_fields = short_source
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), Value::Json(v)))
            .collect();
        env.render_layers("page", [short_fields], &probe_req, None)
            .unwrap();
        // Subtract the 1-byte comparison charge and echo/display overhead so the remaining
        // budget entering `text_work::compare` is tiny (0 or 10).
        let setup_work = 1000 - probe.remaining_work();

        for extra in [0usize, 10] {
            let cap = setup_work.saturating_sub(5) + extra;
            let budget = RenderBudget::new(Limits::default()).with_work_limit(cap);
            let request = RequestContext::default().with_budget(budget.clone());
            let fields = source
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), Value::Json(v)))
                .collect();
            let started = Instant::now();
            let err = env
                .render_layers("page", [fields], &request, None)
                .unwrap_err();
            let elapsed = started.elapsed();
            work_error(&format!("{expr} extra={extra}"), err.clone());
            assert_eq!(err.limit_kind(), Some(LimitKind::Work));
            assert!(
                elapsed < Duration::from_millis(200),
                "{expr} extra={extra} took {elapsed:?}"
            );
        }
    }
}

#[test]
fn optimized_collection_and_loop_paths_enforce_finite_work_limits() {
    let rows_json: Vec<serde_json::Value> = (0..64)
        .map(|i| {
            json!({
                "id": i,
                "group": format!("g{}", i % 4),
                "sub": format!("s{}", i % 2),
                "name": format!("item_{i:02}"),
                "score": (64 - i) as f64,
                "active": i % 2 == 0,
            })
        })
        .collect();
    let json_source = json!({
        "rows": rows_json,
        "nums": (0..64).rev().collect::<Vec<i64>>(),
        "pairs": (0..64).map(|i| json!([format!("g{}", i % 4), 64 - i])).collect::<Vec<_>>(),
    });

    let owned_rows = Value::List(
        (0..64)
            .map(|i| {
                Value::Map(ValueMap::from([
                    ("id".into(), Value::Int(i)),
                    ("group".into(), Value::string(format!("g{}", i % 4))),
                    ("sub".into(), Value::string(format!("s{}", i % 2))),
                    ("name".into(), Value::string(format!("item_{i:02}"))),
                    ("score".into(), Value::Float((64 - i) as f64)),
                    ("active".into(), Value::Bool(i % 2 == 0)),
                ]))
            })
            .collect(),
    );
    let owned_nums = Value::List((0..64).rev().map(Value::Int).collect());
    let owned_pairs = Value::List(
        (0..64)
            .map(|i| {
                Value::List(vec![
                    Value::string(format!("g{}", i % 4)),
                    Value::Int(64 - i),
                ])
            })
            .collect(),
    );

    let cases = [
        ("filter_list no closure", "{{ rows.filter().len() }}", 50),
        (
            "filter_list closure",
            "{{ rows.filter(|r| r.active).len() }}",
            120,
        ),
        ("where_list bool", "{{ rows.where('active').len() }}", 120),
        (
            "where_list compare",
            "{{ rows.where('id', '>', 10).len() }}",
            120,
        ),
        ("sort_list ints", "{{ nums.sort().len() }}", 120),
        (
            "sort_list SimpleField int",
            "{{ rows.sort_by('id').len() }}",
            120,
        ),
        (
            "sort_list SimpleField float",
            "{{ rows.sort_by('score').len() }}",
            120,
        ),
        (
            "sort_list SimpleField str",
            "{{ rows.sort_by('name').len() }}",
            120,
        ),
        (
            "sort_list multi selector",
            "{{ rows.sort_by(['group', 'id']).len() }}",
            120,
        ),
        (
            "sort_list closure",
            "{{ rows.sort_by(|r| r.id).len() }}",
            120,
        ),
        (
            "sort_list SimpleField list fallback",
            "{{ pairs.sort_by('1').len() }}",
            120,
        ),
        (
            "group_by_list SimpleField",
            "{{ rows.group_by('group').len() }}",
            120,
        ),
        (
            "group_by_list multi path",
            "{{ rows.group_by(['group', 'sub']).len() }}",
            120,
        ),
        (
            "group_by_list closure",
            "{{ rows.group_by(|r| r.group).len() }}",
            120,
        ),
        (
            "group_by_list identity",
            "{{ nums.group_by(None).len() }}",
            120,
        ),
        (
            "group_by_list SimpleField list fallback",
            "{{ pairs.group_by('0').len() }}",
            120,
        ),
        (
            "take_entries owned list",
            "@foreach((k, v) in rows.filter()){{ k }}@endforeach",
            150,
        ),
        (
            "take_entries owned map",
            "@foreach((k, v) in rows.group_by('group')){{ k }}@endforeach",
            150,
        ),
        (
            "borrowed row_output",
            "@foreach(row in rows){{ row.name }}@endforeach",
            150,
        ),
    ];

    for (label, template, small_limit) in cases {
        let loader = || MemoryLoader::new().view("page", template);
        let limited = Environment::builder(loader())
            .work_limit(small_limit)
            .build();
        let unlimited = Environment::builder(loader())
            .work_limit(UNLIMITED_WORK_LIMIT)
            .build();

        // JSON array receiver.
        let json_err = limited.render_json("page", &json_source).unwrap_err();
        work_error(&format!("json {label}"), json_err.clone());
        assert_eq!(json_err.limit_kind(), Some(LimitKind::Work), "json {label}");
        let json_ok = unlimited.render_json("page", &json_source).unwrap();

        // Owned Value::List receiver.
        let make_owned = || {
            ValueMap::from([
                ("rows".into(), owned_rows.clone()),
                ("nums".into(), owned_nums.clone()),
                ("pairs".into(), owned_pairs.clone()),
            ])
        };
        let owned_err = limited.render("page", make_owned()).unwrap_err();
        work_error(&format!("owned {label}"), owned_err.clone());
        assert_eq!(
            owned_err.limit_kind(),
            Some(LimitKind::Work),
            "owned {label}"
        );
        let owned_ok = unlimited.render("page", make_owned()).unwrap();
        assert_eq!(owned_ok, json_ok, "parity for {label}");
    }
}
