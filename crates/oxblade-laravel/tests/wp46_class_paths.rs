#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;

use laravel::{Application, testing::MakesConsoleRequests, view::view};
use oxblade::{
    render::components::{
        ClassComponent, ComponentContext, ComponentRegistration, ComponentRender, Output, construct,
    },
    value::{Value, ValueMap},
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use serde::Deserialize;

#[derive(Deserialize, oxblade::Shape)]
struct Manual {}

impl ClassComponent for Manual {
    fn fields<'a>(&self) -> oxblade::error::Result<ValueMap<'a>> {
        Ok(ValueMap::new())
    }

    fn methods() -> &'static [&'static str] {
        &["manual_label"]
    }

    fn call<'a>(&self, _: &str, _: &[Value<'a>]) -> oxblade::error::Result<Value<'a>> {
        Ok(Value::string("manual"))
    }

    fn render(
        &self,
        _: &ComponentContext<'_, '_>,
        _: &mut Output,
    ) -> oxblade::error::Result<ComponentRender> {
        Ok(ComponentRender::View("components.manual".into()))
    }
}

const MANUAL: ComponentRegistration = ComponentRegistration {
    name: "manual",
    fields: <Manual as oxblade::Shape>::deserialize_shape,
    construct: construct::<Manual>,
};

#[derive(Deserialize, oxblade::Shape)]
struct Known {
    value: Option<String>,
}

#[oxblade::component("known")]
impl Known {
    #[expose]
    fn label(&self) -> &str {
        self.value.as_deref().unwrap_or("known")
    }
}

#[tokio::test]
async fn runtime_class_and_dynamic_tag_edges_are_unchecked_but_not_ordinary_includes() {
    let dir = tempfile::tempdir().unwrap();
    let views = dir.path().join("resources/views");
    fs::create_dir_all(views.join("components")).unwrap();
    fs::write(
        views.join("components/manual.blade.html"),
        "@include('manual-fragment')",
    )
    .unwrap();
    fs::write(
        views.join("manual-fragment.blade.html"),
        "@props(size = 2){{ manual_label() }}",
    )
    .unwrap();
    fs::write(views.join("components/known.blade.html"), "{{ label() }}").unwrap();
    fs::write(
        views.join("page.blade.html"),
        "@let(tag = 'manual')<x-dynamic-component :component=\"tag\" /><x-known-alias />",
    )
    .unwrap();
    let app = Application::configure()
        .for_testing(dir.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder
                        .components([MANUAL, Known::OXBLADE_COMPONENT])
                        .alias_component("known", "known-alias")
                })
            }));
        })
        .create();
    assert_eq!(
        app.scope(async || view("page", ()).render().unwrap().into_string())
            .await,
        "manualknown",
    );
    let command = app.command("blade:check").await;
    command.assert_successful();
    command.assert_output_contains("dynamic-component");
    command.assert_output_contains("runtime-component-call");

    fs::write(
        views.join("ordinary.blade.html"),
        "@include('components.manual')",
    )
    .unwrap();
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("unknown helper `manual_label`");

    fs::remove_file(views.join("ordinary.blade.html")).unwrap();
    fs::write(
        views.join("manual-fragment.blade.html"),
        "{{ todo('pending') }}",
    )
    .unwrap();
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("migration-todo");
}

#[tokio::test]
async fn isolated_include_does_not_inherit_class_callables() {
    let dir = tempfile::tempdir().unwrap();
    let views = dir.path().join("resources/views");
    fs::create_dir_all(views.join("components")).unwrap();
    fs::write(
        views.join("components/known.blade.html"),
        "@includeIsolated('detached')",
    )
    .unwrap();
    fs::write(views.join("detached.blade.html"), "{{ label() }}").unwrap();
    fs::write(views.join("page.blade.html"), "<x-known />").unwrap();
    let app = Application::configure()
        .for_testing(dir.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| builder.component(Known::OXBLADE_COMPONENT))
            }));
        })
        .create();
    assert!(app.scope(async || view("page", ()).render().is_err()).await);
    let command = app.command("blade:check").await;
    command.assert_failed();
    command.assert_output_contains("unknown helper `label`");
}
