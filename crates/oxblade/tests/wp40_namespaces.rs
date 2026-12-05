#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options, RequestContext},
    error::ErrorKind,
    extend::PrefixComponentRender,
    loader::MemoryLoader,
    value::{Value, ValueMap},
};

#[test]
fn namespaced_tags_use_the_same_prefix_handler_and_slots() {
    let source = concat!(
        r#"<oxwire:counter :count="5" class="wide">"#,
        r#"<x-slot:title class="heading">Title {{ input }}</x-slot:title> Body "#,
        "</oxwire:counter>\n",
        r#"<oxwire:direct :title="input" />"#,
    );
    let env = Environment::builder(MemoryLoader::new().view(
        "panel",
        "{{ count }}|{{ attributes }}|{{ title.attributes }}|{{ title }}|{{ slot }}",
    ))
    .tag_namespace("oxwire", "package-counter")
    .unwrap()
    .component_prefix("package-counter", |name, suffix, context, out| {
        if suffix == "direct" {
            assert_eq!(name, "package-counter-direct");
            out.escaped(&context.data()["title"].display()?)?;
            return Ok(PrefixComponentRender::Direct);
        }
        assert_eq!((name, suffix), ("package-counter-counter", "counter"));
        assert!(matches!(context.data().get("count"), Some(Value::Int(5))));
        assert!(context.attributes().has(&["class", "count"]));
        assert_eq!(context.slots().text("title"), "Title &lt;user&gt;");
        assert_eq!(context.slots().text("slot"), "Body");
        Ok(PrefixComponentRender::View("panel".into()))
    })
    .build();

    let render = |source| {
        env.render_str(
            source,
            ValueMap::from_iter([("input".into(), Value::string("<user>"))]),
        )
        .unwrap()
    };
    let equivalent = source.replace("oxwire:", "x-package-counter-");
    assert_eq!(
        render(&equivalent),
        r#"5|count="5" class="wide"|class="heading"|Title &lt;user&gt;|Body&lt;user&gt;"#
    );
    assert_eq!(render(source), render(&equivalent));
}

#[test]
fn namespaced_closing_tags_match_the_original_spelling() {
    let env = Environment::builder(MemoryLoader::new())
        .tag_namespace("oxwire", "wire")
        .unwrap()
        .tag_namespace("other", "wire")
        .unwrap()
        .component_prefix("wire", |_, _, context, out| {
            out.raw("[")?;
            out.raw(&context.slots().text("slot"))?;
            out.raw("]")?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    assert_eq!(
        env.render_str(
            "<oxwire:row><other:row><oxwire:row /></other:row></oxwire:row>",
            Default::default(),
        )
        .unwrap(),
        "[[[]]]"
    );
    for source in [
        "<oxwire:row></other:row>",
        "<oxwire:row></oxwire:another>",
        "<oxwire:row></x-wire-row>",
        "<x-wire-row></oxwire:row>",
        "<oxwire:row><other:row></oxwire:row></other:row>",
        "<oxwire:row>",
        "</oxwire:row>",
    ] {
        let error = env.render_str(source, Default::default()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Parse, "{source}");
        assert!(error.span.is_some(), "{source}");
    }
    let missing = env
        .render_str("<oxwire:row>", Default::default())
        .unwrap_err();
    assert!(missing.message.contains("</oxwire:row>"));
}

#[test]
fn namespace_registration_is_opt_in_and_reserves_blade_spellings() {
    let source = "<oxwire:counter />|<foreign:counter />|<oxwire:/>";
    let views = MemoryLoader::new().view("page", source);
    let render = |env: Environment<MemoryLoader>| env.render("page", Default::default()).unwrap();
    assert_eq!(render(Environment::builder(views.clone()).build()), source);
    let builder = || Environment::builder(views.clone());
    for name in ["x", "x-shadow", "", "two:words", "?php", "two words"] {
        let Err(error) = builder().tag_namespace(name, "wire") else {
            panic!("accepted invalid namespace {name:?}");
        };
        assert_eq!(error.kind, ErrorKind::Compile);
        assert!(error.message.contains("tag namespace"));
    }
    assert!(builder().tag_namespace("oxwire", "").is_err());
    let configured = || {
        builder()
            .tag_namespace("oxwire", "first")
            .unwrap()
            .tag_namespace("oxwire", "wire")
            .unwrap()
            .component_prefix("wire", |_, _, _, out| {
                out.raw("rendered")?;
                Ok(PrefixComponentRender::Direct)
            })
    };
    assert_eq!(
        render(configured().build()),
        "rendered|<foreign:counter />|<oxwire:/>"
    );
    assert_eq!(
        render(configured().without_component_tags().build()),
        source
    );
}

#[test]
fn component_namespace_obeys_render_limits() {
    let env = Environment::builder(MemoryLoader::new().view("page", "<oxwire:recur />"))
        .options(Options {
            limits: Limits {
                depth: 3,
                output: 16,
                ..Limits::default()
            },
            ..Options::default()
        })
        .tag_namespace("oxwire", "wire")
        .unwrap()
        .component_prefix("wire", |_, suffix, _, out| {
            if suffix == "recur" {
                return Ok(PrefixComponentRender::View("page".into()));
            }
            let _ = out.raw("larger than the render budget");
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    let assert_limit = |left: &str, right: &str| {
        let error = env.render_str(left, Default::default()).unwrap_err();
        let other = env.render_str(right, Default::default()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert_eq!(error.kind, other.kind);
        assert_eq!(error.message, other.message);
    };
    assert_limit("<oxwire:recur />", "<x-wire-recur />");
    assert_limit("<oxwire:big />", "<x-wire-big />");
}

#[test]
fn generated_tags_keep_their_attributes_and_closing_names() {
    let env = Environment::builder(MemoryLoader::new())
        .tag_namespace("oxwire", "wire")
        .unwrap()
        .directive(
            "counter",
            r#"<oxwire:counter :count="{0}">body</oxwire:counter>"#,
        )
        .component_prefix("wire", |_, _, cx, out| {
            out.escaped(&cx.data()["count"].display()?)?;
            out.raw(&cx.slots().text("slot"))?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    assert_eq!(
        env.render_str("@counter(5)", Default::default()).unwrap(),
        "5body"
    );
}

#[derive(serde::Deserialize, oxblade::Shape)]
struct Probe {
    #[serde(default)]
    label: String,
}

#[oxblade::component("probe")]
impl Probe {
    fn render(
        &self,
        context: &oxblade::extend::ComponentContext<'_, '_>,
        out: &mut oxblade::extend::Output,
    ) -> oxblade::error::Result<()> {
        out.escaped(&self.label)?;
        out.escaped(
            context
                .request()
                .map_or("absent", |request| &request.environment),
        )
    }
}

#[test]
fn extensions_distinguish_explicit_request_facts_from_defaults() {
    let env = Environment::builder(
        MemoryLoader::new().view("page", "<x-probe />|<wire:probe />|@probe()"),
    )
    .tag_namespace("wire", "probe")
    .unwrap()
    .component(Probe::OXBLADE_COMPONENT)
    .component_prefix("probe", |_, _, context, out| {
        out.escaped(
            context
                .request()
                .map_or("absent", |request| &request.environment),
        )?;
        Ok(PrefixComponentRender::Direct)
    })
    .directive_fn("probe", |_, out, context| {
        assert_eq!(
            context
                .request_context()
                .unwrap_or(context.request())
                .environment,
            context.request().environment,
        );
        out.escaped(
            context
                .request_context()
                .map_or("absent", |request| &request.environment),
        )
    })
    .build();
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        "absent|absent|absent"
    );
    assert_eq!(
        env.render_component("probe", Default::default()).unwrap(),
        "absent"
    );
    let request = RequestContext {
        environment: "testing".into(),
        ..RequestContext::default()
    };
    assert_eq!(
        env.render_layers("page", [], &request, None).unwrap(),
        "testing|testing|testing"
    );
    assert_eq!(
        env.render_layers("page", [], &RequestContext::default(), None)
            .unwrap(),
        "production|production|production",
    );
}
