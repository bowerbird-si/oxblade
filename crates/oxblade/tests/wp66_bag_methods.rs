#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use oxblade::{
    ast::Template,
    attributes::{AttributeBag, AttributeValue, Attributes},
    check::{Checker, ComponentDefinition, DiagnosticKind, Resolver, Scope, Signature},
    engine::{Environment, Limits, RenderBudget, RequestContext},
    error::{Error, ErrorKind},
    extend::AttributeBagMethod,
    loader::{MemoryLoader, Source},
    shape::{Html, TypeDesc, TypeRegistry},
    span::SourceMap,
    value::{Object, Value, ValueMap},
};

fn str_sig(params: Vec<TypeDesc>, returns: TypeDesc) -> Signature {
    Signature::new(params, returns)
}

#[derive(Debug)]
struct FakeBag;

impl Object<'_> for FakeBag {
    fn type_name(&self) -> &'static str {
        "attribute bag"
    }
}

#[derive(Debug)]
struct WireDirective {
    name: String,
    value: String,
    html: Html,
}

impl<'a> Object<'a> for WireDirective {
    fn type_name(&self) -> &'static str {
        "WireDirective"
    }

    fn display(&self) -> oxblade::error::Result<String> {
        Ok(self.html.as_str().to_owned())
    }

    fn is_trusted_html(&self) -> bool {
        true
    }

    fn method(
        &self,
        name: &str,
        args: Vec<oxblade::value::Arg<'a, '_>>,
    ) -> Option<oxblade::error::Result<Value<'a>>> {
        if !args.is_empty() {
            return None;
        }
        match name {
            "name" => Some(Ok(Value::string(self.name.clone()))),
            "value" => Some(Ok(Value::string(self.value.clone()))),
            "to_html" => Some(Ok(Value::html(self.html.as_str().to_owned()))),
            _ => None,
        }
    }
}

fn wire_method() -> AttributeBagMethod {
    AttributeBagMethod::new(
        "wire",
        Signature::new(vec![TypeDesc::String], TypeDesc::Ref("WireDirective")),
        |bag, args, ctx| {
            let directive = args[0].as_str().ok_or_else(|| {
                Error::new(
                    ErrorKind::Render,
                    "wire directive name must be a string",
                    None,
                )
            })?;
            let prefix = format!("wire:{directive}");
            let matched = bag
                .all()
                .iter()
                .find(|(key, _)| *key == &prefix || key.starts_with(&format!("{prefix}.")));
            let Some((key, value)) = matched else {
                return Ok(Value::Null);
            };
            let html = ctx.render_entry(key, value)?;
            let raw_value = match value {
                AttributeValue::Text(s) | AttributeValue::Html(s) => s.clone(),
                AttributeValue::Bool(true) => String::new(),
                _ => String::new(),
            };
            Ok(Value::object(WireDirective {
                name: key.clone(),
                value: raw_value,
                html,
            }))
        },
    )
}

#[test]
fn registration_rejects_invalid_reserved_and_duplicate_names_without_mutating() {
    let noop = |name: &str| {
        AttributeBagMethod::new(name, str_sig(vec![], TypeDesc::Null), |_, _, _| {
            Ok(Value::Null)
        })
    };

    for invalid in [
        "",
        " ",
        "1abc",
        "a-b",
        "a::b",
        "@wire",
        "wire model",
        "r#wire",
    ] {
        let err = Environment::builder(MemoryLoader::new())
            .attribute_bag_method(noop(invalid))
            .err()
            .unwrap_or_else(|| panic!("expected invalid name `{invalid}` to be rejected"));
        assert_eq!(err.kind, ErrorKind::Compile);
    }

    for reserved in [
        "class",
        "style",
        "merge",
        "only",
        "except",
        "only_props",
        "except_props",
        "where_starts_with",
        "where_doesnt_start_with",
        "that_start_with",
        "has",
        "has_any",
        "missing",
        "get",
        "first",
        "offset_exists",
        "offset_get",
        "set_attributes",
        "offset_set",
        "offset_unset",
        "prepends",
        "is_empty",
        "is_not_empty",
        "to_html",
        "get_attributes",
        "all",
        "to_array",
        "json_serialize",
        "get_iterator",
        "when",
        "unless",
        "filter",
        "parse",
        "is_some",
        "is_none",
        "to_string",
        "unwrap_or",
    ] {
        // Reserved independent of arity (0, 1, or variadic).
        let method = AttributeBagMethod::new(
            reserved,
            Signature {
                parameters: vec![TypeDesc::String, TypeDesc::Int],
                variadic: Some(TypeDesc::Any),
                returns: TypeDesc::Any,
            },
            |_, _, _| Ok(Value::Null),
        );
        let err = Environment::builder(MemoryLoader::new())
            .attribute_bag_method(method)
            .err()
            .unwrap_or_else(|| panic!("expected reserved name `{reserved}` to be rejected"));
        assert_eq!(err.kind, ErrorKind::Compile);
    }

    // Duplicate registration fails before mutating.
    let err = Environment::builder(MemoryLoader::new())
        .attribute_bag_method(noop("wire"))
        .unwrap()
        .attribute_bag_method(noop("wire"))
        .err()
        .expect("duplicate registration must fail");
    assert_eq!(err.kind, ErrorKind::Compile);
}

#[test]
fn dispatches_on_component_slot_chained_and_injected_bags_and_forwards_across_builders() {
    let loader = MemoryLoader::new()
        .view(
            "components.input",
            r#"<input {{ attributes.wire('model') }} data-name="{{ attributes.wire('model').name() }}" data-val="{{ attributes.wire('model').value() }}" data-filtered="{{ attributes.where_starts_with('wire:').wire('model').name() }}" data-merged="{{ attributes.merge({ class: 'x' }).wire('model').name() }}" data-slot="{{ slot.attributes.wire('click').value() }}">"#,
        )
        .view(
            "page",
            r#"<x-input wire:model.live="title" id="t"><x-slot:slot wire:click="save">go</x-slot:slot></x-input>"#,
        );

    // Register via a separate reusable builder and copy with with_registrations_from.
    let shared_regs = Environment::builder(MemoryLoader::new())
        .attribute_bag_method(wire_method())
        .unwrap();
    let env = Environment::builder(loader)
        .with_registrations_from(&shared_regs)
        .build();

    let rendered = env.render("page", ValueMap::new()).unwrap();
    assert_eq!(
        rendered,
        r#"<input wire:model.live="title" data-name="wire:model.live" data-val="title" data-filtered="wire:model.live" data-merged="wire:model.live" data-slot="save">"#
    );

    // Top-level injected AttributeBag in render data also dispatches registered methods.
    let mut attrs = Attributes::new();
    attrs.insert("wire:model".into(), AttributeValue::Text("email".into()));
    let mut data = ValueMap::new();
    data.insert("bag".into(), Value::object(AttributeBag::new(attrs)));
    let direct = env.render_str("{{ bag.wire('model') }}", data).unwrap();
    assert_eq!(direct, r#"wire:model="email""#);
}

#[test]
fn non_bags_cross_env_isolation_and_direct_object_method_never_leak_extensions() {
    let calls_a = Arc::new(AtomicUsize::new(0));
    let calls_b = Arc::new(AtomicUsize::new(0));
    let ca = Arc::clone(&calls_a);
    let cb = Arc::clone(&calls_b);

    let env_a = Environment::builder(MemoryLoader::new())
        .attribute_bag_method(AttributeBagMethod::new(
            "tag",
            str_sig(vec![], TypeDesc::String),
            move |_, _, _| {
                ca.fetch_add(1, Ordering::SeqCst);
                Ok(Value::string("from-A"))
            },
        ))
        .unwrap()
        .build();
    let env_b = Environment::builder(MemoryLoader::new())
        .attribute_bag_method(AttributeBagMethod::new(
            "tag",
            str_sig(vec![], TypeDesc::String),
            move |_, _, _| {
                cb.fetch_add(1, Ordering::SeqCst);
                Ok(Value::string("from-B"))
            },
        ))
        .unwrap()
        .build();
    let env_plain = Environment::builder(MemoryLoader::new()).build();

    // Non-bags (maps, strings, fake Object claiming type_name() == "attribute bag") never invoke.
    let mut data = ValueMap::new();
    data.insert("fake".into(), Value::object(FakeBag));
    data.insert("map".into(), Value::Map(ValueMap::new()));
    assert!(env_a.render_str("{{ fake.tag() }}", data.clone()).is_err());
    assert!(env_a.render_str("{{ map.tag() }}", data).is_err());
    assert_eq!(calls_a.load(Ordering::SeqCst), 0);

    // Pass a live component Bag produced inside env_a (carrying env_a's wide BagLimits)
    // directly into env_b (B's handler + B's tight budget) and env_plain (no registration).
    let cb_render = Arc::clone(&calls_b);
    let env_b_render = Arc::new(
        Environment::builder(
            MemoryLoader::new()
                .view("tag", "{{ bag.tag() }}")
                .view("render_it", "{{ bag.render_it() }}"),
        )
        .attribute_bag_method(AttributeBagMethod::new(
            "tag",
            str_sig(vec![], TypeDesc::String),
            move |_, _, _| {
                cb_render.fetch_add(1, Ordering::SeqCst);
                Ok(Value::string("from-B"))
            },
        ))
        .unwrap()
        .attribute_bag_method(AttributeBagMethod::new(
            "render_it",
            str_sig(vec![], TypeDesc::Html),
            |bag, _, ctx| {
                let (k, v) = bag.all().first().unwrap();
                ctx.render_entry(k, v)
                    .map(|h| Value::html(h.as_str().to_owned()))
            },
        ))
        .unwrap()
        .build(),
    );
    let env_plain_arc = Arc::new(env_plain);
    let env_b_for_helper = Arc::clone(&env_b_render);
    let env_plain_for_helper = Arc::clone(&env_plain_arc);
    let ca_bridge = Arc::clone(&calls_a);
    let env_bridge = Environment::builder(MemoryLoader::new().view(
        "components.box",
        "{{ attributes.tag() }}|{{ forward_to_b(attributes) }}",
    ))
    .attribute_bag_method(AttributeBagMethod::new(
        "tag",
        str_sig(vec![], TypeDesc::String),
        move |_, _, _| {
            ca_bridge.fetch_add(1, Ordering::SeqCst);
            Ok(Value::string("from-A"))
        },
    ))
    .unwrap()
    .helper(
        "forward_to_b",
        Arc::new(move |args| {
            let mut forwarded = ValueMap::new();
            forwarded.insert("bag".into(), args[0].clone());
            let from_b = env_b_for_helper.render("tag", forwarded.clone())?;
            // Env B enforces B's active budget (not env_a's wide BagLimits on the live Bag).
            let tight_b = RequestContext {
                budget: Some(RenderBudget::new(Limits {
                    output: 2,
                    ..Limits::default()
                })),
                ..RequestContext::default()
            };
            let limit_err = env_b_for_helper
                .render_layers("render_it", [forwarded.clone()], &tight_b, None)
                .unwrap_err();
            assert_eq!(
                limit_err.kind,
                ErrorKind::Limit,
                "env B must enforce B's active budget on a bag from env A: {limit_err}"
            );
            // Env without the registration reports ordinary unknown-method error.
            let plain_err = env_plain_for_helper
                .render_str("{{ bag.tag() }}", forwarded)
                .unwrap_err();
            assert!(
                plain_err
                    .to_string()
                    .contains("invalid attribute bag method `tag`"),
                "unexpected plain-env error: {plain_err}"
            );
            Ok(Value::string(from_b))
        }),
    )
    .build();

    assert_eq!(
        env_bridge
            .render_str(r#"<x-box id="x" />"#, ValueMap::new())
            .unwrap(),
        "from-A|from-B"
    );
    assert_eq!(calls_a.load(Ordering::SeqCst), 1);
    assert_eq!(calls_b.load(Ordering::SeqCst), 1);

    // Direct Object::method outside evaluation never dispatches extensions.
    let bag = AttributeBag::new(Attributes::from([(
        "id".into(),
        AttributeValue::Text("x".into()),
    )]));
    let obj_err = bag.method("tag", vec![]).unwrap().unwrap_err();
    assert!(
        obj_err
            .to_string()
            .contains("invalid attribute bag method `tag`")
    );
    let _ = env_b;
}

#[test]
fn work_accounting_probe_dispatch_and_render_entry_bounds() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);

    let env = Environment::builder(
        MemoryLoader::new()
            .view("has_k", "{{ bag.has('k') }}")
            .view("missing_ext", "{{ bag.missing_ext() }}")
            .view("custom", "{{ bag.long_custom_name() }}")
            .view("absent_same_len", "{{ bag.absent_same_len0() }}"),
    )
    .attribute_bag_method(AttributeBagMethod::new(
        "long_custom_name",
        str_sig(vec![], TypeDesc::Html),
        move |bag, _, ctx| {
            count.fetch_add(1, Ordering::SeqCst);
            let (_, val) = bag.all().first().unwrap();
            ctx.render_entry("data-out", val)
                .map(|h| Value::html(h.as_str().to_owned()))
        },
    ))
    .unwrap()
    .build();
    let empty_env = Environment::builder(
        MemoryLoader::new()
            .view("has_k", "{{ bag.has('k') }}")
            .view("missing_ext", "{{ bag.missing_ext() }}")
            .view("custom", "{{ bag.long_custom_name() }}")
            .view("absent_same_len", "{{ bag.absent_same_len0() }}"),
    )
    .build();

    let bag = AttributeBag::new(Attributes::from([(
        "k".into(),
        AttributeValue::Text("v".into()),
    )]));
    let mut data = ValueMap::new();
    data.insert("bag".into(), Value::object(bag));

    fn render_req<'a>(
        e: &Environment<MemoryLoader>,
        name: &str,
        d: ValueMap<'a>,
        req: &RequestContext<'a>,
    ) -> oxblade::error::Result<String> {
        e.render_layers(name, [d], req, None)
    }

    // Native method does not probe extension registry: identical work with or without extensions.
    let budget_ext = RenderBudget::new(Limits::default()).with_work_limit(10_000);
    let budget_empty = RenderBudget::new(Limits::default()).with_work_limit(10_000);
    render_req(
        &env,
        "has_k",
        data.clone(),
        &RequestContext {
            budget: Some(budget_ext.clone()),
            ..RequestContext::default()
        },
    )
    .unwrap();
    render_req(
        &empty_env,
        "has_k",
        data.clone(),
        &RequestContext {
            budget: Some(budget_empty.clone()),
            ..RequestContext::default()
        },
    )
    .unwrap();
    assert_eq!(
        budget_ext.remaining_work(),
        budget_empty.remaining_work(),
        "native bag methods must not probe the extension registry"
    );

    // Measure work for an unknown method on empty vs nonempty registry:
    // nonempty debits 1 + name.len() before lookup (even on miss).
    let b_empty_miss = RenderBudget::new(Limits::default()).with_work_limit(10_000);
    let b_ext_miss = RenderBudget::new(Limits::default()).with_work_limit(10_000);
    let _ = render_req(
        &empty_env,
        "missing_ext",
        data.clone(),
        &RequestContext {
            budget: Some(b_empty_miss.clone()),
            ..RequestContext::default()
        },
    );
    let _ = render_req(
        &env,
        "missing_ext",
        data.clone(),
        &RequestContext {
            budget: Some(b_ext_miss.clone()),
            ..RequestContext::default()
        },
    );
    assert_eq!(
        b_empty_miss.remaining_work() - b_ext_miss.remaining_work(),
        1 + "missing_ext".len(),
        "nonempty registry miss must debit exactly 1 + name.len()"
    );

    // Measure exact work needed to reach lookup; starve the probe by 1 -> limit error, 0 calls!
    let b_base = RenderBudget::new(Limits::default()).with_work_limit(10_000);
    let _ = render_req(
        &empty_env,
        "custom",
        data.clone(),
        &RequestContext {
            budget: Some(b_base.clone()),
            ..RequestContext::default()
        },
    );
    let pre_probe_work = 10_000 - b_base.remaining_work();

    // Exact budget for pre_probe + probe (1 + 16) - 1 -> fails at probe (never unknown-method, never calls handler).
    let b_starve_probe = RenderBudget::new(Limits::default())
        .with_work_limit(pre_probe_work + "long_custom_name".len());
    let err = render_req(
        &env,
        "custom",
        data.clone(),
        &RequestContext {
            budget: Some(b_starve_probe),
            ..RequestContext::default()
        },
    )
    .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::Limit,
        "expected limit error on probe: {err}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Same-length absent method also fails at probe with ErrorKind::Limit (never unknown-method).
    let b_starve_miss = RenderBudget::new(Limits::default())
        .with_work_limit(pre_probe_work + "absent_same_len0".len());
    let err = render_req(
        &env,
        "absent_same_len",
        data.clone(),
        &RequestContext {
            budget: Some(b_starve_miss),
            ..RequestContext::default()
        },
    )
    .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::Limit,
        "expected limit error on absent-method probe: {err}"
    );

    // Exact budget for pre_probe + probe (1 + 16) -> fails at dispatch (+1) before callback!
    let b_starve_dispatch = RenderBudget::new(Limits::default())
        .with_work_limit(pre_probe_work + 1 + "long_custom_name".len());
    let err = render_req(
        &env,
        "custom",
        data.clone(),
        &RequestContext {
            budget: Some(b_starve_dispatch),
            ..RequestContext::default()
        },
    )
    .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::Limit,
        "expected limit error on dispatch: {err}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Output limit enforced in render_entry.
    let tight_output = RenderBudget::new(Limits {
        output: 4,
        ..Limits::default()
    });
    let err = render_req(
        &env,
        "custom",
        data,
        &RequestContext {
            budget: Some(tight_output),
            ..RequestContext::default()
        },
    )
    .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::Limit,
        "expected output limit in render_entry: {err}"
    );
}

#[test]
fn runtime_validates_args_trust_semantics_and_render_entry_edge_cases() {
    let env = Environment::builder(MemoryLoader::new())
        .attribute_bag_method(AttributeBagMethod::new(
            "plain_str",
            Signature::new(
                vec![TypeDesc::String, TypeDesc::Option(Box::new(TypeDesc::Int))],
                TypeDesc::String,
            ),
            |_, args, _| {
                Ok(Value::string(format!(
                    "<b>{}</b>",
                    args[0].as_str().unwrap_or("")
                )))
            },
        ))
        .unwrap()
        .attribute_bag_method(AttributeBagMethod::new(
            "variadic_count",
            Signature {
                parameters: vec![TypeDesc::String],
                variadic: Some(TypeDesc::Any),
                returns: TypeDesc::Int,
            },
            |_, args, _| Ok(Value::Int(args.len() as i64)),
        ))
        .unwrap()
        .attribute_bag_method(AttributeBagMethod::new(
            "render_cases",
            str_sig(vec![TypeDesc::String], TypeDesc::Html),
            |_, args, ctx| {
                let case = args[0].as_str().unwrap();
                let html = match case {
                    "bool_true" => ctx.render_entry("disabled", &AttributeValue::Bool(true))?,
                    "x_data" => ctx.render_entry("x-data", &AttributeValue::Bool(true))?,
                    "wire_bool" => {
                        ctx.render_entry("wire:navigate", &AttributeValue::Bool(true))?
                    }
                    "bool_false" => ctx.render_entry("disabled", &AttributeValue::Bool(false))?,
                    "null" => ctx.render_entry("id", &AttributeValue::Null)?,
                    "quoted" => {
                        ctx.render_entry("data-q", &AttributeValue::Text(r#"a "b""#.into()))?
                    }
                    "bad_name" => {
                        ctx.render_entry("bad name", &AttributeValue::Text("x".into()))?
                    }
                    "array" => {
                        let mut big = Attributes::new();
                        for i in 0..200 {
                            big.insert(format!("k{i}"), AttributeValue::Integer(i));
                        }
                        ctx.render_entry("data-a", &AttributeValue::Array(big))?
                    }
                    "prepended_true" => ctx.render_entry(
                        "wire:navigate",
                        &AttributeValue::Prepended(Box::new(AttributeValue::Bool(true))),
                    )?,
                    "prepended_false" => ctx.render_entry(
                        "disabled",
                        &AttributeValue::Prepended(Box::new(AttributeValue::Bool(false))),
                    )?,
                    "prepended_null" => ctx.render_entry(
                        "id",
                        &AttributeValue::Prepended(Box::new(AttributeValue::Null)),
                    )?,
                    "prepended_text" => ctx.render_entry(
                        "data-p",
                        &AttributeValue::Prepended(Box::new(AttributeValue::Text("hi".into()))),
                    )?,
                    "escapable_true" => ctx.render_entry(
                        "data-e",
                        &AttributeValue::Escapable {
                            text: "  a&b\"'c  ".into(),
                            escape: true,
                        },
                    )?,
                    "escapable_padded" => ctx.render_entry(
                        "data-e",
                        &AttributeValue::Escapable {
                            text: format!("{}x\"y{}", " ".repeat(4096), " ".repeat(4096)),
                            escape: true,
                        },
                    )?,
                    "deep_prepended" => {
                        let mut v = AttributeValue::Text("leaf".into());
                        for _ in 0..200 {
                            v = AttributeValue::Prepended(Box::new(v));
                        }
                        ctx.render_entry("data-p", &v)?
                    }
                    _ => unreachable!(),
                };
                Ok(Value::html(html.as_str().to_owned()))
            },
        ))
        .unwrap()
        .build();

    let mut data = ValueMap::new();
    data.insert("bag".into(), Value::object(AttributeBag::default()));

    // Returned Value::Str obeys normal trust semantics: escaped in {{ }} and rejected in {!! !!}.
    assert_eq!(
        env.render_str("{{ bag.plain_str('x') }}", data.clone())
            .unwrap(),
        "&lt;b&gt;x&lt;/b&gt;"
    );
    assert_eq!(
        env.render_str("{{ bag.plain_str('x', 1) }}", data.clone())
            .unwrap(),
        "&lt;b&gt;x&lt;/b&gt;"
    );
    assert!(
        env.render_str("{!! bag.plain_str('x') !!}", data.clone())
            .is_err()
    );

    // Runtime rejects type args, named labels, closures, and bad arity.
    assert!(
        env.render_str("{{ bag.plain_str::<i64>('x') }}", data.clone())
            .is_err()
    );
    assert!(
        env.render_str("{{ bag.plain_str(name: 'x') }}", data.clone())
            .is_err()
    );
    assert!(
        env.render_str("{{ bag.plain_str(|x| x) }}", data.clone())
            .is_err()
    );
    assert!(
        env.render_str("{{ bag.plain_str() }}", data.clone())
            .is_err()
    );
    assert!(
        env.render_str("{{ bag.plain_str('a', 1, 2) }}", data.clone())
            .is_err()
    );

    // Variadic arity accepts 1 or more args, rejects 0.
    assert!(
        env.render_str("{{ bag.variadic_count() }}", data.clone())
            .is_err()
    );
    assert_eq!(
        env.render_str("{{ bag.variadic_count('a') }}", data.clone())
            .unwrap(),
        "1"
    );
    assert_eq!(
        env.render_str("{{ bag.variadic_count('a', 1, 2) }}", data.clone())
            .unwrap(),
        "3"
    );

    // render_entry edge cases match AttributeBag::to_html.
    assert_eq!(
        env.render_str("{{ bag.render_cases('bool_true') }}", data.clone())
            .unwrap(),
        r#"disabled="disabled""#
    );
    assert_eq!(
        env.render_str("{{ bag.render_cases('x_data') }}", data.clone())
            .unwrap(),
        r#"x-data="""#
    );
    assert_eq!(
        env.render_str("{{ bag.render_cases('wire_bool') }}", data.clone())
            .unwrap(),
        r#"wire:navigate="""#
    );
    assert_eq!(
        env.render_str("{{ bag.render_cases('bool_false') }}", data.clone())
            .unwrap(),
        ""
    );
    assert_eq!(
        env.render_str("{{ bag.render_cases('null') }}", data.clone())
            .unwrap(),
        ""
    );
    assert_eq!(
        env.render_str("{{ bag.render_cases('quoted') }}", data.clone())
            .unwrap(),
        r#"data-q="a &quot;b&quot;""#
    );
    // Prepended and Escapable parity with AttributeBag::to_html.
    for (case, key, attr) in [
        (
            "prepended_true",
            "wire:navigate",
            AttributeValue::Prepended(Box::new(AttributeValue::Bool(true))),
        ),
        (
            "prepended_false",
            "disabled",
            AttributeValue::Prepended(Box::new(AttributeValue::Bool(false))),
        ),
        (
            "prepended_null",
            "id",
            AttributeValue::Prepended(Box::new(AttributeValue::Null)),
        ),
        (
            "prepended_text",
            "data-p",
            AttributeValue::Prepended(Box::new(AttributeValue::Text("hi".into()))),
        ),
        (
            "escapable_true",
            "data-e",
            AttributeValue::Escapable {
                text: "  a&b\"'c  ".into(),
                escape: true,
            },
        ),
    ] {
        let expected = AttributeBag::new(Attributes::from([(key.into(), attr)]))
            .to_html()
            .unwrap();
        assert_eq!(
            env.render_str(
                &format!("{{{{ bag.render_cases('{case}') }}}}"),
                data.clone()
            )
            .unwrap(),
            expected,
            "render_entry must match AttributeBag::to_html for {case}"
        );
    }
    assert_eq!(
        env.render_str("{{ bag.render_cases('escapable_padded') }}", data.clone())
            .unwrap(),
        r#"data-e="x&quot;y""#
    );
    // Whitespace-padded Escapable rejects tightly bounded output without over-allocating.
    let env_padded = Environment::builder(
        MemoryLoader::new().view("p", "{{ bag.render_cases('escapable_padded') }}"),
    )
    .attribute_bag_method(AttributeBagMethod::new(
        "render_cases",
        str_sig(vec![TypeDesc::String], TypeDesc::Html),
        |_, _, ctx| {
            ctx.render_entry(
                "data-e",
                &AttributeValue::Escapable {
                    text: format!("{}x\"y{}", " ".repeat(4096), " ".repeat(4096)),
                    escape: true,
                },
            )
            .map(|h| Value::html(h.as_str().to_owned()))
        },
    ))
    .unwrap()
    .build();
    let err = env_padded
        .render_layers(
            "p",
            [data.clone()],
            &RequestContext {
                budget: Some(RenderBudget::new(Limits {
                    output: 12,
                    ..Limits::default()
                })),
                ..RequestContext::default()
            },
            None,
        )
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    // Deep Prepended charges work as it descends before hitting the depth cap.
    let deep_env = Environment::builder(MemoryLoader::new().view("d", "{{ bag.deep() }}"))
        .attribute_bag_method(AttributeBagMethod::new(
            "deep",
            str_sig(vec![], TypeDesc::Html),
            |_, _, ctx| {
                let mut v = AttributeValue::Text("leaf".into());
                for _ in 0..200 {
                    v = AttributeValue::Prepended(Box::new(v));
                }
                ctx.render_entry("data-p", &v)
                    .map(|h| Value::html(h.as_str().to_owned()))
            },
        ))
        .unwrap()
        .build();
    let deep_budget = RenderBudget::new(Limits::default()).with_work_limit(10_000);
    assert!(
        deep_env
            .render_layers(
                "d",
                [data.clone()],
                &RequestContext {
                    budget: Some(deep_budget.clone()),
                    ..RequestContext::default()
                },
                None,
            )
            .is_err()
    );
    assert!(
        10_000 - deep_budget.remaining_work() >= 128,
        "deep Prepended traversal must meter visited wrappers"
    );
    assert!(
        env.render_str("{{ bag.render_cases('bad_name') }}", data.clone())
            .is_err()
    );
    assert!(
        env.render_str("{{ bag.render_cases('array') }}", data.clone())
            .is_err()
    );
    assert!(
        env.render_str("{{ bag.render_cases('deep_prepended') }}", data)
            .is_err()
    );
}

#[test]
fn checker_validates_registered_bag_methods_without_executing_callbacks() {
    let executed = Arc::new(AtomicUsize::new(0));
    let hit = Arc::clone(&executed);

    let env = Environment::builder(MemoryLoader::new())
        .attribute_bag_method(AttributeBagMethod::new(
            "wire",
            Signature::new(vec![TypeDesc::String], TypeDesc::Ref("WireDirective")),
            move |_, _, _| {
                hit.fetch_add(1, Ordering::SeqCst);
                Ok(Value::Null)
            },
        ))
        .unwrap()
        .attribute_bag_method(AttributeBagMethod::new(
            "any_arg",
            Signature::new(vec![TypeDesc::Any], TypeDesc::String),
            |_, _, _| Ok(Value::string("ok")),
        ))
        .unwrap()
        .build();

    struct SingleComponent<'a>(&'a Template);
    impl Resolver for SingleComponent<'_> {
        fn include(&self, _: &str) -> Option<&Template> {
            None
        }
        fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
            (name == "btn").then(|| ComponentDefinition {
                template: Some(self.0),
                ..Default::default()
            })
        }
    }

    let types = TypeRegistry::default();
    let check_src = |template_src: &str, with_configure: bool| {
        let mut sources = SourceMap::new();
        let comp = env
            .parse_source(
                &Source::new("components/btn.blade.html", template_src),
                &mut sources,
            )
            .unwrap();
        let root = env
            .parse_source(
                &Source::new("page.blade.html", "<x-btn>ok</x-btn>"),
                &mut sources,
            )
            .unwrap();
        let resolver = SingleComponent(&comp.template);
        let mut checker = Checker::new(&types, &sources, &resolver);
        if with_configure {
            env.configure_checker(&mut checker);
            checker.methods.insert(
                ("WireDirective".into(), "name".into()),
                Signature::new(vec![], TypeDesc::String),
            );
        }
        checker.check(&root.template, &Scope::new())
    };

    // Valid usage including chained built-in bag methods and method on returned Ref type.
    let ok = check_src(
        "{{ attributes.wire('model').name() }} {{ attributes.only('wire:model').wire('model').name() }}",
        true,
    );
    let errors: Vec<_> = ok
        .diagnostics
        .iter()
        .filter(|d| d.kind == DiagnosticKind::Error)
        .collect();
    assert!(errors.is_empty(), "expected no errors, got: {errors:#?}");
    assert_eq!(
        executed.load(Ordering::SeqCst),
        0,
        "checker must never invoke callback"
    );

    // Wrong argument type, wrong arity, type arguments, named labels, and closures are rejected.
    for (src, expected_code) in [
        ("{{ attributes.wire(123) }}", "argument-type"),
        ("{{ attributes.wire() }}", "argument-count"),
        ("{{ attributes.wire('a', 'b') }}", "argument-count"),
        (
            "{{ attributes.wire::<i64>('a') }}",
            "unexpected-type-arguments",
        ),
        ("{{ attributes.wire(name: 'a') }}", "named-argument"),
        ("{{ attributes.any_arg(|x| x) }}", "argument-type"),
    ] {
        let report = check_src(src, true);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.kind == DiagnosticKind::Error && d.code == expected_code),
            "expected `{expected_code}` for `{src}`, got: {:#?}",
            report.diagnostics
        );
    }

    // Absent extension produces ordinary unknown-method error.
    let absent = check_src("{{ attributes.wire('model') }}", false);
    assert!(
        absent
            .diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::Error && d.code == "unknown-method"),
        "expected unknown-method when unconfigured, got: {:#?}",
        absent.diagnostics
    );

    // Parity checker cases: variadic has/has_any/missing, mixed integer+string only_props/except_props, None prefixes.
    let parity_ok = check_src(
        "{{ attributes.has('id', 'data-x') }}\
         {{ attributes.has_any('a', 'b') }}\
         {{ attributes.missing('a', 'b') }}\
         {{ attributes.only_props({[0]: 'fooBar', 'dataX': 'default'}) }}\
         {{ attributes.except_props({[0]: 'fooBar', 'dataX': 'default'}) }}\
         {{ attributes.where_starts_with(None).where_doesnt_start_with(None).that_start_with(None) }}",
        true,
    );
    let parity_errors: Vec<_> = parity_ok
        .diagnostics
        .iter()
        .filter(|d| d.kind == DiagnosticKind::Error)
        .collect();
    assert!(
        parity_errors.is_empty(),
        "expected no parity checker errors, got: {parity_errors:#?}"
    );

    // Variadic has with list as first arg must be rejected by checker (matches runtime).
    let bad_variadic = check_src("{{ attributes.has(['id'], 'data-x') }}", true);
    assert!(
        bad_variadic
            .diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::Error && d.code == "argument-type"),
        "expected argument-type for has(['id'], 'data-x'), got: {:#?}",
        bad_variadic.diagnostics
    );

    // Nominal TypeDesc::Ref("oxblade::attributes::AttributeBag") cannot hijack bag extensions via checker.methods.
    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(
            &Source::new("nominal.blade.html", "{{ fake.wire('model') }}"),
            &mut sources,
        )
        .unwrap();
    let mut checker = Checker::new(&types, &sources, &());
    env.configure_checker(&mut checker);
    let mut scope = Scope::new();
    scope.insert(
        "fake".into(),
        TypeDesc::Ref("oxblade::attributes::AttributeBag"),
    );
    let nominal = checker.check(&parsed.template, &scope);
    assert!(
        nominal
            .diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::Error && d.code == "unknown-method"),
        "nominal Ref matching ATTRIBUTE_BAG_RECEIVER must not dispatch bag extensions: {:#?}",
        nominal.diagnostics
    );
}

#[test]
fn compiled_program_cache_is_shared_across_environments_with_different_bag_methods() {
    use std::{collections::HashMap, sync::Mutex};

    use oxblade::{
        compile::Program,
        loader::{CompileConfig, Loader},
        span::FileId,
    };

    type CacheMap = HashMap<(String, FileId, CompileConfig), Arc<Program>>;

    #[derive(Clone, Default)]
    struct SharedCacheLoader {
        inner: MemoryLoader,
        compiles: Arc<AtomicUsize>,
        programs: Arc<Mutex<CacheMap>>,
    }

    impl Loader for SharedCacheLoader {
        fn load(&self, name: &str) -> oxblade::error::Result<Source> {
            self.inner.load(name)
        }

        fn compile_with_config(
            &self,
            source: &Source,
            file: FileId,
            config: &CompileConfig,
            compile: &mut dyn FnMut() -> oxblade::error::Result<Program>,
        ) -> oxblade::error::Result<Arc<Program>> {
            assert!(
                config.is_default(),
                "attribute bag methods must not partition CompileConfig"
            );
            let key = (source.name.to_string(), file, config.clone());
            if let Some(cached) = self.programs.lock().unwrap().get(&key) {
                return Ok(Arc::clone(cached));
            }
            self.compiles.fetch_add(1, Ordering::SeqCst);
            let program = Arc::new(compile()?);
            self.programs
                .lock()
                .unwrap()
                .insert(key, Arc::clone(&program));
            Ok(program)
        }
    }

    let compiles = Arc::new(AtomicUsize::new(0));
    let loader = SharedCacheLoader {
        inner: MemoryLoader::new().view("page", "{{ bag.label() }}"),
        compiles: Arc::clone(&compiles),
        programs: Arc::default(),
    };
    let env_a = Environment::builder(loader.clone())
        .attribute_bag_method(AttributeBagMethod::new(
            "label",
            str_sig(vec![], TypeDesc::String),
            |_, _, _| Ok(Value::string("A")),
        ))
        .unwrap()
        .build();
    let env_b = Environment::builder(loader)
        .attribute_bag_method(AttributeBagMethod::new(
            "label",
            str_sig(vec![], TypeDesc::String),
            |_, _, _| Ok(Value::string("B")),
        ))
        .unwrap()
        .build();

    let mut data = ValueMap::new();
    data.insert("bag".into(), Value::object(AttributeBag::default()));
    assert_eq!(env_a.render("page", data.clone()).unwrap(), "A");
    assert_eq!(env_b.render("page", data).unwrap(), "B");
    assert_eq!(
        compiles.load(Ordering::SeqCst),
        1,
        "different bag method tables must reuse the same CompileConfig cache entry"
    );
}

#[test]
fn component_attribute_bag_parity_variadic_has_mixed_props_and_null_prefixes() {
    let loader = MemoryLoader::new()
        .view(
            "components.parity",
            "@json({\
                has_v: attributes.has('id', 'data-x'),\
                has_v_miss: attributes.has('id', 'nope'),\
                has_any_v: attributes.has_any('nope', 'data-x'),\
                has_any_v_miss: attributes.has_any('a', 'b'),\
                missing_v: attributes.missing('id', 'nope'),\
                missing_v_ok: attributes.missing('id', 'data-x'),\
                only_props_mixed: attributes.only_props({'0': 'fooBar', 'dataX': 'default'}).all(),\
                except_props_mixed: attributes.except_props({'0': 'fooBar', 'dataX': 'default'}).all(),\
                starts_null: attributes.where_starts_with(None).all(),\
                that_null: attributes.that_start_with(None).all(),\
                doesnt_null: attributes.where_doesnt_start_with(None).all()\
            })",
        )
        .view(
            "page",
            r#"<x-parity id="a" data-x="1" foo-bar="2" wire:model="m" />"#,
        );
    let env = Environment::builder(loader).build();
    let json: serde_json::Value =
        serde_json::from_str(&env.render("page", ValueMap::new()).unwrap()).unwrap();

    assert_eq!(json["has_v"], true);
    assert_eq!(json["has_v_miss"], false);
    assert_eq!(json["has_any_v"], true);
    assert_eq!(json["has_any_v_miss"], false);
    assert_eq!(json["missing_v"], true);
    assert_eq!(json["missing_v_ok"], false);
    assert_eq!(
        json["only_props_mixed"],
        serde_json::json!({"data-x": "1", "foo-bar": "2"})
    );
    assert_eq!(
        json["except_props_mixed"],
        serde_json::json!({"id": "a", "wire:model": "m"})
    );
    assert_eq!(json["starts_null"], serde_json::json!([]));
    assert_eq!(json["that_null"], serde_json::json!([]));
    assert_eq!(
        json["doesnt_null"],
        serde_json::json!({"id": "a", "data-x": "1", "foo-bar": "2", "wire:model": "m"})
    );
}
