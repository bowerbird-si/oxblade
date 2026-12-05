#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;

use laravel::{
    Application,
    config::{Config, Env},
    foundation::ServiceProvider,
    testing::MakesConsoleRequests,
    view::view,
};
use oxblade::{
    check::Scope,
    region::{Region, Registration},
    shape::TypeDesc,
    value::{Value, ValueMap},
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider, register_blade_extensions};

struct Package;

fn package_region(region: &mut Region<'_, '_>) -> oxblade::error::Result<()> {
    assert!(region.selection().is_some());
    let capture = region.render_body_plain(ValueMap::from([(
        "package_data".into(),
        Value::string("package"),
    )]))?;
    region.out().write_body(capture)
}

impl ServiceProvider for Package {
    fn config(&self, config: &mut Config, _: &Env) {
        register_blade_extensions(config, |builder, _| {
            builder
                .region_view("page")
                .region_fn(
                    "pkg",
                    "endpkg",
                    Registration {
                        id: "fixture.pkg",
                        version: "1",
                    },
                    package_region,
                )
                .unwrap()
                .region_scope(
                    "pkg",
                    Scope::from([("package_data".into(), TypeDesc::String)]),
                )
        });
    }
}

#[tokio::test]
async fn package_snapshot_and_laravel_registrations_survive_precompile() {
    let dir = tempfile::tempdir().unwrap();
    let views = dir.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(
        views.join("page.blade.html"),
        "@pkg(){{ package_data }}@endpkg\n@app()<b>app</b>@endapp",
    )
    .unwrap();
    let app = Application::configure()
        .for_testing(dir.path())
        .with_providers(|providers| {
            providers.add(Package);
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().region_fn(
                    "app",
                    "endapp",
                    Registration {
                        id: "fixture.app",
                        version: "1",
                    },
                    |region| {
                        let capture = region.render_body_plain(ValueMap::new())?;
                        region.out().write_body(capture)
                    },
                )
            }));
        })
        .create();
    app.command("blade:cache").await.assert_successful();
    app.command("blade:check").await.assert_successful();
    app.scope(async || {
        assert_eq!(
            view("page", ()).render().unwrap().into_string(),
            "package<b>app</b>"
        );
    })
    .await;
}
