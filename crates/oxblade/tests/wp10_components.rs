#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::sync::Arc;

use oxblade::{
    Shape, View,
    attributes::{AttributeBag, AttributeValue},
    engine::{Environment, Limits, Options},
    error::ErrorKind,
    loader::{Loader, Source, missing_view},
    render::components::{ComponentContext, Output, Slots},
    value::{Value, ValueMap},
};
use serde::{Deserialize, Serialize};

struct Views(&'static [(&'static str, &'static str)]);

impl Loader for Views {
    fn load(&self, name: &str) -> oxblade::error::Result<Source> {
        self.0
            .iter()
            .find(|(view, _)| *view == name)
            .map(|&(_, source)| Source::new(name, source))
            .ok_or_else(|| missing_view(name))
    }
}

#[derive(Clone, Default)]
struct Theme(&'static str);

#[derive(Deserialize, Shape)]
struct Card {
    level: u8,
    #[serde(default = "Card::default_title")]
    title: String,
    #[serde(default)]
    hidden: bool,
    #[serde(skip)]
    #[inject]
    theme: Arc<Theme>,
}

#[derive(Serialize)]
struct CardView {
    heading_text: String,
}

#[oxblade::component("card", except = [hidden, secret])]
impl Card {
    fn default_title() -> String {
        "Default".into()
    }

    fn should_render(&self) -> bool {
        !self.hidden
    }

    fn with_attributes(&self, attrs: &mut AttributeBag) {
        attrs.offset_set("data-theme", AttributeValue::Text(self.theme.0.into()));
    }

    #[expose]
    fn label(&self, suffix: &str) -> String {
        format!("{}{}", self.title, suffix)
    }

    #[expose]
    #[allow(dead_code)]
    fn secret(&self) -> &'static str {
        "secret"
    }

    fn view(&self, slots: &Slots<'_, '_>, theme: &Arc<Theme>) -> CardView {
        CardView {
            heading_text: format!("{} {}", theme.0, slots.text("heading")),
        }
    }

    fn template() -> &'static str {
        "<h{{ level }} {{ attributes }}>{{ heading_text }}:{{ label('?') }} [{{ hidden ?? 'excluded' }}|{{ secret ?? 'excluded' }}|{{ slot }}]</h{{ level }}>"
    }
}

#[derive(Deserialize, Shape)]
struct Icon {
    size: u8,
}

#[oxblade::component("icon")]
impl Icon {
    fn render(
        &self,
        cx: &ComponentContext<'_, '_>,
        out: &mut Output,
    ) -> oxblade::error::Result<()> {
        out.raw("<svg data-size=\"")?;
        out.escaped(&self.size.to_string())?;
        out.raw("\" ")?;
        out.raw(&cx.attributes().to_html().unwrap())?;
        out.raw("></svg>")
    }
}

#[derive(Deserialize, Shape)]
struct Closure {
    value: String,
}

#[oxblade::component("closure")]
impl Closure {
    fn render(&self, _data: &ValueMap<'_>) -> impl FnOnce(&ValueMap<'_>) -> String + '_ {
        |data| format!("<b>{}{}</b>", self.value, data["slot"].display().unwrap())
    }
}

#[oxblade::component("struct-only", except = [ignored])]
#[derive(Deserialize, Shape)]
struct StructOnly {
    value: u8,
    #[serde(default)]
    ignored: bool,
}

#[test]
fn class_lifecycle_and_slots_are_run_in_the_caller() {
    let environment = Environment::builder(Views(&[(
        "main",
        concat!(
            "@let(component = 'original')",
            "<x-card level=\"8\" :hidden=\"true\">@push('s')hidden @endpush</x-card>",
            "<x-card level=\"3\" id=\"hello\">",
            "<x-slot:heading>@let(after = component.title){{ component.label('!') }}</x-slot:heading>",
            "Hi</x-card>{{ after }}:{{ component }}@stack('s')"
        ),
    )]))
    .component(Card::OXBLADE_COMPONENT)
    .component_service(Arc::new(Theme("dark")))
    .build();

    assert_eq!(
        environment.render("main", ValueMap::new()).unwrap(),
        "<h3 id=\"hello\" data-theme=\"dark\">dark Default!:Default? [excluded|excluded|Hi]</h3>Default:original",
    );
}

#[test]
fn class_registration_and_direct_rendering_precede_anonymous_loading() {
    let env = Environment::builder(Views(&[
        ("main", r#"<x-dynamic-component component="pkg::icon" size="15" class="i" /><x:renamed value="4"/><x-closure value="start">end</x-closure>"#),
        ("components.struct-only", "{{ value + 1 }}:{{ ignored ?? 'excluded' }}"),
        ("pkg::icon", "anonymous"),
    ]))
    .component_namespace("pkg", [Icon::OXBLADE_COMPONENT])
    .components([StructOnly::OXBLADE_COMPONENT, Closure::OXBLADE_COMPONENT])
    .alias_component("struct-only", "renamed")
    .build();

    assert_eq!(
        env.render("main", ValueMap::new()).unwrap(),
        r#"<svg data-size="15" class="i"></svg>5:excluded<b>startend</b>"#,
    );
}

#[test]
fn direct_render_obeys_the_output_limit_and_reports_the_call_site() {
    let env = Environment::builder(Views(&[("main", "<x-icon size=\"15\"/>")]))
        .component(Icon::OXBLADE_COMPONENT)
        .options(Options::default().with_limits(Limits::default().with_output(8)))
        .build();
    let error = env.render("main", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.chain.last().unwrap().name, "icon");
    assert!(error.message.contains("main:1:1"));
}

#[test]
fn literal_props_are_coerced_and_bound_strings_are_not() {
    let env = Environment::builder(Views(&[
        ("main", "<x-icon :size=\"'15'\"/>"),
        ("anonymous", "<x-item level=\"3\" />"),
        ("overflow", "<x-item level=\"256\" />"),
        ("components.item", "@props(level: u8){{ level + 1 }}"),
    ]))
    .component(Icon::OXBLADE_COMPONENT)
    .build();
    assert!(env.render("main", ValueMap::new()).is_err());
    assert_eq!(env.render("anonymous", ValueMap::new()).unwrap(), "4");
    assert!(env.render("overflow", ValueMap::new()).is_err());
}

#[derive(Deserialize, Serialize, Shape)]
struct Destination {
    name: String,
}

#[oxblade::methods]
impl Destination {
    pub fn format(&self, suffix: &str) -> String {
        format!("{}{}", self.name, suffix)
    }
}

#[derive(Deserialize)]
struct Venue {
    name: String,
}

#[oxblade::methods]
impl Venue {
    pub fn format(&self, suffix: &str) -> String {
        format!("venue {}{}", self.name, suffix)
    }
}

#[derive(Serialize, Shape, View)]
#[view("model")]
struct Trip {
    city: Destination,
    stops: Vec<Destination>,
}

#[test]
fn receivers_dispatch_by_declared_type_or_unique_method() {
    let row = serde_json::json!({"name": "Lisbon"});
    let input = ValueMap::from([("city".into(), Value::Json(&row))]);
    let views = Views(&[
        ("typed", "@props(city: Destination){{ city.format('!') }}"),
        ("untyped", "{{ city.format('?') }}{{ city.format('!') }}"),
        ("model", "{{ city.format('!') }}{{ stops[0].format('?') }}"),
    ]);
    let env = Environment::builder(views)
        .methods([Destination::OXBLADE_METHODS, Venue::OXBLADE_METHODS])
        .build();
    assert_eq!(env.render("typed", input.clone()).unwrap(), "Lisbon!");
    assert!(
        env.render("untyped", input.clone())
            .unwrap_err()
            .message
            .contains("ambiguous")
    );
    let trip = Trip {
        city: Destination {
            name: "Lisbon".into(),
        },
        stops: vec![Destination {
            name: "Porto".into(),
        }],
    };
    assert_eq!(env.render_model(&trip).unwrap(), "Lisbon!Porto?");

    let env = Environment::builder(Views(&[(
        "untyped",
        "{{ city.format('?') }}{{ city.format('!') }}",
    )]))
    .methods([Destination::OXBLADE_METHODS])
    .build();
    assert_eq!(env.render("untyped", input).unwrap(), "Lisbon?Lisbon!");
}

#[test]
fn disabling_component_tags_keeps_markup_and_compiles_echoes() {
    let env = Environment::builder(Views(&[("main", "<x-card>{{ 'text' }}</x-card>")]))
        .without_component_tags()
        .build();
    assert_eq!(
        env.render("main", ValueMap::new()).unwrap(),
        "<x-card>text</x-card>"
    );
}

#[test]
fn the_component_attribute_echo_escapes_once() {
    let env = Environment::builder(Views(&[
        (
            "main",
            r#"<x-item name="{{ label }}" title="{{ label }}"/>"#,
        ),
        (
            "components.item",
            "@props(name: String)<b {{ attributes }}>{{ name }}</b>",
        ),
    ]))
    .build();
    let data = ValueMap::from([("label".into(), Value::string("Tom & Jerry"))]);
    assert_eq!(
        env.render("main", data).unwrap(),
        r#"<b title="Tom &amp; Jerry">Tom &amp; Jerry</b>"#,
    );
}

#[test]
fn anonymous_path_and_namespace_resolve_index_components() {
    let views = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/cases/components/lookup-and-dynamic-slots/views");
    let env = Environment::builder(oxblade::loader::FilesystemLoader::new(&views))
        .anonymous_component_path(views.join("packages"), "pkg")
        .anonymous_component_namespace("packages", "logical")
        .build();

    for name in ["pkg::group", "logical::group"] {
        assert_eq!(
            env.render_component(name, ValueMap::new()).unwrap(),
            "<b></b>"
        );
    }
}

#[test]
fn component_context_opener_reports_direct_namespaced_dynamic_and_forged_invocations() {
    use oxblade::extend::{ComponentOpener, PrefixComponentRender};
    use std::sync::Mutex;

    #[derive(Debug, PartialEq, Eq)]
    struct Seen {
        target: String,
        suffix: String,
        opener: Option<(String, bool, bool)>,
        body: String,
    }

    let seen = Arc::new(Mutex::new(Vec::<Seen>::new()));
    let log = Arc::clone(&seen);

    let env = Environment::builder(Views(&[
        ("direct_self", "<x-wire-counter />"),
        ("direct_paired_empty", "<x-wire-counter></x-wire-counter>"),
        ("ns_self", "<wire:counter />"),
        ("ns_paired_empty", "<wire:counter></wire:counter>"),
        (
            "dynamic_self",
            r#"<x-dynamic-component component="wire-counter" />"#,
        ),
        (
            "dynamic_bound_paired_empty",
            r#"<x-dynamic-component :component="target"></x-dynamic-component>"#,
        ),
        (
            "forged_direct",
            r#"<x-wire-counter component="wire-counter" dynamic-component="true" />"#,
        ),
        (
            "nested",
            r#"<x-dynamic-component component="wire-outer"><x-wire-inner /></x-dynamic-component>"#,
        ),
    ]))
    .tag_namespace("wire", "wire")
    .unwrap()
    .component_prefix("wire", move |name, suffix, cx, out| {
        let opener: Option<ComponentOpener<'_>> = cx.opener();
        let body = cx.slots().default_text();
        log.lock().unwrap().push(Seen {
            target: name.to_owned(),
            suffix: suffix.to_owned(),
            opener: opener.map(|o| (o.name().to_owned(), o.self_closing(), o.is_dynamic())),
            body: body.clone(),
        });
        out.escaped(&format!("[{suffix}:{body}]"))?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    let mut data = ValueMap::new();
    data.insert("target".into(), Value::string("wire-counter"));

    assert_eq!(
        env.render("direct_self", ValueMap::new()).unwrap(),
        "[counter:]"
    );
    assert_eq!(
        env.render("direct_paired_empty", ValueMap::new()).unwrap(),
        "[counter:]"
    );
    assert_eq!(
        env.render("ns_self", ValueMap::new()).unwrap(),
        "[counter:]"
    );
    assert_eq!(
        env.render("ns_paired_empty", ValueMap::new()).unwrap(),
        "[counter:]"
    );
    assert_eq!(
        env.render("dynamic_self", ValueMap::new()).unwrap(),
        "[counter:]"
    );
    assert_eq!(
        env.render("dynamic_bound_paired_empty", data).unwrap(),
        "[counter:]"
    );
    assert_eq!(
        env.render("forged_direct", ValueMap::new()).unwrap(),
        "[counter:]"
    );
    assert_eq!(
        env.render("nested", ValueMap::new()).unwrap(),
        "[outer:[inner:]]"
    );
    // Programmatic Rust invocation without a template tag has no opener.
    assert_eq!(
        env.render_component("wire-counter", ValueMap::new())
            .unwrap(),
        "[counter:]"
    );

    let recorded = seen.lock().unwrap();
    assert_eq!(
        recorded.as_slice(),
        &[
            Seen {
                target: "wire-counter".into(),
                suffix: "counter".into(),
                opener: Some(("wire-counter".into(), true, false)),
                body: String::new(),
            },
            Seen {
                target: "wire-counter".into(),
                suffix: "counter".into(),
                opener: Some(("wire-counter".into(), false, false)),
                body: String::new(),
            },
            Seen {
                target: "wire-counter".into(),
                suffix: "counter".into(),
                opener: Some(("wire-counter".into(), true, false)),
                body: String::new(),
            },
            Seen {
                target: "wire-counter".into(),
                suffix: "counter".into(),
                opener: Some(("wire-counter".into(), false, false)),
                body: String::new(),
            },
            Seen {
                target: "wire-counter".into(),
                suffix: "counter".into(),
                opener: Some(("dynamic-component".into(), true, true)),
                body: String::new(),
            },
            Seen {
                target: "wire-counter".into(),
                suffix: "counter".into(),
                opener: Some(("dynamic-component".into(), false, true)),
                body: String::new(),
            },
            Seen {
                target: "wire-counter".into(),
                suffix: "counter".into(),
                opener: Some(("wire-counter".into(), true, false)),
                body: String::new(),
            },
            // Inner renders first while outer captures its default slot.
            Seen {
                target: "wire-inner".into(),
                suffix: "inner".into(),
                opener: Some(("wire-inner".into(), true, false)),
                body: String::new(),
            },
            Seen {
                target: "wire-outer".into(),
                suffix: "outer".into(),
                opener: Some(("dynamic-component".into(), false, true)),
                body: "[inner:]".into(),
            },
            Seen {
                target: "wire-counter".into(),
                suffix: "counter".into(),
                opener: None,
                body: String::new(),
            },
        ]
    );
}

#[derive(Deserialize, Shape)]
struct OpenerProbe {}

#[derive(Serialize)]
struct OpenerProbeView {
    view_opener: String,
}

#[oxblade::component("opener-probe")]
impl OpenerProbe {
    fn view(&self, cx: &ComponentContext<'_, '_>) -> OpenerProbeView {
        let view_opener = match cx.opener() {
            Some(o) => format!("{}:{}:{}", o.name(), o.self_closing(), o.is_dynamic()),
            None => "none".into(),
        };
        OpenerProbeView { view_opener }
    }

    fn render(
        &self,
        cx: &ComponentContext<'_, '_>,
        out: &mut Output,
    ) -> oxblade::error::Result<()> {
        let render_opener = match cx.opener() {
            Some(o) => format!("{}:{}:{}", o.name(), o.self_closing(), o.is_dynamic()),
            None => "none".into(),
        };
        let view_opener = cx
            .data()
            .get("view_opener")
            .and_then(|v| v.display().ok())
            .unwrap_or_else(|| "missing".into());
        out.escaped(&format!("view={view_opener}|render={render_opener}"))
    }
}

#[test]
fn component_context_opener_reaches_class_components_and_aliases() {
    let env = Environment::builder(Views(&[
        ("alias_self", "<x-probe-alias />"),
        (
            "dynamic_alias_paired",
            r#"<x-dynamic-component component="probe-alias"></x-dynamic-component>"#,
        ),
    ]))
    .component(OpenerProbe::OXBLADE_COMPONENT)
    .alias_component("opener-probe", "probe-alias")
    .build();

    assert_eq!(
        env.render("alias_self", ValueMap::new()).unwrap(),
        "view=probe-alias:true:false|render=probe-alias:true:false"
    );
    assert_eq!(
        env.render("dynamic_alias_paired", ValueMap::new()).unwrap(),
        "view=dynamic-component:false:true|render=dynamic-component:false:true"
    );
    assert_eq!(
        env.render_component("opener-probe", ValueMap::new())
            .unwrap(),
        "view=none|render=none"
    );
}

#[derive(Deserialize, Shape)]
struct AliasSourceProbe {}

#[oxblade::component("alias-source-probe")]
impl AliasSourceProbe {
    fn render(
        &self,
        cx: &ComponentContext<'_, '_>,
        out: &mut Output,
    ) -> oxblade::error::Result<()> {
        let opener = cx.opener().expect("opener present");
        out.escaped(&format!(
            "{}|{}|{}",
            opener.name(),
            opener.source_name(),
            opener.namespace().unwrap_or("none")
        ))
    }
}

#[test]
fn component_opener_distinguishes_source_name_and_namespace_across_aliases_comments_and_precompilers()
 {
    use oxblade::extend::{ComponentOpener, PrecompilerContext, PrefixComponentRender};
    use std::sync::Mutex;

    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ComponentOpener<'static>>();
    assert_send_sync::<PrecompilerContext<'static>>();

    #[derive(Debug, PartialEq, Eq)]
    struct Entry {
        canonical: String,
        source: String,
        namespace: Option<String>,
        self_closing: bool,
        dynamic: bool,
    }

    let seen = Arc::new(Mutex::new(Vec::<Entry>::new()));
    let log = Arc::clone(&seen);

    let env = Environment::builder(Views(&[
        ("widgets_tag", "<widgets:foo />"),
        ("blade_only_tag", "<blade-only:foo></blade-only:foo>"),
        ("x_dash_tag", "<x-oxwire-foo />"),
        ("x_colon_tag", "<x:oxwire-foo />"),
        ("comment_in_tag", "<widgets:{{-- note --}}foo />"),
        (
            "dynamic_tag",
            r#"<x-dynamic-component component="oxwire-foo" />"#,
        ),
        (
            "dynamic_colon_tag",
            r#"<x:dynamic-component component="oxwire-foo" />"#,
        ),
        ("wrapper", "<x-wrap><widgets:foo /></x-wrap>"),
        ("components.wrap", "<div>{{ slot }}</div>"),
    ]))
    .tag_namespace("widgets", "oxwire")
    .unwrap()
    .tag_namespace("blade-only", "oxwire")
    .unwrap()
    .component_prefix("oxwire", move |_name, suffix, cx, out| {
        let opener = cx.opener().expect("template tag should provide opener");
        log.lock().unwrap().push(Entry {
            canonical: opener.name().to_owned(),
            source: opener.source_name().to_owned(),
            namespace: opener.namespace().map(str::to_owned),
            self_closing: opener.self_closing(),
            dynamic: opener.is_dynamic(),
        });
        out.escaped(&format!("[{suffix}]"))?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    for view in [
        "widgets_tag",
        "blade_only_tag",
        "x_dash_tag",
        "x_colon_tag",
        "comment_in_tag",
        "dynamic_tag",
        "dynamic_colon_tag",
        "wrapper",
        // Second render exercises cached program path.
        "widgets_tag",
    ] {
        let html = env.render(view, ValueMap::new()).unwrap();
        assert!(html.contains("[foo]"), "{view}: {html}");
    }

    let recorded = seen.lock().unwrap();
    assert_eq!(
        recorded.as_slice(),
        &[
            Entry {
                canonical: "oxwire-foo".into(),
                source: "widgets:foo".into(),
                namespace: Some("widgets".into()),
                self_closing: true,
                dynamic: false,
            },
            Entry {
                canonical: "oxwire-foo".into(),
                source: "blade-only:foo".into(),
                namespace: Some("blade-only".into()),
                self_closing: false,
                dynamic: false,
            },
            Entry {
                canonical: "oxwire-foo".into(),
                source: "x-oxwire-foo".into(),
                namespace: None,
                self_closing: true,
                dynamic: false,
            },
            Entry {
                canonical: "oxwire-foo".into(),
                source: "x:oxwire-foo".into(),
                namespace: None,
                self_closing: true,
                dynamic: false,
            },
            Entry {
                canonical: "oxwire-foo".into(),
                source: "widgets:foo".into(),
                namespace: Some("widgets".into()),
                self_closing: true,
                dynamic: false,
            },
            Entry {
                canonical: "dynamic-component".into(),
                source: "x-dynamic-component".into(),
                namespace: None,
                self_closing: true,
                dynamic: true,
            },
            Entry {
                canonical: "dynamic-component".into(),
                source: "x:dynamic-component".into(),
                namespace: None,
                self_closing: true,
                dynamic: true,
            },
            Entry {
                canonical: "oxwire-foo".into(),
                source: "widgets:foo".into(),
                namespace: Some("widgets".into()),
                self_closing: true,
                dynamic: false,
            },
            Entry {
                canonical: "oxwire-foo".into(),
                source: "widgets:foo".into(),
                namespace: Some("widgets".into()),
                self_closing: true,
                dynamic: false,
            },
        ]
    );

    // Aliased class component keeps written source_name and namespace across alias_component.
    let alias_env = Environment::builder(Views(&[
        ("ns_alias", "<widgets:alias />"),
        ("x_alias", "<x-ui-alias />"),
        ("x_colon_alias", "<x:ui-alias />"),
    ]))
    .component(AliasSourceProbe::OXBLADE_COMPONENT)
    .tag_namespace("widgets", "ui")
    .unwrap()
    .alias_component("alias-source-probe", "ui-alias")
    .build();

    assert_eq!(
        alias_env.render("ns_alias", ValueMap::new()).unwrap(),
        "ui-alias|widgets:alias|widgets"
    );
    assert_eq!(
        alias_env.render("x_alias", ValueMap::new()).unwrap(),
        "ui-alias|x-ui-alias|none"
    );
    assert_eq!(
        alias_env.render("x_colon_alias", ValueMap::new()).unwrap(),
        "ui-alias|x:ui-alias|none"
    );

    // Regression: raw blocks adjacent to a tag name (including unclosed `{{--` inside `@verbatim`)
    // and paired tags opened by a template directive keep exact lexer-bounded source_name/namespace.
    let edge_seen = Arc::new(Mutex::new(Vec::<(String, String, Option<String>)>::new()));
    let edge_log = Arc::clone(&edge_seen);
    let edge_env = Environment::builder(Views(&[
        ("verbatim_x", "<x-oxwire-foo@verbatim-x@endverbatim/>"),
        ("verbatim_ns", "<widgets:foo@verbatim-x@endverbatim/>"),
        (
            "verbatim_bleed_x",
            "<x-oxwire-foo@verbatim{{--@endverbatim/>{{-- --}}SPOOFED",
        ),
        (
            "verbatim_bleed_ns",
            "<widgets:foo@verbatim{{--@endverbatim/>{{-- --}}SPOOFED",
        ),
        ("code_ns", "<widgets:foo@code-x@endcode/>"),
        ("php_ns", "<widgets:foo@php-x@endphp/>"),
        ("directive_open_ns", "@open_widget()body</widgets:foo>"),
        (
            "directive_open_x_colon",
            "@open_x_colon()body</x-oxwire-foo>",
        ),
    ]))
    .tag_namespace("widgets", "oxwire")
    .unwrap()
    .directive("open_widget", "<widgets:foo>")
    .unwrap()
    .directive("open_x_colon", "<x:oxwire-foo>")
    .unwrap()
    .component_prefix("oxwire", move |_name, suffix, cx, out| {
        let opener = cx.opener().expect("opener present");
        edge_log.lock().unwrap().push((
            opener.name().to_owned(),
            opener.source_name().to_owned(),
            opener.namespace().map(str::to_owned),
        ));
        out.escaped(suffix)?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    for view in [
        "verbatim_x",
        "verbatim_ns",
        "verbatim_bleed_x",
        "verbatim_bleed_ns",
        "code_ns",
        "php_ns",
        "directive_open_ns",
        "directive_open_x_colon",
    ] {
        let html = edge_env.render(view, ValueMap::new()).unwrap();
        assert!(html.starts_with("foo"), "{view}: {html}");
    }

    assert_eq!(
        edge_seen.lock().unwrap().as_slice(),
        &[
            ("oxwire-foo".into(), "x-oxwire-foo".into(), None),
            (
                "oxwire-foo".into(),
                "widgets:foo".into(),
                Some("widgets".into())
            ),
            ("oxwire-foo".into(), "x-oxwire-foo".into(), None),
            (
                "oxwire-foo".into(),
                "widgets:foo".into(),
                Some("widgets".into())
            ),
            (
                "oxwire-foo".into(),
                "widgets:foo".into(),
                Some("widgets".into())
            ),
            (
                "oxwire-foo".into(),
                "widgets:foo".into(),
                Some("widgets".into())
            ),
            (
                "oxwire-foo".into(),
                "widgets:foo".into(),
                Some("widgets".into())
            ),
            ("oxwire-foo".into(), "x:oxwire-foo".into(), None),
        ]
    );
}

#[test]
fn precompiler_with_context_sees_finalized_tag_namespaces_and_caches_when_registered() {
    use oxblade::{
        extend::{PrecompilerContext, PrefixComponentRender},
        loader::MemoryLoader,
        region::Registration,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    let calls = Arc::new(AtomicUsize::new(0));
    let seen_calls = Arc::clone(&calls);

    let loader = MemoryLoader::new().view(
        "page",
        "<widgets:card />@verbatim<widgets:card />@endverbatim<blade-only:card />",
    );
    // Register precompiler BEFORE app tag_namespace registrations to verify finalized context.
    let env = Environment::builder(loader)
        .precompiler_with_context_and_registration(
            Registration::new("oxwire.spread_validator", "1"),
            move |source, ctx: PrecompilerContext<'_>| {
                seen_calls.fetch_add(1, Ordering::Relaxed);
                assert_eq!(ctx.tag_namespace("widgets"), Some("oxwire"));
                assert_eq!(ctx.tag_namespace("blade-only"), Some("oxwire"));
                assert_eq!(ctx.tag_namespaces().len(), 2);
                let mut out = source.to_owned();
                for (ns, prefix) in ctx.tag_namespaces() {
                    if prefix == "oxwire" {
                        out = out
                            .replace(&format!("<{ns}:card"), &format!("<{ns}:card seen=\"{ns}\""));
                    }
                }
                out
            },
        )
        .tag_namespace("widgets", "oxwire")
        .unwrap()
        .tag_namespace("blade-only", "oxwire")
        .unwrap()
        .component_prefix("oxwire", |_name, suffix, cx, out| {
            let opener = cx.opener().expect("opener present");
            let seen_attr = match cx.attributes().get("seen") {
                Some(oxblade::attributes::AttributeValue::Text(text)) => text.as_str(),
                _ => "",
            };
            out.escaped(&format!(
                "[{suffix}:{}:{}:{seen_attr}]",
                opener.source_name(),
                opener.namespace().unwrap_or("none"),
            ))?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();

    let first = env.render("page", ValueMap::new()).unwrap();
    let second = env.render("page", ValueMap::new()).unwrap();
    assert_eq!(
        first,
        "[card:widgets:card:widgets:widgets]<widgets:card />[card:blade-only:card:blade-only:blade-only]"
    );
    assert_eq!(first, second);
    // Registered precompiler caches compiled program across renders.
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    // Unkeyed precompiler_with_context runs on each render and also sees finalized namespaces.
    let unkeyed_calls = Arc::new(AtomicUsize::new(0));
    let unkeyed_seen = Arc::clone(&unkeyed_calls);
    let unkeyed_env = Environment::builder(MemoryLoader::new().view("p", "<widgets:card />"))
        .precompiler_with_context(move |source, ctx| {
            unkeyed_seen.fetch_add(1, Ordering::Relaxed);
            assert_eq!(ctx.tag_namespace("widgets"), Some("oxwire"));
            source.to_owned()
        })
        .tag_namespace("widgets", "oxwire")
        .unwrap()
        .component_prefix("oxwire", |_name, suffix, _cx, out| {
            out.escaped(suffix)?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    assert_eq!(unkeyed_env.render("p", ValueMap::new()).unwrap(), "card");
    assert_eq!(unkeyed_env.render("p", ValueMap::new()).unwrap(), "card");
    assert_eq!(unkeyed_calls.load(Ordering::Relaxed), 2);
}

#[derive(Deserialize, Shape)]
struct TrackedCard {
    title: String,
}

#[derive(Serialize)]
struct TrackedCardView {
    view_fk: String,
}

#[oxblade::component("tracked-card")]
impl TrackedCard {
    fn view(&self, cx: &ComponentContext<'_, '_>) -> TrackedCardView {
        let view_fk = cx
            .forwarded_keys()
            .as_recorded()
            .map(|s| s.iter().cloned().collect::<Vec<_>>().join(","))
            .unwrap_or_else(|| "UNAVAILABLE".to_owned());
        TrackedCardView { view_fk }
    }

    fn render(
        &self,
        cx: &ComponentContext<'_, '_>,
        out: &mut Output,
    ) -> oxblade::error::Result<()> {
        let view_fk = cx
            .data()
            .get("view_fk")
            .and_then(|v| v.display().ok())
            .unwrap_or_else(|| "MISSING".into());
        let render_fk = cx
            .forwarded_keys()
            .as_recorded()
            .map(|s| s.iter().cloned().collect::<Vec<_>>().join(","))
            .unwrap_or_else(|| "UNAVAILABLE".to_owned());
        out.escaped(&format!("[class:{}:{view_fk}|{render_fk}]", self.title))
    }
}

#[test]
fn component_context_forwarded_keys_captures_spreads_and_distinguishes_unavailable() {
    use oxblade::{
        extend::{ForwardedKeys, PrefixComponentRender},
        loader::MemoryLoader,
    };
    use std::{collections::BTreeSet, sync::Mutex};

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    type SeenEntry = (String, Option<BTreeSet<String>>);
    let seen: Arc<Mutex<Vec<SeenEntry>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);

    let loader = MemoryLoader::new()
        .view(
            "components.extra",
            concat!(
                "@props(outer_attrs, empty_attrs, dyn_target)",
                "<widgets:no-spread id=\"local\" />",
                "<widgets:single-spread id=\"local\" {{ outer_attrs }} />",
                "<widgets:bound-attrs id=\"local\" :attributes=\"outer_attrs\" />",
                "<widgets:multi-spread id=\"local\" {{ outer_attrs }} {{ attributes }} />",
                "<widgets:empty-spread id=\"local\" {{ empty_attrs }} />",
                "<widgets:collide id=\"local\" title=\"local\" class=\"local\" {{ outer_attrs }} />",
                "<x-dynamic-component :component=\"dyn_target\" id=\"local\" {{ outer_attrs }} />",
                "@mount_spread()",
                "@mount_plain()",
                "<x-tracked-card title=\"local\" {{ outer_attrs }} />",
            ),
        )
        .view(
            "components.empty-carrier",
            concat!(
                "@props(outer_attrs, dyn_target)",
                "<x-extra :outer-attrs=\"outer_attrs\" :empty-attrs=\"attributes\" :dyn-target=\"dyn_target\" ",
                "data-extra=\"2\" :data-false=\"false\" />",
            ),
        )
        .view(
            "components.wrap",
            concat!(
                "@props(dyn_target)",
                "<x-empty-carrier :outer-attrs=\"attributes\" :dyn-target=\"dyn_target\" />",
            ),
        )
        .view(
            "page",
            concat!(
                "<x-wrap :dyn-target=\"dyn_target\" ",
                "title=\"spread-title\" class=\"spread-cls\" data-x=\"1\" component=\"ignored\">",
                "</x-wrap>",
            ),
        );

    let env = Environment::builder(loader)
        .tag_namespace("widgets", "oxwire")
        .unwrap()
        .directive(
            "mount_spread",
            "<widgets:from-directive id=\"local\" {{ outer_attrs }} />",
        )
        .unwrap()
        .directive(
            "mount_plain",
            "<widgets:from-directive-plain id=\"local\" />",
        )
        .unwrap()
        .component(TrackedCard::OXBLADE_COMPONENT)
        .component_prefix("oxwire", move |_name, suffix, cx, out| {
            let fk = cx.forwarded_keys();
            match fk {
                ForwardedKeys::Recorded(keys) => {
                    assert!(!fk.is_unavailable());
                    assert_eq!(fk.as_recorded(), Some(keys));
                    assert_eq!(fk.contains("data-x"), Some(keys.contains("data-x")));
                }
                ForwardedKeys::Unavailable => {
                    assert!(fk.is_unavailable());
                    assert_eq!(fk.as_recorded(), None);
                    assert_eq!(fk.contains("data-x"), None);
                }
                _ => unreachable!("unexpected ForwardedKeys variant"),
            }
            seen_cb
                .lock()
                .unwrap()
                .push((suffix.to_owned(), fk.as_recorded().cloned()));
            out.escaped(&format!("<{suffix}>"))?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();

    let mut data = ValueMap::new();
    data.insert("dyn_target".into(), Value::string("oxwire-dyn"));

    let html = env.render("page", data).unwrap();
    assert!(
        html.contains("[class:local:class,component,data-x,title|class,component,data-x,title]"),
        "unexpected class component output: {html}"
    );

    // Direct Rust invocation without a template tag reports Unavailable.
    let mut direct_props = ValueMap::new();
    direct_props.insert("id".into(), Value::string("from-rust"));
    let direct_html = env.render_component("oxwire-direct", direct_props).unwrap();
    assert_eq!(direct_html, "&lt;direct&gt;");

    // Direct Rust invocation of a class component also reports Unavailable.
    let mut class_props = ValueMap::new();
    class_props.insert("title".into(), Value::string("direct"));
    let class_direct = env.render_component("tracked-card", class_props).unwrap();
    assert_eq!(class_direct, "[class:direct:UNAVAILABLE|UNAVAILABLE]");

    let recorded = seen.lock().unwrap();
    let expected: Vec<(String, Option<BTreeSet<String>>)> = vec![
        ("no-spread".into(), Some(set(&[]))),
        (
            "single-spread".into(),
            Some(set(&["class", "component", "data-x", "title"])),
        ),
        (
            "bound-attrs".into(),
            Some(set(&["class", "component", "data-x", "title"])),
        ),
        (
            "multi-spread".into(),
            Some(set(&[
                "class",
                "component",
                "data-extra",
                "data-false",
                "data-x",
                "title",
            ])),
        ),
        ("empty-spread".into(), Some(set(&[]))),
        (
            "collide".into(),
            Some(set(&["class", "component", "data-x", "title"])),
        ),
        // Dynamic component strips the routing `component` key from both bag and forwarded_keys.
        ("dyn".into(), Some(set(&["class", "data-x", "title"]))),
        // Tags emitted by template directives still record exact forwarded provenance.
        (
            "from-directive".into(),
            Some(set(&["class", "component", "data-x", "title"])),
        ),
        ("from-directive-plain".into(), Some(set(&[]))),
        // Direct Rust invocation without a template tag reports Unavailable.
        ("direct".into(), None),
    ];
    assert_eq!(*recorded, expected);
}

#[test]
fn forwarded_keys_tracks_reindexed_integer_keys_aliases_and_work_limits() {
    use oxblade::{
        extend::{ForwardedKeys, PrefixComponentRender},
        loader::MemoryLoader,
    };
    use std::{collections::BTreeSet, sync::Mutex};

    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ForwardedKeys<'static>>();

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    type Snapshot = (String, Vec<(String, String)>, Option<BTreeSet<String>>);
    let seen: Arc<Mutex<Vec<Snapshot>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);

    let loader = MemoryLoader::new()
        .view(
            "components.int-wrap",
            concat!(
                "<widgets:int-single 0=\"local\" {{ attributes }} />",
                "<widgets:int-two 0=\"a\" 1=\"b\" {{ attributes }} />",
                "<x-card-alias title=\"aliased\" {{ attributes }} />",
            ),
        )
        .view(
            "page",
            "<x-int-wrap 0=\"from-spread\" 42=\"also-spread\" />",
        );

    let env = Environment::builder(loader)
        .tag_namespace("widgets", "oxwire")
        .unwrap()
        .component(TrackedCard::OXBLADE_COMPONENT)
        .alias_component("tracked-card", "card-alias")
        .component_prefix("oxwire", move |_name, suffix, cx, out| {
            let attrs = cx
                .attributes()
                .all()
                .iter()
                .map(|(k, v)| (k.clone(), format!("{v:?}")))
                .collect();
            seen_cb.lock().unwrap().push((
                suffix.to_owned(),
                attrs,
                cx.forwarded_keys().as_recorded().cloned(),
            ));
            out.escaped(suffix)?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();

    let html = env.render("page", ValueMap::new()).unwrap();
    assert!(
        html.contains("[class:aliased:0,1|0,1]"),
        "expected alias class component to receive forwarded keys: {html}"
    );

    let recorded = seen.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    // 0="local" stays at "0" (local, NOT forwarded); spread keys shift to "1" and "2" (forwarded).
    assert_eq!(recorded[0].0, "int-single");
    assert_eq!(recorded[0].2, Some(set(&["1", "2"])));
    assert_eq!(recorded[0].1.len(), 3);
    assert_eq!(recorded[0].1[0].0, "0");
    assert!(recorded[0].1[0].1.contains("local"));
    assert_eq!(recorded[0].1[1].0, "1");
    assert!(recorded[0].1[1].1.contains("from-spread"));
    assert_eq!(recorded[0].1[2].0, "2");
    assert!(recorded[0].1[2].1.contains("also-spread"));

    // 0="a" 1="b" stay local at "0","1"; spread keys shift to "2","3".
    assert_eq!(recorded[1].0, "int-two");
    assert_eq!(recorded[1].2, Some(set(&["2", "3"])));

    // Tight Limits::work fails with ErrorKind::Limit when recording forwarded keys on a large spread.
    let mut spread_attrs = String::new();
    for i in 0..80 {
        use std::fmt::Write as _;
        let _ = write!(spread_attrs, " data-k{i:03}=\"v\"");
    }
    let big_page = format!("<x-big-wrap{spread_attrs} />");
    let tight_loader = MemoryLoader::new()
        .view("components.big-wrap", "<widgets:big {{ attributes }} />")
        .view("page", big_page);
    let mut limits = Limits::default();
    limits.work = 250;
    let tight_env = Environment::builder(tight_loader)
        .options(Options::default().with_limits(limits))
        .tag_namespace("widgets", "oxwire")
        .unwrap()
        .component_prefix("oxwire", |_name, suffix, _cx, out| {
            out.escaped(suffix)?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    let err = tight_env.render("page", ValueMap::new()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "expected work limit: {err}");
}
