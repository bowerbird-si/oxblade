#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::ErrorKind,
    extend::PrefixComponentRender,
    loader::MemoryLoader,
    value::{Value, ValueMap},
};
use serde::Deserialize;

#[derive(Deserialize, oxblade::Shape)]
struct Exact {
    label: String,
}

#[oxblade::component("icon-solid-exact")]
impl Exact {
    fn template() -> &'static str {
        "{{ label }}"
    }
}

#[test]
fn resolves_exact_alias_longest_prefix_and_anonymous_components() {
    let views = MemoryLoader::new()
        .view(
            "page",
            concat!(
                "<x-icon-light />|<x-icon-solid-bell />|<x-icon-solid-user />|",
                r#"<x-icon-solid-exact label="exact" />|<x-icon-solid-alias />|<x-icon />|<x-iconic-bell />"#
            ),
        )
        .view("components.icon-solid-bell", "shadowed by prefix")
        .view("components.icon", "bare")
        .view("components.iconic-bell", "unrelated")
        .view("components.aliased", "alias");
    let env = Environment::builder(views)
        .component_prefix("icon-solid", |name, suffix, _, out| {
            out.escaped(name)?;
            out.raw(":")?;
            out.escaped(suffix)?;
            Ok(PrefixComponentRender::Direct)
        })
        .component_prefix("icon", |_, suffix, _, out| {
            out.escaped(suffix)?;
            Ok(PrefixComponentRender::Direct)
        })
        .component(Exact::OXBLADE_COMPONENT)
        .alias_component("components.aliased", "icon-solid-alias")
        .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "light|icon-solid-bell:bell|icon-solid-user:user|exact|alias|bare|unrelated",
    );
}

#[test]
fn renders_dynamic_and_host_calls_with_props_attributes_and_slots() {
    let views = MemoryLoader::new()
        .view(
            "page",
            concat!(
                r#"<x-dynamic-component :component="name" :count="3" class="wide">"#,
                r#"<x-slot:title class="heading">Title</x-slot:title>Body"#,
                "</x-dynamic-component>"
            ),
        )
        .view(
            "panel",
            "{{ count }}|{{ attributes }}|{{ title.attributes }}|{{ title }}|{{ slot }}",
        );
    let env = Environment::builder(views)
        .component_prefix("panel", |name, suffix, context, _| {
            assert_eq!(name, "panel-info");
            assert_eq!(suffix, "info");
            assert!(matches!(context.data().get("count"), Some(Value::Int(3))));
            assert_eq!(context.slots().text("title"), "Title");
            assert_eq!(context.slots().text("slot"), "Body");
            assert!(context.attributes().has(&["class"]));
            assert!(!context.attributes().has(&["component"]));
            Ok(PrefixComponentRender::View("panel".into()))
        })
        .component_prefix("badge", |_, _, context, out| {
            if let Some(value) = context.data().get("title") {
                out.escaped(&value.display()?)?;
            }
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    let data = ValueMap::from_iter([("name".into(), Value::string("panel-info"))]);
    assert_eq!(
        env.render("page", data).unwrap(),
        r#"3|count="3" class="wide"|class="heading"|Title|Body"#,
    );
    let props = ValueMap::from_iter([("title".into(), Value::string("<new>"))]);
    assert_eq!(
        env.render_component("badge-new", props).unwrap(),
        "&lt;new&gt;"
    );
}

#[test]
fn bounds_direct_output_and_recursive_views() {
    let views = MemoryLoader::new()
        .view("output", "<x-icon-big />")
        .view("recursive", "<x-icon-recursive />");
    let env = Environment::builder(views)
        .options(Options {
            limits: Limits {
                depth: 4,
                output: 16,
                ..Limits::default()
            },
            ..Options::default()
        })
        .component_prefix("icon", |_, suffix, _, out| {
            if suffix == "recursive" {
                return Ok(PrefixComponentRender::View("recursive".into()));
            }
            let _ = out.raw("this output is far too large");
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    for (view, tag, message) in [
        ("output", "icon-big", "output limit"),
        ("recursive", "icon-recursive", "depth limit"),
    ] {
        let error = env.render(view, ValueMap::new()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert!(error.message.contains(message), "{error:?}");
        assert!(error.chain.iter().any(|frame| frame.name == tag));
    }
}

#[test]
fn slot_text_only_reads_captured_slots() {
    let views = MemoryLoader::new().view(
        "page",
        concat!(
            r#"<x-badge-green :title="title" />|"#,
            r#"<x-badge-green :title="title"><x-slot:title><b>{{ title }}</b></x-slot:title></x-badge-green>"#,
        ),
    );
    let env = Environment::builder(views)
        .component_prefix("badge", |_, _, context, out| {
            out.raw(&context.slots().text("title"))?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    let data = ValueMap::from_iter([("title".into(), Value::string("<user>"))]);
    assert_eq!(env.render("page", data).unwrap(), "|<b>&lt;user&gt;</b>");
}

#[test]
fn dynamic_prefix_handlers_receive_only_component_tag_names() {
    let views = MemoryLoader::new().view("page", r#"<x-dynamic-component :component="name" />"#);
    let env = Environment::builder(views)
        .component_prefix("icon", |_, suffix, _, out| {
            out.raw(suffix)?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    let data = |name| ValueMap::from_iter([("name".into(), Value::string(name))]);
    assert_eq!(
        env.render("page", data("icon-two_tone.2")).unwrap(),
        "two_tone.2"
    );
    for name in ["icon-../bell", "icon-dark bell", "icon-é"] {
        assert!(env.render("page", data(name)).is_err(), "{name}");
    }
}
