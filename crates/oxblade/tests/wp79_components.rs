//! Component expansion must be warning-free in downstream crates.

#![deny(warnings)]

use oxblade::{
    Shape,
    engine::Environment,
    error::Result,
    extend::{ComponentContext, Output},
    loader::MemoryLoader,
};
use serde::Deserialize;

#[derive(Deserialize, Shape)]
struct Divider {}

#[oxblade::component("divider")]
impl Divider {
    fn render(&self, _: &ComponentContext<'_, '_>, out: &mut Output) -> Result<()> {
        out.raw("<hr>")
    }
}

#[derive(Deserialize, Shape)]
struct Badge {
    label: String,
}

#[oxblade::component("badge")]
impl Badge {}

#[test]
fn components_with_and_without_props_are_warning_free() -> Result<()> {
    let environment = Environment::builder(
        MemoryLoader::new()
            .view("page", r#"<x-divider /><x-badge label="Ready" />"#)
            .view("components.badge", "<b>{{ label }}</b>"),
    )
    .components([Divider::OXBLADE_COMPONENT, Badge::OXBLADE_COMPONENT])
    .build();

    assert_eq!(
        environment.render("page", Default::default())?,
        "<hr><b>Ready</b>"
    );
    Ok(())
}
