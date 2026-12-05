#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::Environment,
    error::Result,
    loader::{Loader, MemoryLoader, Source},
};

const A: &str = "@once()<b>A</b>@endonce";
const B: &str = "<b>B</b>";

struct SharedDiagnosticName;

impl Loader for SharedDiagnosticName {
    fn load(&self, name: &str) -> Result<Source> {
        Ok(match name {
            "page" => Source::new("page", "@include('a')@include('b')@include('a-again')"),
            "b" => Source::new("same", B),
            _ => Source::new("same", A),
        })
    }
}

#[test]
fn same_name_distinct_sources_render_and_returning_source_keeps_once_identity() {
    for with_transforms in [false, true] {
        let builder = Environment::builder(SharedDiagnosticName);
        let builder = if with_transforms {
            builder.prepare_source(str::to_owned)
        } else {
            builder
        };
        assert_eq!(
            builder.build().render("page", Default::default()).unwrap(),
            "<b>A</b><b>B</b>"
        );
    }
}

#[derive(serde::Deserialize, oxblade::Shape)]
struct Generated {
    visible: bool,
}

#[oxblade::component("generated")]
impl Generated {
    fn should_render(&self) -> bool {
        self.visible
    }

    fn template() -> &'static str {
        A
    }
}

#[test]
fn generated_component_and_loader_view_can_share_a_diagnostic_name() {
    let env = Environment::builder(MemoryLoader::new().view("<component generated>", B))
        .component(Generated::OXBLADE_COMPONENT)
        .build();
    assert_eq!(
        env.render_str(
            r#"<x-generated :visible="true"/>@include('<component generated>')<x-generated :visible="true"/>"#,
            Default::default()
        )
        .unwrap(),
        "<b>A</b><b>B</b>"
    );
}

#[test]
fn render_str_can_include_a_distinct_source_named_inline() {
    let env = Environment::builder(MemoryLoader::new().view("<inline>", B)).build();
    assert_eq!(
        env.render_str("inline @include('<inline>')", Default::default())
            .unwrap(),
        "inline <b>B</b>"
    );
}
