//! Verified recipes from `docs/cookbook.md` and `docs/typed-views.md`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use oxblade::{
    Shape,
    attributes::{AttributeBag, AttributeValue},
    check::{Checker, Signature},
    engine::{Environment, Limits, Options, RECOMMENDED_WORK_LIMIT},
    extend::Body,
    loader::{MemoryLoader, Source},
    shape::{Direction, TypeDesc, TypeRegistry},
    span::SourceMap,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[test]
fn recipe_layout_components_and_head_stack() {
    const LAYOUT: &str = r#"<!doctype html>
<html>
<head>
    <title>@yield('title', 'Catalog')</title>
    @stack('head')
</head>
<body>@yield('content')</body>
</html>"#;

    const PANEL: &str = r#"@props(tone: String = 'neutral')
<section {{ attributes.class(['panel', 'panel-' + tone]) }}>
    {{ slot }}
    @if (isset(footer))<footer>{{ footer }}</footer>@endif
</section>"#;

    const BOOKS: &str = r#"@extends('layouts.app')
@section('title', 'Reading list')
@push('head')<meta name="description" content="Curated books">@endpush
@section('content')
<x-panel tone="warm" class="featured">
    <ul>
    @forelse (book in books)
        <li>{{ book.title }} ({{ book.year }})</li>
    @empty
        <li>No books yet.</li>
    @endforelse
    </ul>
    <x-slot:footer>{{ books.len() }} total</x-slot:footer>
</x-panel>
@endsection"#;

    let env = Environment::builder(
        MemoryLoader::new()
            .view("layouts.app", LAYOUT)
            .view("components.panel", PANEL)
            .view("books", BOOKS),
    )
    .build();

    let html = env
        .render_json(
            "books",
            &json!({
                "books": [{ "title": "Pride & Prejudice", "year": 1813 }]
            }),
        )
        .unwrap();

    assert!(html.contains("<meta name=\"description\" content=\"Curated books\">"));
    assert!(html.contains("class=\"panel panel-warm featured\""));
    assert!(html.contains("<li>Pride &amp; Prejudice (1813)</li>"));
    assert!(html.contains("<footer>1 total</footer>"));
}

#[derive(Clone, Default)]
struct BrandConfig {
    prefix: &'static str,
}

#[derive(Deserialize, Shape)]
struct StatusBadge {
    label: String,
    #[serde(default)]
    muted: bool,
    #[serde(skip)]
    #[inject]
    brand: Arc<BrandConfig>,
}

#[oxblade::component("status-badge", except = [muted])]
impl StatusBadge {
    fn should_render(&self) -> bool {
        !self.label.is_empty()
    }

    fn with_attributes(&self, attrs: &mut AttributeBag) {
        attrs.offset_set(
            "data-state",
            AttributeValue::Text(if self.muted { "muted" } else { "active" }.into()),
        );
    }

    #[expose]
    fn formatted(&self) -> String {
        format!("{}: {}", self.brand.prefix, self.label)
    }

    fn template() -> &'static str {
        "<span {{ attributes }}>{{ formatted() }}</span>"
    }
}

#[test]
fn recipe_class_component_with_inject_and_expose() {
    let env = Environment::builder(MemoryLoader::new())
        .component_service(Arc::new(BrandConfig { prefix: "ENV" }))
        .component(StatusBadge::OXBLADE_COMPONENT)
        .build();

    let html = env
        .render_str(
            r#"<x-status-badge label="production" class="pill" />"#,
            Default::default(),
        )
        .unwrap();
    assert_eq!(
        html,
        r#"<span class="pill" data-state="active">ENV: production</span>"#
    );

    let hidden = env
        .render_str(r#"<x-status-badge label="" />"#, Default::default())
        .unwrap();
    assert!(hidden.is_empty());
}

#[test]
fn recipe_custom_inline_condition_and_lazy_block_directives() {
    let env = Environment::builder(MemoryLoader::new().view(
        "billing",
        "@plan('pro')@euro(price)@endplan @memo('skip'){{ missing_var }}@endmemo",
    ))
    .directive_fn("euro", |args, out, _| {
        let cents = args.integer(0)?;
        out.escaped(&format!("EUR {}.{:02}", cents / 100, (cents % 100).abs()))
    })
    .unwrap()
    .condition("plan", |tier: &str| tier == "pro")
    .unwrap()
    .block_directive_fn_lazy("memo", "endmemo", |args, body: Body, out, _| {
        if args.string(0)? == "render" {
            let html = body.render()?;
            out.raw(html.as_str())?;
        }
        Ok(())
    })
    .unwrap()
    .build();

    let html = env
        .render_json("billing", &json!({ "price": 4900 }))
        .unwrap();
    assert_eq!(html, "EUR 49.00 ");
}

#[derive(Serialize, oxblade::Shape)]
struct Greeting {
    name: String,
}

#[test]
fn standalone_checker_and_options_snippets() {
    let env = Environment::builder(MemoryLoader::new())
        .options(
            Options::default().with_limits(
                Limits::default()
                    .with_depth(32)
                    .with_output(2 * 1024 * 1024)
                    .with_iterations(20_000)
                    .with_expansion(20_000),
            ),
        )
        .work_limit(RECOMMENDED_WORK_LIMIT)
        .directive_fn_with_signature(
            "badge_label",
            |args, out, _| out.escaped(args.string(0)?),
            Signature::new(vec![TypeDesc::String], TypeDesc::Null),
        )
        .unwrap()
        .directive("copyright", "&copy; {{ {0} }}")
        .unwrap()
        .build();

    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(&Source::new("greeting", "Hello, {{ name }}!"), &mut sources)
        .unwrap();
    assert!(
        parsed.errors.is_empty(),
        "parse errors: {:?}",
        parsed.errors
    );
    let mut registry = TypeRegistry::default();
    let shape = Greeting::describe(&mut registry, Direction::Serialize);
    let checker = Checker::new(&registry, &sources, &());
    let scope = checker.scope(shape);
    let report = checker.check(&parsed.template, &scope);
    report.assert_clean(&sources);

    let copy = env
        .render_str("@copyright(2026) · @badge_label('ok')", Default::default())
        .unwrap();
    assert_eq!(copy, "&copy; 2026 · ok");
}

#[test]
fn parse_source_reports_recovered_errors_in_parsed_errors() {
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(
            &Source::new("broken", "@if (ready)<p>{{ name }}</p>"),
            &mut sources,
        )
        .unwrap();
    assert!(!parsed.errors.is_empty());
}

#[test]
fn custom_condition_with_else_branch() {
    let env = Environment::builder(MemoryLoader::new())
        .condition("feature", |name: &str| name == "billing")
        .unwrap()
        .build();

    let html = env
        .render_str(
            "@feature('billing')<b>Enabled</b>@else<i>Disabled</i>@endfeature",
            Default::default(),
        )
        .unwrap();
    assert_eq!(html, "<b>Enabled</b>");

    let html = env
        .render_str(
            "@feature('reports')<b>Enabled</b>@else<i>Disabled</i>@endfeature",
            Default::default(),
        )
        .unwrap();
    assert_eq!(html, "<i>Disabled</i>");
}

#[test]
fn tag_namespace_and_anonymous_component_namespace() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("components.widgets-button", "<button>{{ slot }}</button>")
            .view("widgets.button", "<a>{{ slot }}</a>"),
    )
    .tag_namespace("ui", "widgets")
    .unwrap()
    .anonymous_component_namespace("widgets", "kit")
    .build();

    let html = env
        .render_str("<ui:button>Save</ui:button>", Default::default())
        .unwrap();
    assert_eq!(html, "<button>Save</button>");

    let html = env
        .render_str("<x-kit::button>Open</x-kit::button>", Default::default())
        .unwrap();
    assert_eq!(html, "<a>Open</a>");
}

#[test]
fn troubleshooting_replacements_for_php_filters_and_truthiness() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("upper", "{{ str::upper(name) }}")
            .view(
                "truthy",
                "@if (!php::boolval(val ?? None))<i>empty</i>@else<b>filled</b>@endif|@empty(val)<u>blank</u>@endempty",
            ),
    )
    .build();

    let html = env
        .render_json("upper", &json!({ "name": "reader" }))
        .unwrap();
    assert_eq!(html, "READER");

    for (val, expected) in [
        (json!("0"), "<i>empty</i>|<u>blank</u>"),
        (json!(""), "<i>empty</i>|<u>blank</u>"),
        (json!(null), "<i>empty</i>|<u>blank</u>"),
        (json!("on"), "<b>filled</b>|"),
    ] {
        let html = env.render_json("truthy", &json!({ "val": val })).unwrap();
        assert_eq!(html, expected, "{val}");
    }
}

#[test]
fn while_loop_mutates_a_local_copy_of_view_data() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "countdown",
                "@let(mut remaining = count)\n@while (remaining > 0)\n    <span>{{ remaining }}</span>\n    @code(remaining -= 1)\n@endwhile\n",
            )
            .view(
                "mutate_input",
                "@while (count > 0)@code(count -= 1)@endwhile",
            ),
    )
    .build();

    let html = env
        .render_json("countdown", &json!({ "count": 3 }))
        .unwrap();
    let spans: Vec<_> = html.split_whitespace().collect();
    assert_eq!(
        spans,
        ["<span>3</span>", "<span>2</span>", "<span>1</span>"]
    );

    assert!(
        env.render_json("mutate_input", &json!({ "count": 3 }))
            .is_err()
    );
}

#[test]
fn unknown_fragment_returns_the_whole_view() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "<h1>Title</h1>@fragment('cart')<p>Cart</p>@endfragment",
    ))
    .build();

    let cart = env
        .render_fragments("page", Default::default(), Some(&["cart"]))
        .unwrap();
    assert_eq!(cart, "<p>Cart</p>");

    let unknown = env
        .render_fragments("page", Default::default(), Some(&["missing"]))
        .unwrap();
    assert_eq!(unknown, "<h1>Title</h1><p>Cart</p>");
}

#[test]
fn plain_text_render_skips_html_escaping_for_ordinary_echoes() {
    let env = Environment::builder(MemoryLoader::new())
        .plain_text(true)
        .build();
    let text = env
        .render_str("{{ '<b>' }} {{{ '&' }}}", Default::default())
        .unwrap();
    assert_eq!(text, "<b> &");
}

#[test]
fn raw_echo_accepts_engine_produced_slots_but_not_strings() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("components.card", "<div>{!! slot !!}</div>")
            .view("raw_string", "{!! text !!}"),
    )
    .build();
    let html = env
        .render_str("<x-card><b>Bold</b></x-card>", Default::default())
        .unwrap();
    assert_eq!(html, "<div><b>Bold</b></div>");
    assert!(
        env.render_json("raw_string", &json!({ "text": "<b>" }))
            .is_err()
    );
}

#[test]
fn migrated_arithmetic_helpers_follow_php_numeric_strings() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("sum", "{{ php::add(qty, 1) }}")
            .view("ratio", "{{ php::div(total, 2) }}"),
    )
    .build();

    assert_eq!(env.render_json("sum", &json!({ "qty": "2" })).unwrap(), "3");
    assert_eq!(
        env.render_json("sum", &json!({ "qty": " 1.5 " })).unwrap(),
        "2.5"
    );
    assert!(env.render_json("sum", &json!({ "qty": "12px" })).is_err());
    assert_eq!(
        env.render_json("ratio", &json!({ "total": "9" })).unwrap(),
        "4.5"
    );
}

#[test]
fn doc_template_safety_limit_kind_and_ceiling() {
    use oxblade::error::{ErrorKind, LimitKind};

    let env =
        Environment::builder(MemoryLoader::new().view("page", "{{ items.multiply(20000).len() }}"))
            .work_limit(RECOMMENDED_WORK_LIMIT)
            .limit_ceiling(
                Limits::default()
                    .with_depth(32)
                    .with_output(2 * 1024 * 1024)
                    .with_iterations(50_000)
                    .with_expansion(50_000),
            )
            .build();

    let err = env
        .render_json("page", &json!({ "items": [1, 2, 3, 4] }))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    let kind = err.limit_kind().expect("limit kind present");
    assert!(kind.is_budget());
    assert_eq!(kind, LimitKind::Expansion);
}

#[test]
fn doc_troubleshooting_error_kind_matching() {
    use oxblade::error::ErrorKind;

    let env = Environment::builder(MemoryLoader::new().view("home", "{!! body !!}")).build();
    let err = env
        .render_json("home", &json!({ "body": "<b>untrusted</b>" }))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Render);
    assert!(err.limit_kind().is_none());
}

#[test]
fn recipe_template_closure_directive() {
    use oxblade::{
        closures::{ClosureHeader, ClosureHeaderError, ClosureParameter, ClosureStyle},
        region::Registration,
    };

    fn parse_capture(args: &str) -> Result<ClosureHeader, ClosureHeaderError> {
        let base = args.as_ptr() as usize;
        let mut parts = args.split(',').filter(|s| !s.trim().is_empty());
        let first = parts.next().ok_or_else(|| ClosureHeaderError {
            message: "expected a capture name".into(),
            offset: 0,
        })?;
        let target = first.trim();
        let target_offset = target.as_ptr() as usize - base;

        let mut parameters = Vec::new();
        for part in parts {
            if let Some((name, default)) = part.split_once('=') {
                let name = name.trim();
                let default = default.trim();
                let start = default.as_ptr() as usize - base;
                parameters.push(ClosureParameter {
                    name: name.to_owned(),
                    offset: name.as_ptr() as usize - base,
                    default: Some(start..start + default.len()),
                });
            } else {
                let name = part.trim();
                parameters.push(ClosureParameter {
                    name: name.to_owned(),
                    offset: name.as_ptr() as usize - base,
                    default: None,
                });
            }
        }
        Ok(ClosureHeader {
            target: target.to_owned(),
            target_offset,
            parameters,
        })
    }

    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "@capture(greet, who, prefix = 'Hello')<b>{{ prefix }}, {{ who }}!</b>@endcapture\n\
                 {{ greet(name) }} / {{ greet(name, 'Hi') }}",
            )
            .view(
                "catalog",
                "@capture(badge, label, tone = 'info')<span class=\"badge-{{ tone }}\">{{ label }}</span>@endcapture\n\
                 @foreach(item in items){{ badge(item.name) }}@endforeach",
            ),
    )
    .closure_directive(
        "capture",
        "endcapture",
        Registration::new("app.capture", "1"),
        ClosureStyle::default(),
        parse_capture,
    )
    .unwrap()
    .build();

    let html = env.render_json("page", &json!({ "name": "Ada" })).unwrap();
    assert_eq!(html, "<b>Hello, Ada!</b> / <b>Hi, Ada!</b>");

    let catalog = env
        .render_json("catalog", &json!({ "items": [{ "name": "New" }] }))
        .unwrap();
    assert_eq!(catalog, r#"<span class="badge-info">New</span>"#);
}

#[test]
fn recipe_marked_slots_and_lazy_slot_persistence() {
    use std::sync::Mutex;

    use oxblade::{
        engine::{RenderBudget, RequestContext},
        extend::{
            MarkedHtml, MarkedResponse, PrefixComponentRender, StructuralInstrumentation,
            StructuralRender,
        },
        region::Registration,
    };

    let instrumentation = StructuralInstrumentation::new(Registration::new("app.morph", "1"))
        .markers(
            "<!--[if BLOCK]><![endif]-->",
            "<!--[if ENDBLOCK]><![endif]-->",
        );

    let persisted: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let persisted_cb = Arc::clone(&persisted);

    let mount_env = Environment::builder(MemoryLoader::new().view(
        "parent",
        "<x-ui-lazy>@if(true)<b>slot</b>@endif</x-ui-lazy>",
    ))
    .structural_instrumentation(instrumentation)
    .unwrap()
    .component_prefix("ui", move |_, _, cx, out| {
        let slot = cx.slots().marked("slot")?.expect("default slot");
        *persisted_cb.lock().unwrap() = slot.to_bytes();
        out.raw("<div data-lazy></div>")?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    let mount_budget =
        RenderBudget::new(Limits::default()).with_extension(StructuralRender::new().markers(true));
    let mount_req = RequestContext::default().with_budget(mount_budget);
    let mount_rendered = mount_env
        .render_marked_layers("parent", [], &mount_req, None)
        .unwrap();
    assert_eq!(mount_rendered.html().as_str(), "<div data-lazy></div>");

    let snapshot_bytes = persisted.lock().unwrap().clone();
    let resume_budget =
        RenderBudget::new(Limits::default()).with_extension(StructuralRender::new().markers(true));
    let restored = MarkedHtml::from_trusted_bytes(&snapshot_bytes, &resume_budget)
        .unwrap()
        .expect("valid snapshot carrier");

    assert_eq!(restored.html().as_str(), "<b>slot</b>");

    let mut response = MarkedResponse::new(&resume_budget);
    response.write_marked(restored).unwrap();
    let wire = String::from_utf8(response.into_response().into_response_bytes()).unwrap();
    assert_eq!(
        wire,
        "<!--[if BLOCK]><![endif]--><b>slot</b><!--[if ENDBLOCK]><![endif]-->"
    );
}

#[test]
fn recipe_restricted_policy_untrusted_templates() {
    use oxblade::engine::{EnvironmentBuilder, RestrictedPolicy};

    let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
    let data = json!({ "customer": "Ada", "items": ["Desk", "Lamp"] });
    let map = data.as_object().unwrap();

    let source = "Hi {{ customer }}: @foreach(item in items)[{{ item }}]@endforeach";
    env.check_str(source).unwrap();
    let html = env.render_str(source, map).unwrap();
    assert_eq!(html, "Hi Ada: [Desk][Lamp]");

    assert!(env.check_str("@include('secret')").is_err());
}

#[test]
fn recipe_validate_spread_attributes_with_forwarded_keys() {
    use oxblade::extend::PrefixComponentRender;

    let views = MemoryLoader::new()
        .view(
            "components.box",
            r#"<widgets:card id="local" {{ attributes }} />"#,
        )
        .view("page", r#"<x-box data-role="summary" />"#);

    let env = Environment::builder(views)
        .tag_namespace("widgets", "widgets")
        .unwrap()
        .component_prefix("widgets", |_, suffix, cx, out| {
            let keys = cx
                .forwarded_keys()
                .as_recorded()
                .expect("tag invocation records forwarded keys");
            assert!(keys.contains("data-role"));
            assert!(!keys.contains("id"));
            out.escaped(suffix)?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();

    assert_eq!(env.render_json("page", &json!({})).unwrap(), "card");
}

#[test]
fn recipe_compact_request_maps_with_clone_host_state() {
    use oxblade::{
        engine::{RenderBudget, RequestContext},
        value::{Value, ValueMap},
    };

    #[derive(Debug, PartialEq, Eq)]
    struct HostTag(&'static str);

    let mut raw_session = ValueMap::with_capacity(64);
    raw_session.insert("theme".into(), Value::string("dark"));
    let incoming = RequestContext::new()
        .with_budget(RenderBudget::new(Limits::default().with_work(10_000)))
        .with_environment("staging")
        .with_locale("nl_BE")
        .with_session(raw_session)
        .with_context_attachment(HostTag("wrapper"));

    let mut compacted = incoming.clone_host_state();
    assert_eq!(compacted.session.capacity(), 0);
    assert_eq!(
        compacted.context_attachment::<HostTag>(),
        Some(&HostTag("wrapper"))
    );
    compacted.session = incoming
        .session
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    assert_eq!(compacted.session.len(), 1);
}
