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
        .unwrap()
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
        out.escaped(&context.request().environment)
    }
}

#[test]
fn extensions_read_supplied_request_facts_and_defaults() {
    let env = Environment::builder(
        MemoryLoader::new().view("page", "<x-probe />|<wire:probe />|@probe()"),
    )
    .tag_namespace("wire", "probe")
    .unwrap()
    .component(Probe::OXBLADE_COMPONENT)
    .component_prefix("probe", |_, _, context, out| {
        out.escaped(&context.request().environment)?;
        Ok(PrefixComponentRender::Direct)
    })
    .directive_fn("probe", |_, out, context| {
        out.escaped(&context.request().environment)
    })
    .unwrap()
    .build();
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        "production|production|production"
    );
    assert_eq!(
        env.render_component("probe", Default::default()).unwrap(),
        "production"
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

#[test]
fn namespace_tags_respect_the_same_lexical_contexts_as_x_tags() {
    let env = Environment::builder(MemoryLoader::new())
        .tag_namespace("wire", "package")
        .unwrap()
        .component_prefix("package", |_, _, _, out| {
            out.raw("rendered")?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    let render = |source: &str| env.render_str(source, Default::default()).unwrap();
    let check = |source: &str, expected: &str| {
        let as_x_tag = |text: &str| {
            text.replace("<wire:", "<x-package-")
                .replace("</wire:", "</x-package-")
        };
        assert_eq!(render(&as_x_tag(source)), as_x_tag(expected));
        assert_eq!(render(source), expected);
    };

    check(
        "@verbatim<wire:row><wire:leaf /></wire:row>@endverbatim",
        "<wire:row><wire:leaf /></wire:row>",
    );
    check(
        "before{{-- <wire:row /><wire:unclosed> --}}after",
        "beforeafter",
    );

    for element in ["script", "style"] {
        check(
            &format!("<{element}>@verbatim<wire:row />@endverbatim</{element}>"),
            &format!("<{element}><wire:row /></{element}>"),
        );
    }

    let script = r#"<script>const text = '<wire:row ?"value" />';</script>"#;
    let style = r#"<style>.sample::after { content: '<wire:row ?"value" />'; }</style>"#;
    check(script, script);
    check(style, style);

    check(
        "<script>const text = '<wire:row />';</script>",
        "<script>const text = 'rendered';</script>",
    );
    check(
        "<style>.sample::after { content: '<wire:row />'; }</style>",
        "<style>.sample::after { content: 'rendered'; }</style>",
    );
}

#[test]
fn unregistered_email_namespace_tags_are_preserved_byte_for_byte() {
    let source = "<svg:rect width=\"5\" />\r\n<o:p>text</o:p><v:shape id=\"shape\"></v:shape>";
    let loader = MemoryLoader::new().view("page", source);
    let default = Environment::builder(loader.clone()).build();
    let configured = Environment::builder(loader)
        .tag_namespace("wire", "package")
        .unwrap()
        .build();
    for env in [default, configured] {
        assert_eq!(env.render("page", Default::default()).unwrap(), source);
    }
}

#[test]
fn loader_default_hook_bypasses_legacy_cache_for_nondefault_config() {
    use oxblade::{
        compile::Program,
        error::Result,
        loader::{CompileConfig, Loader, Source},
        span::FileId,
    };
    use std::{cell::Cell, sync::Arc};

    #[derive(Clone, Copy)]
    struct Probe<'a>(&'a Cell<usize>);

    impl Loader for Probe<'_> {
        fn load(&self, name: &str) -> Result<Source> {
            Ok(Source::new(name, "<x-package-row />|<wire:row />"))
        }

        fn compile(
            &self,
            _: &Source,
            _: FileId,
            compile: &mut dyn FnMut() -> Result<Program>,
        ) -> Result<Arc<Program>> {
            self.0.set(self.0.get() + 1);
            compile().map(Arc::new)
        }
    }

    assert!(CompileConfig::default().is_default());
    let calls = Cell::new(0);
    let builder = || {
        Environment::builder(Probe(&calls)).component_prefix("package", |_, _, _, out| {
            out.raw("rendered")?;
            Ok(PrefixComponentRender::Direct)
        })
    };
    let render = |env: Environment<Probe<'_>>| env.render("page", Default::default()).unwrap();
    assert_eq!(render(builder().build()), "rendered|<wire:row />");
    assert_eq!(calls.get(), 1);
    assert_eq!(
        render(builder().tag_namespace("wire", "package").unwrap().build()),
        "rendered|rendered"
    );
    assert_eq!(
        render(builder().without_component_tags().build()),
        "<x-package-row />|<wire:row />"
    );
    assert_eq!(calls.get(), 1);
}
