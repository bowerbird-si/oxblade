#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, RenderBudget, RequestContext, SharedBudget},
    error::{Error, ErrorKind},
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
        "affixes": vec!["a".repeat(511) + "z"; 12],
        "growth": "x".repeat(256),
        "small": "a".repeat(16),
        "translation": ":x ".repeat(512),
        "replacements": { "x": "x".repeat(2048) },
        "replacements_list": vec!["x".repeat(256); 16],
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

fn nested(request: &RequestContext<'_>, expected_remaining: usize) -> oxblade::error::Result<()> {
    let effective = request.budget.as_ref().unwrap();
    assert_eq!(effective.remaining_work(), expected_remaining);
    let same_end = effective.with_work_limit(expected_remaining);
    let attempted_widening = same_end.with_work_limit(usize::MAX);
    assert_eq!(attempted_widening.remaining_work(), expected_remaining);
    let request = RequestContext {
        budget: Some(attempted_widening),
        ..request.clone()
    };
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
        for (limit, expected) in [(3, 2), (1, 0)] {
            let env = Environment::builder(MemoryLoader::new().view("page", template))
                .work_limit(limit)
                .directive_fn("child", move |_, _, cx| nested(cx.request(), expected))
                .unwrap()
                .block_directive_fn("descend", "enddescend", move |_, _, _, cx| {
                    nested(cx.request(), expected)
                })
                .unwrap()
                .block_directive_fn_lazy("later", "endlater", move |_, _, _, cx| {
                    nested(cx.request(), expected)
                })
                .unwrap()
                .component_prefix("nested", move |_, _, cx, _| {
                    nested(cx.request(), expected)?;
                    Ok(PrefixComponentRender::Direct)
                })
                .build();
            work_error(name, env.render("page", ValueMap::new()).unwrap_err());

            let root = RenderBudget::new(Limits::default()).with_work_limit(limit + 10);
            let request = RequestContext {
                budget: Some(root.clone()),
                ..Default::default()
            };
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
        let request = RequestContext {
            budget: Some(RenderBudget::from_shared(shared)),
            ..Default::default()
        };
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
    .build();
    let output = env.render_json("page", &source).unwrap();
    assert_eq!(output.len(), 81_920);
    assert_eq!(output, "16384".repeat(16_384));

    let request = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_work_limit(30)),
        ..Default::default()
    };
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
    let request = RequestContext {
        user: Some(Value::Map(ValueMap::from_iter([
            ("name".into(), Value::string("Tea")),
            ("details".into(), owned),
        ]))),
        ..Default::default()
    };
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
    let request = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_work_limit(1)),
        ..Default::default()
    };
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
