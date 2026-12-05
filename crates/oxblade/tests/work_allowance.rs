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
        work_error(name, env.render("page", data).unwrap_err());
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
