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
