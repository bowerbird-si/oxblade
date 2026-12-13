#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    fs,
    sync::{Arc, Mutex},
};

use http_body_util::BodyExt as _;
use laravel::{
    Application,
    config::{Config, Env},
    foundation::ServiceProvider,
    http::{Request, Response},
    testing::{MakesConsoleRequests, MakesHttpRequests},
    view::{Html, view},
};
use oxblade::{
    Shape as _,
    engine::{FinalizedResponse, Limits, RenderBudget, RequestContext},
    error::{Error, ErrorKind},
    extend::{
        AttributeBagMethod, MarkedResponse, PrefixComponentOptions, PrefixComponentRender,
        Signature, StructuralRender,
    },
    region::{RegionSelection, RegionState, Registration},
    shape::{Direction, TypeDesc, TypeRegistry},
    value::{Value, ValueMap},
};
use oxblade_laravel::{
    Abilities, BladeEngine, BladeServiceProvider, RecordedView, RenderedView,
    check_region_selection, pagination::PaginationRuntime, register_blade_extensions,
    remint_region_selection, render_region_marked_with_request,
    render_region_marked_with_request_and_values, render_region_response_with_request,
    render_region_response_with_request_and_values, render_region_with_request,
    render_region_with_request_and_values, render_view_marked_with_request,
    render_view_marked_with_request_and_values, render_view_with_request,
    render_view_with_request_and_values, warm,
};

struct ExtensionProvider {
    captured_selection: Arc<Mutex<Option<RegionSelection>>>,
    saw_namespace: Arc<Mutex<bool>>,
}

impl ServiceProvider for ExtensionProvider {
    fn config(&self, config: &mut Config, _env: &Env) {
        let captured_selection = Arc::clone(&self.captured_selection);
        let saw_namespace = Arc::clone(&self.saw_namespace);
        register_blade_extensions(config, move |builder, _| {
            let captured_selection = Arc::clone(&captured_selection);
            let saw_namespace = Arc::clone(&saw_namespace);
            let bag_method = AttributeBagMethod::new(
                "wire",
                Signature::new(vec![TypeDesc::String], TypeDesc::Html),
                |bag, args, ctx| {
                    let name = args[0].as_str().ok_or_else(|| {
                        Error::new(ErrorKind::Render, "wire name must be a string", None)
                    })?;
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
            );
            let builder = builder
                .attribute_bag_method(bag_method)
                .unwrap()
                .tag_namespace("livewire", "livewire")
                .unwrap()
                .precompiler_with_context_and_registration(
                    Registration::new("minimal.precompiler", "1"),
                    move |source, ctx| {
                        if ctx.tag_namespaces().iter().any(|(ns, _)| ns == "livewire") {
                            *saw_namespace.lock().unwrap() = true;
                        }
                        source.to_owned()
                    },
                )
                .component_prefix_with_options(
                    "livewire",
                    PrefixComponentOptions::default(),
                    |name, _slot, _cx, out| {
                        out.raw("[livewire:")?;
                        out.escaped(name)?;
                        out.raw("]")?;
                        Ok(PrefixComponentRender::Direct)
                    },
                )
                .region_view("page")
                .region_fn(
                    "island",
                    "endisland",
                    Registration::new("minimal.region", "1"),
                    move |region| {
                        if let Some(selection) = region.bound_selection() {
                            *captured_selection.lock().unwrap() = Some(selection.clone());
                        }
                        let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
                        region.out().write_marked(body)
                    },
                )
                .unwrap();

            #[cfg(feature = "structural")]
            let builder = builder
                .structural_instrumentation(
                    oxblade::extend::StructuralInstrumentation::new(Registration::new(
                        "minimal.structural",
                        "1",
                    ))
                    .markers(
                        "<!--[if BLOCK]><![endif]-->",
                        "<!--[if ENDBLOCK]><![endif]-->",
                    ),
                )
                .unwrap();

            builder
        });
    }
}

struct DummyPaginationRuntime;

impl<'a> PaginationRuntime<'a> for DummyPaginationRuntime {
    fn render_links(&self, name: &str, _data: ValueMap<'a>) -> oxblade::error::Result<String> {
        Ok(format!("<nav>{name}</nav>"))
    }
}

async fn recorded_page(request: Request) -> RecordedView {
    RecordedView::new(view("page", ()), &request)
}

async fn response_text(mut response: Response) -> String {
    let bytes = std::mem::take(response.body_mut())
        .collect()
        .await
        .unwrap()
        .to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn finalized_text(response: FinalizedResponse) -> String {
    String::from_utf8(response.into_response_bytes()).unwrap()
}

#[tokio::test]
async fn minimal_and_structural_adapter_surface_works_without_default_features() {
    let mut registry = TypeRegistry::default();
    let shape = Abilities::describe(&mut registry, Direction::Serialize);
    assert!(matches!(shape, TypeDesc::Ref(_)));

    let pagination = DummyPaginationRuntime;
    let rendered_links = pagination
        .render_links_value("pagination::default", ValueMap::new())
        .unwrap();
    assert_eq!(
        rendered_links.display().unwrap(),
        "<nav>pagination::default</nav>"
    );

    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(views.join("components")).unwrap();
    fs::write(
        views.join("components/field.blade.html"),
        r#"<input {{ attributes.wire('model') }}>"#,
    )
    .unwrap();
    fs::write(
        views.join("page.blade.html"),
        r#"<x-field wire:model="email" /><livewire:counter />[{{ outer ?? 'outer' }}]@island<span>@if(true){{ label ?? 'base' }}@endif</span>@endisland"#,
    )
    .unwrap();

    let captured_selection = Arc::new(Mutex::new(None));
    let saw_namespace = Arc::new(Mutex::new(false));
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(ExtensionProvider {
                captured_selection: Arc::clone(&captured_selection),
                saw_namespace: Arc::clone(&saw_namespace),
            });
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/page", recorded_page);
            });
        })
        .create();

    let http = app.get("/page").await;
    http.assert_ok();
    assert_eq!(
        http.text(),
        r#"<input wire:model="email">[livewire:livewire-counter][outer]<span>base</span>"#
    );
    assert!(*saw_namespace.lock().unwrap());

    app.command("blade:cache").await.assert_successful();

    app.scope(async || {
        warm().unwrap();

        let budget = RenderBudget::new(Limits::default())
            .with_extension(StructuralRender::new().markers(true));
        let request = RequestContext::default().with_budget(budget.clone());

        let plain = render_view_with_request(&view("page", ()), &request).unwrap();
        assert_eq!(
            plain,
            RenderedView::Html(Html::raw(
                r#"<input wire:model="email">[livewire:livewire-counter][outer]<span>base</span>"#
            ))
        );

        let mut extra = ValueMap::new();
        extra.insert("outer".into(), Value::string("override"));
        let plain_with_values =
            render_view_with_request_and_values(&view("page", ()), &request, extra).unwrap();
        assert_eq!(
            plain_with_values,
            RenderedView::Html(Html::raw(
                r#"<input wire:model="email">[livewire:livewire-counter][override]<span>base</span>"#
            ))
        );

        let marked = render_view_marked_with_request(&view("page", ()), &request).unwrap();
        let mut response = MarkedResponse::new(&budget);
        response.write_marked(marked).unwrap();
        let finalized: FinalizedResponse = response.into_response();
        let text = finalized_text(finalized);
        assert!(text.contains(r#"<input wire:model="email">"#));
        #[cfg(feature = "structural")]
        assert!(text.contains("<!--[if BLOCK]><![endif]-->"));

        let mut extra = ValueMap::new();
        extra.insert("outer".into(), Value::string("marked"));
        let marked_with_values =
            render_view_marked_with_request_and_values(&view("page", ()), &request, extra).unwrap();
        let mut response = MarkedResponse::new(&budget);
        response.write_marked(marked_with_values).unwrap();
        assert!(finalized_text(response.into_response()).contains("[marked]"));

        let selection = captured_selection.lock().unwrap().clone().unwrap();
        check_region_selection(&selection).unwrap();
        let descriptor = selection.descriptor().unwrap();
        let reminted = remint_region_selection(&descriptor).unwrap();

        let region =
            render_region_with_request(&reminted, &RegionState::default(), &request).unwrap();
        assert_eq!(region, RenderedView::Html(Html::raw("<span>base</span>")));

        let mut extra = ValueMap::new();
        extra.insert("label".into(), Value::string("region-val"));
        let region_values = render_region_with_request_and_values(
            &reminted,
            &RegionState::default(),
            &request,
            extra,
        )
        .unwrap();
        assert_eq!(
            region_values,
            RenderedView::Html(Html::raw("<span>region-val</span>"))
        );

        let expected_region = |label: &str| {
            #[cfg(feature = "structural")]
            {
                format!("<span><!--[if BLOCK]><![endif]-->{label}<!--[if ENDBLOCK]><![endif]--></span>")
            }
            #[cfg(not(feature = "structural"))]
            {
                format!("<span>{label}</span>")
            }
        };

        let region_marked =
            render_region_marked_with_request(&reminted, &RegionState::default(), &request)
                .unwrap();
        let mut response = MarkedResponse::new(&budget);
        response.write_marked(region_marked).unwrap();
        assert_eq!(
            finalized_text(response.into_response()),
            expected_region("base")
        );

        let mut extra = ValueMap::new();
        extra.insert("label".into(), Value::string("region-marked"));
        let region_marked_values = render_region_marked_with_request_and_values(
            &reminted,
            &RegionState::default(),
            &request,
            extra,
        )
        .unwrap();
        let mut response = MarkedResponse::new(&budget);
        response.write_marked(region_marked_values).unwrap();
        assert_eq!(
            finalized_text(response.into_response()),
            expected_region("region-marked")
        );

        let region_resp =
            render_region_response_with_request(&reminted, &RegionState::default(), &request)
                .unwrap();
        assert_eq!(response_text(region_resp).await, expected_region("base"));

        let mut extra = ValueMap::new();
        extra.insert("label".into(), Value::string("region-resp"));
        let region_resp_values = render_region_response_with_request_and_values(
            &reminted,
            &RegionState::default(),
            &request,
            extra,
        )
        .unwrap();
        assert_eq!(
            response_text(region_resp_values).await,
            expected_region("region-resp")
        );
    })
    .await;
}
