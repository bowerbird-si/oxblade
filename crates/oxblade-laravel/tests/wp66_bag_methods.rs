#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;

use laravel::{Application, testing::MakesConsoleRequests, view::view};
use oxblade::{
    check::Signature,
    error::{Error, ErrorKind},
    extend::AttributeBagMethod,
    shape::TypeDesc,
    value::Value,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};

fn wire_bag_method() -> AttributeBagMethod {
    AttributeBagMethod::new(
        "wire",
        Signature::new(vec![TypeDesc::String], TypeDesc::Html),
        |bag, args, ctx| {
            let name = args[0]
                .as_str()
                .ok_or_else(|| Error::new(ErrorKind::Render, "wire name must be a string", None))?;
            let key = format!("wire:{name}");
            let Some((found, value)) = bag
                .all()
                .iter()
                .find(|(k, _)| *k == &key || k.starts_with(&format!("{key}.")))
            else {
                return Ok(Value::html(""));
            };
            let html = ctx.render_entry(found, value)?;
            Ok(Value::html(html.as_str().to_owned()))
        },
    )
}

#[tokio::test]
async fn laravel_adapter_and_blade_check_support_registered_attribute_bag_methods() {
    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(views.join("components")).unwrap();
    fs::write(
        views.join("components/field.blade.html"),
        r#"<input {{ attributes.wire('model') }} {{ attributes.where_doesnt_start_with('wire:') }}>"#,
    )
    .unwrap();
    fs::write(
        views.join("page.blade.html"),
        r#"<x-field wire:model.live="email" id="e" />"#,
    )
    .unwrap();

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder
                        .attribute_bag_method(wire_bag_method())
                        .expect("valid attribute bag method registration")
                })
            }));
        })
        .create();

    let rendered = app
        .scope(async || view("page", ()).render().unwrap().into_string())
        .await;
    assert_eq!(rendered, r#"<input wire:model.live="email" id="e">"#);

    let ok = app.command("blade:check").await;
    ok.assert_successful();

    // Invalid argument type, named argument, and closure are rejected by blade:check.
    fs::write(
        views.join("components/field.blade.html"),
        r#"{{ attributes.wire(123) }}{{ attributes.wire(name: 'model') }}{{ attributes.wire(|x| x) }}"#,
    )
    .unwrap();
    let failed = app.command("blade:check").await;
    failed.assert_failed();
    failed.assert_output_contains("does not accept named arguments");
    failed.assert_output_contains("does not accept closure arguments");
}
