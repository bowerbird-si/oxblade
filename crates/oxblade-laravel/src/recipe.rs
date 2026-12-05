use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, Weak},
};

use laravel::{
    config::Config,
    context::Context,
    http::{IntoResponse, Request, Response},
    view::{Html, View, ViewFinder},
};
use oxblade::{engine::RequestContext, loader::Source};
use serde_json::{Map, Value};

use crate::{BladeEngine, RenderedView, engine::request_context, fail, trust::Layers};

/// Request extension enabling capture of one successful [RecordedView] render.
///
/// Create a fresh marker in middleware for each request and keep a clone to take the recipe.
/// An untaken recipe is dropped with the marker. Never share a marker across requests.
#[derive(Clone, Default)]
pub struct CaptureRenderRecipe(Arc<Mutex<Slot>>);

#[derive(Default)]
enum Slot {
    #[default]
    Empty,
    Recorded(ResponseKey, Box<RenderRecipe>),
    Taken,
}

// Only a small identity token goes on the response, never the recipe.
#[derive(Clone)]
struct ResponseKey(Arc<()>);

impl CaptureRenderRecipe {
    /// Takes the recipe for this exact response. Subsequent calls return `None`.
    ///
    /// An ordinary view, failed render, or different response cannot consume the recipe.
    pub fn take(&self, response: &Response) -> Option<RenderRecipe> {
        let response_key = response.extensions().get::<ResponseKey>()?;
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(&*slot, Slot::Recorded(key, _) if Arc::ptr_eq(&key.0, &response_key.0))
            && let Slot::Recorded(_, recipe) = std::mem::replace(&mut *slot, Slot::Taken)
        {
            return Some(*recipe);
        }
        None
    }
}

/// A Laravel response view whose render inputs can be recorded by opted-in middleware.
///
/// Without a [CaptureRenderRecipe] extension on the supplied request, this delegates directly
/// to the view's normal response conversion. The status, headers, body and Laravel's view-test
/// metadata are unchanged by the wrapper.
#[must_use = "a view does nothing unless returned as a response"]
pub struct RecordedView {
    view: View,
    marker: Option<CaptureRenderRecipe>,
}

impl RecordedView {
    /// Wraps a view being returned from a handler, using the request's capture marker if present.
    pub fn new(view: View, request: &Request) -> Self {
        Self {
            view,
            marker: request.extension::<CaptureRenderRecipe>().cloned(),
        }
    }
}

impl IntoResponse for RecordedView {
    fn into_response(self) -> Response {
        let Self { view, marker } = self;
        let Some(marker) = marker else {
            return view.into_response();
        };
        if ACTIVE.with(|active| active.borrow().is_some()) {
            return view.into_response();
        }
        let key = ResponseKey(Arc::new(()));
        // Laravel borrows exactly this live View's name buffer during response conversion. No
        // text comparison, address dereference, or address retained past response conversion.
        ACTIVE.with(|active| {
            active.replace(Some(Pending {
                target: view.name().as_ptr(),
                slot: Arc::downgrade(&marker.0),
                key: Some(key.clone()),
            }));
        });
        let restore = Restore;
        let mut response = view.into_response();
        drop(restore);
        if matches!(
            &*marker.0.lock().unwrap_or_else(PoisonError::into_inner),
            Slot::Recorded(recorded, _) if Arc::ptr_eq(&recorded.0, &key.0)
        ) {
            response.extensions_mut().insert(key);
        }
        response
    }
}

struct Pending {
    target: *const u8,
    slot: Weak<Mutex<Slot>>,
    key: Option<ResponseKey>,
}

thread_local! {
    // Only the capture capability and the live call's identity, never an input or a recipe.
    static ACTIVE: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.replace(None));
    }
}

pub(crate) struct Capture {
    slot: Arc<Mutex<Slot>>,
    key: ResponseKey,
}

pub(crate) fn claim(name: &str) -> Option<Capture> {
    if name.is_empty() {
        return None;
    }
    let capture = ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let pending = active
            .as_mut()
            .filter(|pending| std::ptr::eq(pending.target, name.as_ptr()))?;
        Some(Capture {
            slot: pending.slot.upgrade()?,
            key: pending.key.take()?,
        })
    })?;
    if matches!(
        &*capture.slot.lock().unwrap_or_else(PoisonError::into_inner),
        Slot::Empty
    ) {
        Some(capture)
    } else {
        None
    }
}

impl Capture {
    pub(crate) fn record(&self, recipe: RenderRecipe) {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(&*slot, Slot::Empty) {
            #[cfg(test)]
            tests::SNAPSHOTS.set(tests::SNAPSHOTS.get() + 1);
            *slot = Slot::Recorded(self.key.clone(), Box::new(recipe));
        }
    }
}

/// Owned inputs for a single Blade response, including the original trust and data layers.
///
/// Keeping a recipe retains one additional copy of the view data, shared layers, and markup
/// alongside the response. Take it from [CaptureRenderRecipe] and use it in the same request.
pub struct RenderRecipe {
    pub(crate) engine: BladeEngine,
    pub(crate) data: RecipeData,
}

impl RenderRecipe {
    /// Reconstructs the first render's request facts with no shared budget or stack state.
    ///
    /// Set the context's budget to share counters and stack state with other renders.
    pub fn request_context(&self) -> RequestContext<'_> {
        request_context(
            self.data.layers(),
            &self.engine.auth_user,
            self.data.config.app.env.as_str(),
            &self.data.session,
            &self.data.context,
            self.data.locale.clone(),
        )
    }

    /// Renders the recorded view and fragment again, with an explicit request context.
    ///
    /// Uses the supplied context's budget and extensions, including its shared render state,
    /// with the recorded view's own request facts. Laravel's ambient application context must
    /// still be active for framework helpers such as URL generation. Creators and composers
    /// run again and should be side-effect-free. Use [RenderedView::write_to] when inserting
    /// the result into another template so that plain text is escaped.
    ///
    /// # Errors
    ///
    /// Fails outside of the original Laravel application, or if the new render fails.
    pub fn render(&self, request: &RequestContext<'_>) -> laravel::Result<RenderedView> {
        if !Context::current().is_some_and(|context| context.is_request())
            || !Arc::ptr_eq(&laravel::config(), &self.data.config)
        {
            return Err(fail(
                "replaying a view requires its Laravel request context",
            ));
        }
        self.engine.replay(&self.data, request)
    }
}

pub(crate) struct RecipeData {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) finder: Arc<ViewFinder>,
    pub(crate) source: Source,
    pub(crate) config: Arc<Config>,
    pub(crate) block: Option<String>,
    pub(crate) plain_text: bool,
    pub(crate) shared: Map<String, Value>,
    pub(crate) request: Map<String, Value>,
    pub(crate) view: Map<String, Value>,
    pub(crate) markup: Vec<(String, Html)>,
    pub(crate) old_input: Option<Map<String, Value>>,
    pub(crate) saved_input: Option<Map<String, Value>>,
    pub(crate) token: Option<String>,
    pub(crate) session: Map<String, Value>,
    pub(crate) context: Map<String, Value>,
    pub(crate) locale: Option<String>,
}

impl RecipeData {
    pub(crate) fn layers(&self) -> Layers<'_> {
        Layers {
            shared: &self.shared,
            request: &self.request,
            view: &self.view,
            markup: &self.markup,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::{
        fs,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use laravel::{
        Application,
        http::{Middleware, Next},
        testing::MakesHttpRequests,
        view::{share, view},
    };
    use oxblade::engine::{Environment, Limits, RenderBudget, RenderState};
    use serde::Serialize;

    use super::*;
    use crate::BladeServiceProvider;

    thread_local! {
        pub(super) static SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[derive(Serialize, oxblade::Shape, oxblade::View)]
    #[view("page")]
    struct Page {
        plain: String,
        typed: oxblade::Html,
        title: String,
    }

    #[derive(Serialize, oxblade::Shape)]
    struct Created {
        created: &'static str,
    }

    #[derive(Serialize, oxblade::Shape)]
    struct Composed {
        composed: &'static str,
    }

    fn page() -> View {
        share("request_value", "request before");
        share("title", "request title");
        crate::view(Page {
            plain: "<i>same</i>".into(),
            typed: oxblade::Html::new("<i>same</i>"),
            title: "view title".into(),
        })
        .unwrap()
        .with_html("raw", Html::raw("<b>trusted</b>"))
        .with_html("winner", Html::raw("<b>markup wins</b>"))
        .fragment("main")
        .with_status(201)
        .with_header("cache-control", "no-store")
    }

    #[derive(Clone)]
    struct CaptureMiddleware {
        drop_probe: Arc<Mutex<Option<Weak<str>>>>,
    }

    impl Middleware for CaptureMiddleware {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            let path = request.path().to_owned();
            let marker = CaptureRenderRecipe::default();
            if path != "/unmarked" && path != "/bare-unmarked" {
                request.extensions_mut().insert(marker.clone());
            }
            let before = SNAPSHOTS.get();
            let response = next.run(request).await;
            if path == "/marked" {
                let unrelated = Response::new("other response");
                assert!(marker.take(&unrelated).is_none());
                let recipe = marker.take(&response).expect("recorded response");
                assert!(marker.take(&response).is_none());
                assert_eq!(SNAPSHOTS.get(), before + 1);

                // Replay must not use a later framework shared-data snapshot.
                share("request_value", "request after");
                let request = recipe.request_context();
                assert_eq!(
                    recipe.render(&request).unwrap(),
                    RenderedView::Html(Html::raw(EXPECTED))
                );

                let request = RequestContext {
                    budget: Some(
                        RenderBudget::new(Limits::default()).with_render_state(RenderState::new()),
                    ),
                    ..request
                };
                Environment::builder(oxblade::loader::MemoryLoader::new().view(
                    "push",
                    "@push('scripts')<script src='child.js'></script>@endpush",
                ))
                .build()
                .render_layers("push", [], &request, None)
                .unwrap();
                assert_eq!(
                    recipe.render(&request).unwrap(),
                    RenderedView::Html(Html::raw(format!(
                        "{EXPECTED}<script src='child.js'></script>"
                    )))
                );
                let tight = RequestContext {
                    budget: Some(RenderBudget::new(Limits {
                        output: 1,
                        ..Limits::default()
                    })),
                    ..request
                };
                assert!(recipe.render(&tight).is_err());
            } else if path == "/untaken" {
                let sentinel: Arc<str> = "recipe-only drop sentinel".into();
                let weak = Arc::downgrade(&sentinel);
                {
                    let mut slot = marker.0.lock().unwrap();
                    let Slot::Recorded(_, recipe) = &mut *slot else {
                        panic!("expected an untaken recipe");
                    };
                    recipe.data.source.text = sentinel;
                }
                assert_eq!(SNAPSHOTS.get(), before + 1);
                assert!(weak.upgrade().is_some());
                *self.drop_probe.lock().unwrap() = Some(weak);
            } else {
                assert!(marker.take(&response).is_none());
                assert_eq!(SNAPSHOTS.get(), before, "unexpected recipe for {path}");
            }
            Ok(response)
        }
    }

    const EXPECTED: &str = "app shared|request before|view title|<b>markup wins</b>|<b>trusted</b>|&lt;i&gt;same&lt;/i&gt;|<i>same</i>|created|composed";

    async fn recorded(request: Request) -> RecordedView {
        let page = page();
        if request.path() == "/marked" {
            let alternative = page.clone().with_html("raw", Html::raw("<em>partial</em>"));
            assert!(
                alternative
                    .render()
                    .unwrap()
                    .as_str()
                    .contains("<em>partial</em>")
            );
        }
        RecordedView::new(page, &request)
    }

    async fn bare() -> View {
        page()
    }

    async fn partial_only() -> Html {
        share("request_value", "request before");
        view("partial", ()).render().unwrap()
    }

    #[tokio::test]
    async fn exact_response_replay_is_opt_in_take_once_and_drops_with_the_request() {
        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(
            views.join("page.blade.html"),
            "before\n@fragment('main'){{ app_shared }}|{{ request_value }}|{{ title }}|{{ winner }}|{!! raw !!}|{{ plain }}|{!! typed !!}|{{ created }}|{{ composed }}@stack('scripts')@endfragment\nafter",
        ).unwrap();
        fs::write(
            views.join("partial.blade.html"),
            "<p>standalone partial</p>",
        )
        .unwrap();
        let creators = Arc::new(AtomicUsize::new(0));
        let composers = Arc::new(AtomicUsize::new(0));
        let drop_probe = Arc::new(Mutex::new(None));
        let capture = CaptureMiddleware {
            drop_probe: drop_probe.clone(),
        };
        let app = Application::configure()
            .for_testing(root.path())
            .with_middleware(move |global, _| {
                global.append(capture.clone());
            })
            .with_views(|views, _| {
                views.share("app_shared", "app shared");
                views.share("winner", "shared loses");
            })
            .with_providers({
                let creators = creators.clone();
                let composers = composers.clone();
                move |providers| {
                    let creators = creators.clone();
                    let composers = composers.clone();
                    providers.add(BladeServiceProvider::new(move |_| {
                        let creators = creators.clone();
                        let composers = composers.clone();
                        BladeEngine::new().extend(move |builder| {
                            let creators = creators.clone();
                            let composers = composers.clone();
                            builder
                                .creator(["page"], move |_| {
                                    // A separate framework render while rendering the response.
                                    assert_eq!(
                                        view("partial", ()).render().unwrap().as_str(),
                                        "<p>standalone partial</p>"
                                    );
                                    creators.fetch_add(1, Ordering::SeqCst);
                                    Created { created: "created" }
                                })
                                .composer(["page"], move |_| {
                                    composers.fetch_add(1, Ordering::SeqCst);
                                    Composed {
                                        composed: "composed",
                                    }
                                })
                        })
                    }));
                }
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.get("/bare-unmarked", bare);
                    routes.get("/bare-marked", bare);
                    routes.get("/unmarked", recorded);
                    routes.get("/marked", recorded);
                    routes.get("/untaken", recorded);
                    routes.get("/partial-only", partial_only);
                });
            })
            .create();

        let bare = app
            .get("/bare-unmarked")
            .header("x-request-id", "recipe-test")
            .await;
        bare.assert_status(201);
        for path in ["/bare-marked", "/unmarked", "/marked", "/untaken"] {
            let response = app.get(path).header("x-request-id", "recipe-test").await;
            assert_eq!(response.status(), bare.status(), "{path}");
            assert_eq!(response.headers(), bare.headers(), "{path}");
            assert_eq!(response.text(), bare.text(), "{path}");
            if path == "/untaken" {
                assert!(
                    drop_probe
                        .lock()
                        .unwrap()
                        .as_ref()
                        .unwrap()
                        .upgrade()
                        .is_none(),
                    "response retained the untaken recipe after the request ended"
                );
            }
            response
                .assert_view_is("page")
                .assert_view_has("plain", "<i>same</i>")
                .assert_view_has("title", "view title");
        }
        assert_eq!(bare.text(), EXPECTED);
        assert_eq!(bare.status().as_u16(), 201);
        app.get("/partial-only")
            .await
            .assert_see_html("<p>standalone partial</p>");
        // Five responses, the same-name partial, two replays and a budget-limited replay.
        assert_eq!(creators.load(Ordering::SeqCst), 9);
        assert_eq!(composers.load(Ordering::SeqCst), 9);
    }

    #[derive(Clone)]
    struct PlainTextMiddleware(Arc<AtomicBool>);

    impl Middleware for PlainTextMiddleware {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            let marker = CaptureRenderRecipe::default();
            request.extensions_mut().insert(marker.clone());
            let response = next.run(request).await;
            let recipe = marker.take(&response).expect("recorded plain-text view");

            // Even a later extension configuration that enables HTML cannot upgrade the recipe.
            self.0.store(false, Ordering::SeqCst);
            let rendered = recipe.render(&recipe.request_context())?;
            assert_eq!(rendered, RenderedView::PlainText("<b>plain</b>".into()));

            let parent = Environment::builder(
                oxblade::loader::MemoryLoader::new().view("parent", "<p><x-replay-result /></p>"),
            )
            .component_prefix("replay", move |_, _, _, output| {
                rendered.write_to(output)?;
                Ok(oxblade::extend::PrefixComponentRender::Direct)
            })
            .build();
            assert_eq!(
                parent.render("parent", Default::default()).unwrap(),
                "<p>&lt;b&gt;plain&lt;/b&gt;</p>"
            );
            Ok(response)
        }
    }

    #[tokio::test]
    async fn plain_text_replay_retains_its_mode_and_escapes_into_html() {
        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(views.join("plain.blade.html"), "{{ text }}").unwrap();

        let plain_text = Arc::new(AtomicBool::new(true));
        let middleware = PlainTextMiddleware(plain_text.clone());
        let app = Application::configure()
            .for_testing(root.path())
            .with_middleware(move |global, _| {
                global.append(middleware.clone());
            })
            .with_views(move |views, _| {
                let plain_text = plain_text.clone();
                views.engine(
                    "blade.html",
                    BladeEngine::new().extend(move |builder| {
                        builder.plain_text(plain_text.load(Ordering::SeqCst))
                    }),
                );
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.get("/plain", |request: Request| async move {
                        RecordedView::new(
                            view("plain", serde_json::json!({"text": "<b>plain</b>"})),
                            &request,
                        )
                    });
                });
            })
            .create();

        let response = app.get("/plain").await;
        response.assert_ok();
        assert_eq!(response.text(), "<b>plain</b>");
    }
}
