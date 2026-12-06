//! Re-mint a trusted descriptor in a fresh Laravel application.
#![allow(clippy::unwrap_used)]

use std::{
    error::Error as _,
    fs,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use laravel::{
    Application,
    view::{Engine, Html, Template, TemplateError, view},
};
use oxblade::{
    engine::{Limits, RenderBudget, RequestContext, SharedBudget},
    error::{Error, ErrorKind, LimitKind},
    region::{RegionMode, RegionSelection, RegionState, Registration, SelectionDescriptor},
    value::Value,
};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider, RenderedView, check_region_selection,
    check_region_selection_with_budget, remint_region_selection,
    remint_region_selection_with_budget, render_region_with_request, render_view_with_request,
    warm,
};

const SOURCE: &str = "{{ probe() }}@piece(probe())<b>selected</b>@endpiece";

#[derive(Clone, Default)]
struct Fixture {
    calls: Arc<AtomicUsize>,
    regions: Arc<AtomicUsize>,
    preparations: Arc<AtomicUsize>,
    saved: Arc<Mutex<Option<RegionSelection>>>,
}

#[derive(Clone, Copy)]
struct Settings {
    catalogue: bool,
    version: &'static str,
    transformed: &'static str,
    work: usize,
    plain_text: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            catalogue: true,
            version: "1",
            transformed: "selected",
            work: 4096,
            plain_text: false,
        }
    }
}

impl Fixture {
    fn engine(&self, settings: Settings) -> BladeEngine {
        let calls = Arc::clone(&self.calls);
        let regions = Arc::clone(&self.regions);
        let saved = Arc::clone(&self.saved);
        let preparations = Arc::clone(&self.preparations);
        BladeEngine::new()
            .helper(
                "probe",
                Arc::new(move |_| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(Value::string(""))
                }),
            )
            .extend(move |builder| {
                let preparations = Arc::clone(&preparations);
                let builder = builder
                    .plain_text(settings.plain_text)
                    .work_limit(settings.work)
                    .prepare_source_with_registration(
                        Registration::new("test.prepare", "1"),
                        move |text| {
                            preparations.fetch_add(1, Ordering::Relaxed);
                            text.replace("selected", settings.transformed)
                        },
                    );
                if settings.catalogue {
                    builder.region_view("panel").region_view("other")
                } else {
                    builder
                }
            })
            .region_fn(
                "piece",
                "endpiece",
                Registration::new("test.piece", settings.version),
                move |region| {
                    regions.fetch_add(1, Ordering::Relaxed);
                    assert!(region.selection().unwrap().descriptor().is_none());
                    if region.mode() == RegionMode::Inline {
                        *saved.lock().unwrap() = region.bound_selection().cloned();
                        return Ok(());
                    }
                    if settings.plain_text {
                        return region.out().raw("<plain>");
                    }
                    let body = region.render_body_plain(Default::default())?;
                    region.out().write_body(body)
                },
            )
    }

    fn app(&self, root: &Path, settings: Settings) -> Application {
        let fixture = self.clone();
        Application::configure()
            .for_testing(root)
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(move |_| fixture.engine(settings)));
            })
            .create()
    }

    async fn save(&self, root: &Path, caller: &str, settings: Settings) -> RegionSelection {
        self.app(root, settings)
            .scope(async || {
                render_view_with_request(&view(caller, ()), &RequestContext::default()).unwrap();
                self.saved.lock().unwrap().take().unwrap()
            })
            .await
    }
}

fn views(root: &Path) -> std::path::PathBuf {
    let views = root.join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(views.join("panel.blade.html"), SOURCE).unwrap();
    fs::write(views.join("other.blade.html"), SOURCE).unwrap();
    fs::write(views.join("warmup.blade.html"), "").unwrap();
    fs::write(
        views.join("page.blade.html"),
        "{{ probe() }}@include('panel')",
    )
    .unwrap();
    views
}

fn warm_finder() {
    assert!(view("warmup", ()).render().unwrap().as_str().is_empty());
}

fn blade_error(error: &laravel::Error) -> &Error {
    error
        .downcast_ref::<TemplateError>()
        .unwrap()
        .source()
        .unwrap()
        .downcast_ref()
        .unwrap()
}

fn stale(error: laravel::Error) {
    let error = blade_error(&error);
    assert_eq!(error.kind, ErrorKind::Load);
    assert_eq!(error.message, "missing or stale region selection");
}

fn update(selection: &RegionSelection) -> laravel::Result<RenderedView> {
    render_region_with_request(
        selection,
        &RegionState::default(),
        &RequestContext::default(),
    )
}

#[tokio::test]
async fn round_trip_rebinds_root_or_include_without_executing_the_caller() {
    let root = tempfile::tempdir().unwrap();
    views(root.path());
    for (caller, calls) in [("panel", 1), ("page", 2)] {
        let fixture = Fixture::default();
        let original = fixture.save(root.path(), caller, Settings::default()).await;
        let descriptor = original.descriptor().unwrap();
        let bytes = descriptor.to_bytes();
        let decoded = SelectionDescriptor::from_trusted_bytes(&bytes).unwrap();
        assert_eq!(decoded, descriptor);
        assert_eq!(decoded.to_bytes(), bytes);
        fixture
            .app(root.path(), Settings::default())
            .scope(async || {
                stale(update(&original).unwrap_err());
                stale(remint_region_selection(&decoded).unwrap_err());
                warm_finder();
                let rebound = remint_region_selection(&decoded).unwrap();
                assert_ne!(rebound, original);
                assert_eq!(rebound.descriptor().unwrap(), decoded);
                assert_eq!(fixture.calls.load(Ordering::Relaxed), calls);
                assert_eq!(fixture.regions.load(Ordering::Relaxed), 1);
                assert_eq!(
                    update(&rebound).unwrap(),
                    RenderedView::Html(Html::raw("<b>selected</b>"))
                );
                assert_eq!(fixture.calls.load(Ordering::Relaxed), calls);
                assert_eq!(fixture.regions.load(Ordering::Relaxed), 2);
            })
            .await;
    }
}

#[tokio::test]
async fn remint_preserves_plain_text_output() {
    let root = tempfile::tempdir().unwrap();
    views(root.path());
    let fixture = Fixture::default();
    let settings = Settings {
        plain_text: true,
        ..Default::default()
    };
    let descriptor = fixture
        .save(root.path(), "panel", settings)
        .await
        .descriptor()
        .unwrap();
    fixture
        .app(root.path(), settings)
        .scope(async || {
            warm_finder();
            let reminted = remint_region_selection(&descriptor).unwrap();
            assert!(reminted.is_plain_text());
            assert_eq!(
                update(&reminted).unwrap(),
                RenderedView::PlainText("<plain>".into())
            );
        })
        .await;
}

#[tokio::test]
async fn rejects_source_preparation_configuration_catalogue_and_registration_mismatches() {
    let root = tempfile::tempdir().unwrap();
    let path = views(root.path()).join("panel.blade.html");
    let fixture = Fixture::default();
    let original = fixture
        .save(root.path(), "panel", Settings::default())
        .await;
    let descriptor = original.descriptor().unwrap();
    for settings in [
        Settings {
            version: "2",
            ..Default::default()
        },
        Settings {
            catalogue: false,
            ..Default::default()
        },
        Settings {
            transformed: "modified",
            ..Default::default()
        },
        Settings {
            plain_text: true,
            ..Default::default()
        },
    ] {
        fixture
            .app(root.path(), settings)
            .scope(async || {
                warm_finder();
                stale(remint_region_selection(&descriptor).unwrap_err());
            })
            .await;
    }
    fixture
        .app(root.path(), Settings::default())
        .scope(async || {
            warm_finder();
            fs::remove_file(&path).unwrap();
            stale(remint_region_selection(&descriptor).unwrap_err());
            fs::write(&path, format!("{SOURCE} changed")).unwrap();
            stale(remint_region_selection(&descriptor).unwrap_err());
        })
        .await;
    stale(remint_region_selection(&descriptor).unwrap_err());
    Application::configure()
        .for_testing(root.path())
        .create()
        .scope(async || {
            stale(remint_region_selection(&descriptor).unwrap_err());
        })
        .await;
    struct Replacement;
    impl Engine for Replacement {
        fn render(&self, _: &Template<'_>) -> laravel::Result<Html> {
            panic!("a replacement engine must never see the descriptor or caller");
        }
    }
    Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let fixture = fixture.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                fixture.engine(Settings::default())
            }));
        })
        .with_views(|views, _| {
            views.engine("blade.html", Replacement);
        })
        .create()
        .scope(async || stale(remint_region_selection(&descriptor).unwrap_err()))
        .await;
    assert_eq!(fixture.regions.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn charges_shared_and_configured_budgets_before_compilation() {
    let root = tempfile::tempdir().unwrap();
    let path = views(root.path()).join("panel.blade.html");
    let fixture = Fixture::default();
    let descriptor = fixture
        .save(root.path(), "panel", Settings::default())
        .await
        .descriptor()
        .unwrap();
    fixture
        .app(root.path(), Settings::default())
        .scope(async || {
            warm_finder();
            let shared = SharedBudget::new(Limits::default()).with_work_limit(4096);
            let budget = RenderBudget::from_shared(&shared);
            let (work, expansion) = (budget.remaining_work(), budget.remaining_expansion());
            remint_region_selection_with_budget(&descriptor, &budget).unwrap();
            assert_eq!(budget.remaining_expansion() + 1, expansion);
            assert!(budget.remaining_work() + SOURCE.len() <= work);
            assert_eq!(
                RenderBudget::from_shared(&shared).remaining_work(),
                budget.remaining_work()
            );

            let preparation_count = fixture.preparations.load(Ordering::Relaxed);
            let budget = budget.with_work_limit(1 + "panel".len() + path.to_string_lossy().len());
            let error = remint_region_selection_with_budget(&descriptor, &budget).unwrap_err();
            assert_eq!(blade_error(&error).limit_kind(), Some(LimitKind::Work));
            assert_eq!(budget.remaining_expansion() + 2, expansion);
            assert_eq!(
                fixture.preparations.load(Ordering::Relaxed),
                preparation_count
            );
        })
        .await;
    let settings = Settings {
        work: 32,
        ..Default::default()
    };
    fixture
        .app(root.path(), settings)
        .scope(async || {
            warm_finder();
            let error = remint_region_selection(&descriptor).unwrap_err();
            assert_eq!(blade_error(&error).limit_kind(), Some(LimitKind::Work));
        })
        .await;
    assert_eq!(fixture.regions.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn preflight_checks_live_selection_before_actions_without_running_the_caller() {
    let root = tempfile::tempdir().unwrap();
    let path = views(root.path()).join("panel.blade.html");
    let fixture = Fixture::default();
    fixture
        .app(root.path(), Settings::default())
        .scope(async || {
            render_view_with_request(&view("panel", ()), &RequestContext::default()).unwrap();
            let selection = fixture.saved.lock().unwrap().take().unwrap();
            let budget = RenderBudget::new(Limits::default()).with_work_limit(4096);
            let work = budget.remaining_work();
            let expansion = budget.remaining_expansion();
            check_region_selection_with_budget(&selection, &budget).unwrap();
            assert_eq!(budget.remaining_expansion() + 1, expansion);
            assert!(budget.remaining_work() + SOURCE.len() <= work);
            assert_eq!(fixture.calls.load(Ordering::Relaxed), 1);
            assert_eq!(fixture.regions.load(Ordering::Relaxed), 1);

            fs::write(&path, SOURCE.replace("selected", "edited")).unwrap();
            stale(check_region_selection(&selection).unwrap_err());
            // Rendering independently rejects an edit made after a successful check.
            stale(update(&selection).unwrap_err());
            assert_eq!(fixture.calls.load(Ordering::Relaxed), 1);
            assert_eq!(fixture.regions.load(Ordering::Relaxed), 1);
        })
        .await;
}

#[tokio::test]
async fn preflight_never_dispatches_a_higher_priority_engine() {
    struct OtherEngine(Arc<AtomicUsize>);
    impl Engine for OtherEngine {
        fn render(&self, _: &Template<'_>) -> laravel::Result<Html> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Html::raw(""))
        }
    }

    let root = tempfile::tempdir().unwrap();
    let views = views(root.path());
    let overrides = views.join("vendor/oxblade-internal-finder");
    fs::create_dir_all(&overrides).unwrap();
    fs::write(overrides.join("borrow.review"), "replacement").unwrap();
    let fixture = Fixture::default();
    let original = fixture
        .save(root.path(), "panel", Settings::default())
        .await;
    let descriptor = original.descriptor().unwrap();
    let engine_calls = Arc::new(AtomicUsize::new(0));
    Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let fixture = fixture.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                fixture.engine(Settings::default())
            }));
        })
        .with_views({
            let engine_calls = engine_calls.clone();
            move |views, _| {
                views
                    .namespace("oxblade-internal-finder", overrides)
                    .engine("review", OtherEngine(engine_calls));
            }
        })
        .create()
        .scope(async || {
            stale(remint_region_selection(&descriptor).unwrap_err());
            stale(check_region_selection(&original).unwrap_err());
            warm_finder();
            let rebound = remint_region_selection(&descriptor).unwrap();
            check_region_selection(&rebound).unwrap();
            assert_eq!(engine_calls.load(Ordering::Relaxed), 0);
            assert_eq!(fixture.calls.load(Ordering::Relaxed), 1);
        })
        .await;
}

#[tokio::test]
async fn bounds_grown_files_before_utf8_validation_and_source_preparation() {
    let root = tempfile::tempdir().unwrap();
    let path = views(root.path()).join("panel.blade.html");
    for caller in ["panel", "page"] {
        fs::write(&path, SOURCE).unwrap();
        let fixture = Fixture::default();
        fixture
            .app(root.path(), Settings::default())
            .scope(async || {
                render_view_with_request(&view(caller, ()), &RequestContext::default()).unwrap();
                let selection = fixture.saved.lock().unwrap().take().unwrap();
                let descriptor = selection.descriptor().unwrap();
                let preparations = fixture.preparations.load(Ordering::Relaxed);
                fs::write(&path, [0xff; 8192]).unwrap();
                let budget = RenderBudget::new(Limits::default()).with_work_limit(512);
                let error = remint_region_selection_with_budget(&descriptor, &budget).unwrap_err();
                assert_eq!(blade_error(&error).limit_kind(), Some(LimitKind::Work));
                let error = check_region_selection_with_budget(&selection, &budget).unwrap_err();
                assert_eq!(blade_error(&error).limit_kind(), Some(LimitKind::Work));
                assert_eq!(fixture.preparations.load(Ordering::Relaxed), preparations);
            })
            .await;
    }
}

#[tokio::test]
async fn charges_prepare_hook_expansion_before_revising_or_compiling() {
    let root = tempfile::tempdir().unwrap();
    views(root.path());
    let fixture = Fixture::default();
    let descriptor = fixture
        .save(root.path(), "panel", Settings::default())
        .await
        .descriptor()
        .unwrap();
    static EXPANDED: [u8; 8192] = [b'x'; 8192];
    let settings = Settings {
        transformed: std::str::from_utf8(&EXPANDED).unwrap(),
        work: 512,
        ..Default::default()
    };
    fixture
        .app(root.path(), settings)
        .scope(async || {
            warm_finder();
            let preparations = fixture.preparations.load(Ordering::Relaxed);
            let error = remint_region_selection(&descriptor).unwrap_err();
            assert_eq!(blade_error(&error).limit_kind(), Some(LimitKind::Work));
            assert_eq!(
                fixture.preparations.load(Ordering::Relaxed),
                preparations + 1
            );
            assert_eq!(fixture.regions.load(Ordering::Relaxed), 1);
        })
        .await;
}

#[tokio::test]
async fn booted_warmup_never_dispatches_a_decoy_and_is_idempotent() {
    struct OtherEngine(Arc<AtomicUsize>);
    impl Engine for OtherEngine {
        fn render(&self, _: &Template<'_>) -> laravel::Result<Html> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Html::raw(""))
        }
    }
    struct BrokenShare;
    impl serde::Serialize for BrokenShare {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom(
                "a second dispatch would see this error",
            ))
        }
    }

    let root = tempfile::tempdir().unwrap();
    let views = views(root.path());
    let decoy = views.join("vendor/oxblade-internal-finder");
    fs::create_dir_all(&decoy).unwrap();
    fs::write(decoy.join("borrow.review"), "not the warm-up view").unwrap();
    let fixture = Fixture::default();
    let descriptor = fixture
        .save(root.path(), "panel", Settings::default())
        .await
        .descriptor()
        .unwrap();
    let before_boot_error = || {
        let error = warm().unwrap_err();
        assert!(error.to_string().contains("application context"));
    };
    before_boot_error();
    let engine_calls = Arc::new(AtomicUsize::new(0));
    let app = Application::configure()
        .for_testing(root.path())
        .with_config(move |_, _| before_boot_error())
        .with_providers(|providers| {
            let fixture = fixture.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                fixture.engine(Settings::default())
            }));
        })
        .with_views({
            let engine_calls = engine_calls.clone();
            move |views, _| {
                views
                    .namespace("oxblade-internal-finder", decoy)
                    .engine("review", OtherEngine(engine_calls));
            }
        })
        .booted(|_| async {
            warm()?;
            laravel::view::share("broken", BrokenShare);
            warm()
        })
        .create();
    app.boot().await.unwrap();
    app.scope(async || {
        assert_eq!(engine_calls.load(Ordering::Relaxed), 0);
        assert_eq!(fixture.calls.load(Ordering::Relaxed), 1);
        assert_eq!(fixture.preparations.load(Ordering::Relaxed), 1);
        let selection = remint_region_selection(&descriptor).unwrap();
        assert_eq!(
            update(&selection).unwrap(),
            RenderedView::Html(Html::raw("<b>selected</b>"))
        );
        assert_eq!(engine_calls.load(Ordering::Relaxed), 0);
    })
    .await;
}

fn warmup_namespace(views: &laravel::view::ViewConfig) -> String {
    let config = format!("{views:?}");
    let (_, after_prefix) = config.split_once("oxblade-warm-").unwrap();
    let nonce: String = after_prefix
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect();
    assert_eq!(nonce.len(), 32);
    format!("oxblade-warm-{nonce}\0")
}

#[tokio::test]
async fn warmup_reports_the_actual_namespace_being_replaced_by_another_engine() {
    struct OtherEngine(Arc<AtomicUsize>);
    impl Engine for OtherEngine {
        fn render(&self, _: &Template<'_>) -> laravel::Result<Html> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Html::raw(""))
        }
    }

    const REPLACEMENT: laravel_core::embed::Embedded =
        laravel_core::embed::Embedded::__new("\0replaced-warmup", &[("empty\0.review", b"")]);
    let root = tempfile::tempdir().unwrap();
    views(root.path());
    let fixture = Fixture::default();
    let original = fixture
        .save(root.path(), "panel", Settings::default())
        .await;
    let descriptor = original.descriptor().unwrap();
    let invocations = Arc::new(AtomicUsize::new(0));
    Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let fixture = fixture.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                fixture.engine(Settings::default())
            }));
        })
        .with_views({
            let invocations = invocations.clone();
            move |views, _| {
                views
                    .namespace(&warmup_namespace(views), REPLACEMENT)
                    .engine("review", OtherEngine(invocations));
            }
        })
        .booted(|_| async {
            let error = warm().unwrap_err();
            assert_eq!(
                error.to_string(),
                "Blade warm-up view was not rendered by the oxblade engine"
            );
        })
        .create()
        .scope(async || {
            assert_eq!(invocations.load(Ordering::Relaxed), 1);
            stale(remint_region_selection(&descriptor).unwrap_err());
            assert_eq!(fixture.calls.load(Ordering::Relaxed), 1);
        })
        .await;
}

#[tokio::test]
async fn warmup_rejects_nonempty_contents_at_the_same_embedded_path() {
    const REPLACEMENT: laravel_core::embed::Embedded = laravel_core::embed::Embedded::__new(
        "\0oxblade-embedded-warmup",
        &[("empty\0.blade.html", b"replacement")],
    );
    let root = tempfile::tempdir().unwrap();
    views(root.path());
    let fixture = Fixture::default();
    let original = fixture
        .save(root.path(), "panel", Settings::default())
        .await;
    let descriptor = original.descriptor().unwrap();
    Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let fixture = fixture.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                fixture.engine(Settings::default())
            }));
        })
        .with_views(|views, _| {
            views.namespace(&warmup_namespace(views), REPLACEMENT);
        })
        .booted(|_| async {
            let error = warm().unwrap_err().to_string();
            assert!(error.contains("Blade warm-up view was not rendered by the oxblade engine"));
            assert!(error.contains("Blade warm-up view was replaced"));
        })
        .create()
        .scope(async || {
            stale(remint_region_selection(&descriptor).unwrap_err());
            assert_eq!(fixture.preparations.load(Ordering::Relaxed), 1);
        })
        .await;
}

#[tokio::test]
async fn first_warmup_does_not_inherit_or_clear_broken_boot_shares() {
    struct BrokenShare;
    impl serde::Serialize for BrokenShare {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("a broken boot share"))
        }
    }

    let root = tempfile::tempdir().unwrap();
    views(root.path());
    let fixture = Fixture::default();
    let original = fixture
        .save(root.path(), "panel", Settings::default())
        .await;
    let descriptor = original.descriptor().unwrap();
    Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let fixture = fixture.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                fixture.engine(Settings::default())
            }));
        })
        .booted(|_| async {
            laravel::view::share("broken", BrokenShare);
            let before = view("panel", ()).render().unwrap_err();
            assert!(before.to_string().contains("a broken boot share"));
            warm()?;
            let after = view("panel", ()).render().unwrap_err();
            assert!(after.to_string().contains("a broken boot share"));
            Ok::<(), laravel::Error>(())
        })
        .create()
        .scope(async || {
            assert_eq!(fixture.calls.load(Ordering::Relaxed), 1);
            remint_region_selection(&descriptor).unwrap();
        })
        .await;
}

#[tokio::test]
async fn compile_only_validation_charges_embedded_views_before_preparing_them() {
    const fn embedded_text() -> [u8; 8192] {
        let mut bytes = [b'x'; 8192];
        let source = SOURCE.as_bytes();
        let mut index = 0;
        while index < source.len() {
            bytes[index] = source[index];
            index += 1;
        }
        bytes[index] = b'\n';
        bytes
    }
    static TEXT: [u8; 8192] = embedded_text();
    static FILES: &[(&str, &[u8])] = &[("panel.blade.html", &TEXT)];
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::default();
    Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            let fixture = fixture.clone();
            providers.add(BladeServiceProvider::new(move |_| {
                fixture
                    .engine(Settings {
                        work: 32768,
                        ..Default::default()
                    })
                    .extend(|builder| builder.region_view("embedded::panel"))
            }));
        })
        .with_views(|views, _| {
            views.namespace(
                "embedded",
                laravel_core::embed::Embedded::__new("\0virtual-embedded", FILES),
            );
        })
        .create()
        .scope(async || {
            render_view_with_request(&view("embedded::panel", ()), &RequestContext::default())
                .unwrap();
            let selection = fixture.saved.lock().unwrap().take().unwrap();
            let descriptor = selection.descriptor().unwrap();
            let budget = RenderBudget::new(Limits::default()).with_work_limit(256);
            let preparations = fixture.preparations.load(Ordering::Relaxed);
            let preflight_error =
                check_region_selection_with_budget(&selection, &budget).unwrap_err();
            assert_eq!(
                blade_error(&preflight_error).limit_kind(),
                Some(LimitKind::Work)
            );
            let remint_error =
                remint_region_selection_with_budget(&descriptor, &budget).unwrap_err();
            assert_eq!(
                blade_error(&remint_error).limit_kind(),
                Some(LimitKind::Work)
            );
            assert_eq!(fixture.preparations.load(Ordering::Relaxed), preparations);

            let normal = RenderBudget::new(Limits::default()).with_work_limit(32768);
            check_region_selection_with_budget(&selection, &normal).unwrap();
            assert!(normal.remaining_work() <= 32768 - TEXT.len());
            let normal = RenderBudget::new(Limits::default()).with_work_limit(32768);
            let reminted = remint_region_selection_with_budget(&descriptor, &normal).unwrap();
            assert_eq!(reminted, selection);
            assert!(normal.remaining_work() <= 32768 - TEXT.len());
            assert_eq!(
                fixture.preparations.load(Ordering::Relaxed),
                preparations + 2
            );
            assert_eq!(fixture.calls.load(Ordering::Relaxed), 1);
        })
        .await;
}

#[tokio::test]
async fn remint_and_check_follow_the_current_prepended_winner() {
    let root = tempfile::tempdir().unwrap();
    views(root.path());
    let theme = root.path().join("theme");
    fs::create_dir(&theme).unwrap();
    let fixture = Fixture::default();
    let app = || {
        let fixture = fixture.clone();
        Application::configure()
            .for_testing(root.path())
            .with_config(|config, _| config.app.debug = false)
            .with_providers(move |providers| {
                providers.add(BladeServiceProvider::new(move |_| {
                    fixture
                        .engine(Settings::default())
                        .prepend_location("theme")
                }));
            })
            .create()
    };

    let app_descriptor = app()
        .scope(async || {
            render_view_with_request(&view("page", ()), &RequestContext::default()).unwrap();
            let selection = fixture.saved.lock().unwrap().take().unwrap();
            let descriptor = selection.descriptor().unwrap();
            check_region_selection(&selection).unwrap();
            check_region_selection(&remint_region_selection(&descriptor).unwrap()).unwrap();

            // Even the same bytes at a new path invalidate a descriptor for the app view.
            fs::write(theme.join("panel.blade.html"), SOURCE).unwrap();
            stale(remint_region_selection(&descriptor).unwrap_err());
            stale(check_region_selection(&selection).unwrap_err());
            descriptor
        })
        .await;

    app()
        .scope(async || {
            render_view_with_request(&view("page", ()), &RequestContext::default()).unwrap();
            let selection = fixture.saved.lock().unwrap().take().unwrap();
            let descriptor = selection.descriptor().unwrap();
            assert_ne!(descriptor, app_descriptor);
            check_region_selection(&selection).unwrap();
            let reminted = remint_region_selection(&descriptor).unwrap();
            check_region_selection(&reminted).unwrap();
            assert_eq!(
                update(&reminted).unwrap(),
                RenderedView::Html(Html::raw("<b>selected</b>"))
            );
        })
        .await;
}
