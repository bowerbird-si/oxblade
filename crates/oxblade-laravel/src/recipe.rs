use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, Weak},
};

use axum::body::{Body, HttpBody};
use http_body_util::{BodyExt as _, Full, Limited};
use laravel::{
    config::Config,
    http::{IntoResponse, Request, Response},
    view::{Html, View, ViewFinder},
};
use oxblade::{
    engine::{RenderBudget, RequestContext, SharedBudget},
    extend::StructuralRender,
};
use serde_json::{Map, Value};

use crate::{
    BladeEngine, RenderedView, engine::request_context, fail, nested::LiveViewIdentity,
    trust::Layers,
};

/// Request extension enabling capture of one successful [RecordedView] render.
///
/// Install it in request middleware with [Self::install]. This handle holds no view data.
#[derive(Clone)]
pub struct CaptureRenderRecipe(Weak<RequestRecipes>);

#[derive(Default)]
struct RequestRecipes(Mutex<Slot>);

fn request_recipes() -> Option<Arc<RequestRecipes>> {
    crate::core_compat::request_local()
}

fn current_request_slot(origin: &Weak<RequestRecipes>) -> Option<Arc<RequestRecipes>> {
    let recipes = request_recipes()?;
    origin.ptr_eq(&Arc::downgrade(&recipes)).then_some(recipes)
}

#[derive(Default)]
enum Slot {
    #[default]
    Empty,
    Pending(Arc<()>, Box<CapturedRecipe>),
    Recorded(Arc<()>, Box<CapturedRecipe>),
    Taken(Arc<CapturedRecipe>),
}

// http::Extensions requires Clone. Copies of the extension deliberately carry no authority.
struct ResponseKey(Option<Arc<()>>);

impl Clone for ResponseKey {
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl CaptureRenderRecipe {
    /// Installs the capture marker for the active Laravel request.
    ///
    /// The framework's typed request-local allocation is the opaque identity nonce.
    /// The HTTP extension only refers to it weakly, so clones cannot retain a snapshot.
    ///
    /// # Errors
    ///
    /// Fails if there is no active Laravel request.
    pub fn install(request: &mut Request) -> laravel::Result<Self> {
        let recipes =
            request_recipes().ok_or_else(|| fail("capture requires a Laravel request"))?;
        let marker = Self(Arc::downgrade(&recipes));
        request.extensions_mut().insert(marker.clone());
        Ok(marker)
    }

    fn current_slot(&self) -> Option<Arc<RequestRecipes>> {
        current_request_slot(&self.0)
    }

    /// Takes the recipe if this response still carries its original rendered body.
    ///
    /// Call before middleware that rewrites the body, such as compression or HTML injection.
    /// The adapter reads and restores the candidate body, checking its bytes without using its
    /// status. It skips empty bodies and streams without the original exact size hint.
    /// Responses with copied extensions and requests other than the original cannot take it.
    ///
    /// # Errors
    ///
    /// Returns an error if buffering the candidate body fails. In that case the body has been
    /// consumed and the caller should return the error instead of sending the response.
    pub async fn take(&self, response: &mut Response) -> laravel::Result<Option<RenderRecipe>> {
        let Some((key, fingerprint)) = self.candidate(response) else {
            return Ok(None);
        };
        let collected = Limited::new(std::mem::take(response.body_mut()), fingerprint.len)
            .collect()
            .await
            .map_err(|error| {
                fail(format!(
                    "could not buffer the rendered response body: {error}"
                ))
            })?;
        let trailers = collected.trailers().cloned();
        let body = collected.to_bytes();
        let matches = body.len() == fingerprint.len && blake3::hash(&body) == fingerprint.hash;
        *response.body_mut() = if let Some(trailers) = trailers {
            Body::new(Full::new(body).with_trailers(std::future::ready(Some(Ok(trailers)))))
        } else {
            Body::from(body)
        };
        if !matches {
            return Ok(None);
        }
        let Some(recipes) = self.current_slot() else {
            return Ok(None);
        };
        let mut slot = recipes.0.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(&*slot, Slot::Recorded(recorded, _) if Arc::ptr_eq(recorded, &key))
            && let Slot::Recorded(_, recipe) = std::mem::take(&mut *slot)
        {
            *slot = Slot::Taken(Arc::from(recipe));
            return Ok(Some(RenderRecipe(self.clone())));
        }
        Ok(None)
    }

    fn candidate(&self, response: &Response) -> Option<(Arc<()>, BodyFingerprint)> {
        let recipes = self.current_slot()?;
        let key = response.extensions().get::<ResponseKey>()?.0.as_ref()?;
        let fingerprint = {
            let slot = recipes.0.lock().unwrap_or_else(PoisonError::into_inner);
            let Slot::Recorded(recorded, recipe) = &*slot else {
                return None;
            };
            if !Arc::ptr_eq(recorded, key) {
                return None;
            }
            recipe.body
        };
        // Do not probe a streaming replacement or buffer beyond the original render's length.
        if fingerprint.len == 0
            || response.body().size_hint().exact() != Some(fingerprint.len as u64)
        {
            return None;
        }
        Some((Arc::clone(key), fingerprint))
    }
}

/// A Laravel response view whose render inputs can be recorded by opted-in middleware.
///
/// Uses the view's normal response conversion, including status, headers and view-test
/// metadata. A [SharedBudget] extension charges the initial Blade render when converted in
/// the originating Laravel request, independently of whether a [CaptureRenderRecipe]
/// extension is present or can record a recipe.
#[must_use = "a view does nothing unless returned as a response"]
pub struct RecordedView {
    view: View,
    marker: Option<CaptureRenderRecipe>,
    discovery: Option<RequestDiscovery>,
    markers: Option<bool>,
    origin: Option<Weak<RequestRecipes>>,
}

struct RequestDiscovery {
    origin: Weak<RequestRecipes>,
    budget: SharedBudget,
}

impl RecordedView {
    /// Wraps a response view using the request's optional capture marker and shared allowance.
    ///
    /// The directly registered Blade engine can mint bound region selections for this response,
    /// even when recording is disabled. A request extension of type
    /// [`StructuralRender`] opts this response into registered HTML markers.
    pub fn new(view: View, request: &Request) -> Self {
        Self {
            view,
            origin: request_recipes().as_ref().map(Arc::downgrade),
            marker: request.extension::<CaptureRenderRecipe>().cloned(),
            markers: request
                .extension::<StructuralRender>()
                .map(StructuralRender::__adapter_writes_markers),
            discovery: request.extension::<SharedBudget>().and_then(|budget| {
                Some(RequestDiscovery {
                    origin: Arc::downgrade(&request_recipes()?),
                    budget: budget.clone(),
                })
            }),
        }
    }
}

type BudgetAttachment = Box<dyn FnOnce(RenderBudget) -> RenderBudget>;
type ScopedAttachment = (Weak<RequestRecipes>, BudgetAttachment);

impl IntoResponse for RecordedView {
    fn into_response(self) -> Response {
        self.convert(None)
    }
}

impl RecordedView {
    /// Converts the view with an extension for this exact invocation in its originating request.
    pub fn into_response_with_extension<T: 'static>(self, extension: T) -> Response {
        self.convert(Some(Box::new(move |budget| {
            budget.with_extension(extension)
        })))
    }

    fn convert(self, attachment: Option<BudgetAttachment>) -> Response {
        let Self {
            view,
            marker,
            discovery,
            markers,
            origin,
        } = self;
        let shared = discovery
            .filter(|discovery| current_request_slot(&discovery.origin).is_some())
            .map(|discovery| discovery.budget);
        let attachment = origin
            .zip(attachment)
            .filter(|(origin, _)| current_request_slot(origin).is_some());
        let structural = markers.map(|enabled| StructuralRender::new().markers(enabled));
        let _response = ResponseScope::enter_with(&view, shared, structural, attachment);
        let Some(recipes) = marker.as_ref().and_then(CaptureRenderRecipe::current_slot) else {
            return view.into_response();
        };
        if ACTIVE.with(|active| active.borrow().is_some()) {
            return view.into_response();
        }
        let key = Arc::new(());
        // Laravel borrows exactly this live View's name buffer during response conversion.
        ACTIVE.with(|active| {
            active.replace(Some(Pending {
                target: LiveViewIdentity::of(&view),
                slot: Arc::downgrade(&recipes),
                key: Some(Arc::clone(&key)),
            }));
        });
        let attempt = Attempt { recipes, key };
        let mut response = view.into_response();
        attempt.finish(&mut response);
        response
    }
}

// Both the response minting capability and the optional discovery budget
// belong to the exact live view, even when capture is unavailable.
pub(crate) struct RecordedResponse {
    target: LiveViewIdentity,
    shared: Option<SharedBudget>,
    structural: Option<StructuralRender>,
    attachment: Option<ScopedAttachment>,
}

thread_local! {
    static RESPONSE: RefCell<Option<RecordedResponse>> = const { RefCell::new(None) };
}

struct ResponseScope(Option<RecordedResponse>);

impl ResponseScope {
    #[cfg(test)]
    fn enter(
        view: &View,
        shared: Option<SharedBudget>,
        structural: Option<StructuralRender>,
    ) -> Self {
        Self::enter_with(view, shared, structural, None)
    }

    fn enter_with(
        view: &View,
        shared: Option<SharedBudget>,
        structural: Option<StructuralRender>,
        attachment: Option<ScopedAttachment>,
    ) -> Self {
        Self(RESPONSE.replace(Some(RecordedResponse {
            target: LiveViewIdentity::of(view),
            shared,
            structural,
            attachment,
        })))
    }
}

impl Drop for ResponseScope {
    fn drop(&mut self) {
        RESPONSE.replace(self.0.take());
    }
}

pub(crate) fn claim_response(name: &str) -> Option<RecordedResponse> {
    RESPONSE.with_borrow_mut(|response| {
        if response
            .as_ref()
            .is_some_and(|pending| pending.target.matches(name))
        {
            return response.take();
        }
        None
    })
}

impl RecordedResponse {
    pub(crate) fn budget(self, fallback: impl FnOnce() -> RenderBudget) -> Option<RenderBudget> {
        let shared = self.shared.as_ref().map(RenderBudget::from_shared);
        let attachment = self
            .attachment
            .filter(|(origin, _)| current_request_slot(origin).is_some());
        if self.structural.is_none() && attachment.is_none() {
            return shared;
        }
        let mut budget = shared.unwrap_or_else(fallback);
        if let Some(flags) = self.structural {
            budget = budget.with_extension(flags);
        }
        if let Some((_, attach)) = attachment {
            budget = attach(budget);
        }
        Some(budget)
    }
}

struct Attempt {
    recipes: Arc<RequestRecipes>,
    key: Arc<()>,
}

impl Attempt {
    fn finish(&self, response: &mut Response) {
        // A header error replaces the rendered body with Laravel's PendingError response.
        // This is not a status test: a view can intentionally render at any status.
        if crate::core_compat::is_pending_error(response) {
            return;
        }
        let mut slot = self
            .recipes
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if matches!(&*slot, Slot::Pending(key, _) if Arc::ptr_eq(key, &self.key))
            && let Slot::Pending(key, recipe) = std::mem::take(&mut *slot)
        {
            response
                .extensions_mut()
                .insert(ResponseKey(Some(Arc::clone(&key))));
            *slot = Slot::Recorded(key, recipe);
        }
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.replace(None));
        let mut slot = self
            .recipes
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if matches!(&*slot, Slot::Pending(key, _) if Arc::ptr_eq(key, &self.key)) {
            *slot = Slot::Empty;
        }
    }
}

struct Pending {
    target: LiveViewIdentity,
    slot: Weak<RequestRecipes>,
    key: Option<Arc<()>>,
}

thread_local! {
    // Only the capture capability and the live call's identity, never an input or a recipe.
    static ACTIVE: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

pub(crate) struct Capture {
    slot: Arc<RequestRecipes>,
    key: Arc<()>,
}

pub(crate) fn claim(name: &str) -> Option<Capture> {
    let capture = ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let pending = active
            .as_mut()
            .filter(|pending| pending.target.matches(name))?;
        Some(Capture {
            slot: pending.slot.upgrade()?,
            key: pending.key.take()?,
        })
    })?;
    if matches!(
        &*capture
            .slot
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        Slot::Empty
    ) {
        Some(capture)
    } else {
        None
    }
}

impl Capture {
    pub(crate) fn record(&self, recipe: CapturedRecipe) {
        let mut slot = self.slot.0.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(&*slot, Slot::Empty) {
            #[cfg(test)]
            tests::SNAPSHOTS.set(tests::SNAPSHOTS.get() + 1);
            *slot = Slot::Pending(self.key.clone(), Box::new(recipe));
        }
    }
}

/// A handle to a single response's captured inputs, usable only within the original request.
///
/// The request retains one additional copy of the view data, shared layers, and markup.
pub struct RenderRecipe(CaptureRenderRecipe);

#[derive(Clone, Copy)]
pub(crate) struct BodyFingerprint {
    len: usize,
    hash: blake3::Hash,
}

impl BodyFingerprint {
    pub(crate) fn new(body: &[u8]) -> Self {
        Self {
            len: body.len(),
            hash: blake3::hash(body),
        }
    }
}

pub(crate) struct CapturedRecipe {
    pub(crate) body: BodyFingerprint,
    pub(crate) engine: BladeEngine,
    pub(crate) data: RecipeData,
}

impl CapturedRecipe {
    fn request_context(&self) -> RequestContext<'_> {
        let data = &self.data;
        request_context(
            data.layers(),
            &self.engine.auth_user,
            data.config.app.env.as_str(),
            &data.session,
            &data.context,
            data.locale.clone(),
        )
    }
}

impl RenderRecipe {
    fn current(&self) -> laravel::Result<Arc<CapturedRecipe>> {
        let recipes = self
            .0
            .current_slot()
            .ok_or_else(|| fail("replaying a view requires its original Laravel request"))?;
        let slot = recipes.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &*slot {
            Slot::Taken(recipe) => Ok(Arc::clone(recipe)),
            _ => Err(fail("the render recipe is no longer available")),
        }
    }

    /// Calls back with the original request facts and no shared budget or stack state.
    ///
    /// Use [Self::with_region_request_context] to prepare a selected region update.
    ///
    /// # Errors
    ///
    /// Fails outside the original Laravel request.
    pub fn with_request_context<T>(
        &self,
        consume: impl for<'a> FnOnce(RequestContext<'a>) -> T,
    ) -> laravel::Result<T> {
        let recipe = self.current()?;
        Ok(consume(recipe.request_context()))
    }

    /// Calls back with the original request and view facts for a selected region update.
    ///
    /// Unlike ordinary replay, this attaches view facts via a private typed
    /// context attachment independent of the budget. The callback can choose a
    /// fresh or shared budget without losing the recorded facts.
    ///
    /// # Errors
    ///
    /// Fails outside the original Laravel request.
    pub fn with_region_request_context<T>(
        &self,
        consume: impl for<'a> FnOnce(RequestContext<'a>) -> T,
    ) -> laravel::Result<T> {
        let recipe = self.current()?;
        let data = &recipe.data;
        let request = recipe.request_context();
        let facts = crate::helpers::HelperFacts::from_view(
            data.layers(),
            &recipe.engine.auth_user,
            data.old_input.as_ref(),
            None,
            None,
        );
        let view = facts.view_facts(&request);
        Ok(consume(request.with_context_attachment(view)))
    }

    /// Renders the recorded view and fragment again, with an explicit request context.
    ///
    /// Uses the supplied context's budget and extensions, including its shared render state,
    /// with the recorded view's own request facts. Replay never reads the original discovery
    /// extension. An explicitly supplied [shared-backed budget](RenderBudget::from_shared)
    /// is allowed and spends that allowance. For two-phase rendering, give the final replay
    /// a separate response budget so it is not limited by the discovery remainder.
    /// Laravel's ambient application context must still be active for framework helpers
    /// such as URL generation. Creators and composers run again and should be side-effect-free.
    /// Use [RenderedView::write_to] when inserting the result into another template so that
    /// plain text is escaped.
    ///
    /// # Errors
    ///
    /// Fails outside of the original Laravel request, or if the new render fails.
    pub fn render(&self, request: &RequestContext<'_>) -> laravel::Result<RenderedView> {
        let recipe = self.current()?;
        recipe.engine.render_recipe(&recipe.data, request)
    }
}

pub(crate) struct RecipeData {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) finder: Arc<ViewFinder>,
    pub(crate) source: crate::finder::LocatedSource,
    pub(crate) config: Arc<Config>,
    pub(crate) block: Option<String>,
    pub(crate) plain_text: bool,
    pub(crate) bind_region_selections: bool,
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
    #[test]
    fn recorded_view_keeps_released_auto_traits() {
        fn assert_send_sync_unpin<T: Send + Sync + Unpin>() {}
        fn assert_unwind_safe<T: std::panic::UnwindSafe + std::panic::RefUnwindSafe>(_: &T) {}
        fn assert_adapter_fields_unwind_safe(recorded: super::RecordedView) {
            // Exhaustive destructure ensures every adapter-owned field on RecordedView stays
            // unwind-safe even when laravel::view::View itself is not (for example when
            // laravel-rust enables `minijinja` and stores `minijinja::Value` on `View`).
            let super::RecordedView {
                view: _,
                marker,
                discovery,
                markers,
                origin,
            } = recorded;
            assert_unwind_safe(&marker);
            assert_unwind_safe(&discovery);
            assert_unwind_safe(&markers);
            assert_unwind_safe(&origin);
        }

        assert_send_sync_unpin::<super::RecordedView>();
        let _: fn(super::RecordedView) = assert_adapter_fields_unwind_safe;
    }

    use std::{
        error::Error as _,
        fs,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use laravel::{
        Application,
        context::Context,
        http::{Middleware, Next},
        testing::MakesHttpRequests,
        view::{share, view},
    };
    use oxblade::engine::{Environment, Limits, RenderState};
    use serde::Serialize;

    use super::*;
    use crate::BladeServiceProvider;

    thread_local! {
        pub(super) static SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[derive(Serialize)]
    struct Page {
        plain: String,
        typed: oxblade::Html,
        title: String,
    }

    impl oxblade::Shape for Page {
        fn describe(
            _registry: &mut oxblade::shape::TypeRegistry,
            _direction: oxblade::shape::Direction,
        ) -> oxblade::shape::TypeDesc {
            oxblade::shape::TypeDesc::Any
        }
    }

    impl oxblade::View for Page {
        const NAME: &'static str = "page";
    }

    #[derive(Serialize)]
    struct Created {
        created: &'static str,
    }

    impl oxblade::Shape for Created {
        fn describe(
            _registry: &mut oxblade::shape::TypeRegistry,
            _direction: oxblade::shape::Direction,
        ) -> oxblade::shape::TypeDesc {
            oxblade::shape::TypeDesc::Any
        }
    }

    #[derive(Serialize)]
    struct Composed {
        composed: &'static str,
    }

    impl oxblade::Shape for Composed {
        fn describe(
            _registry: &mut oxblade::shape::TypeRegistry,
            _direction: oxblade::shape::Direction,
        ) -> oxblade::shape::TypeDesc {
            oxblade::shape::TypeDesc::Any
        }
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

    fn phase_limits(output: usize) -> Limits {
        Limits::default().with_output(output)
    }

    fn phase_engine(output: usize) -> BladeEngine {
        BladeEngine::new()
            .options(oxblade::engine::Options::default().with_limits(phase_limits(output)))
    }

    #[derive(Clone, Copy)]
    struct DiscoveryMiddleware;

    impl Middleware for DiscoveryMiddleware {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            let path = request.path().to_owned();
            let marker = match path.as_str() {
                "/two-phases" | "/explicit-shared-replay" | "/occupied" | "/implicit-replay" => {
                    Some(CaptureRenderRecipe::install(&mut request)?)
                }
                _ => None,
            };
            let output = if path == "/explicit-shared-replay" {
                8
            } else {
                6
            };
            let work = if path == "/explicit-shared-replay" {
                12
            } else {
                10
            };
            let shared = phase_engine(output).shared_budget().with_work_limit(work);
            if path != "/without-extension" {
                request.extensions_mut().insert(shared.clone());
            }
            let mut response = next.run(request).await;
            let remaining = |shared| RenderBudget::from_shared(shared).remaining_output();
            let remaining_work = |shared| RenderBudget::from_shared(shared).remaining_work();
            if path == "/without-extension" {
                assert_eq!(remaining_work(&shared), work);
                assert_eq!(remaining(&shared), output);
            } else {
                assert_eq!(remaining_work(&shared), work - 6);
                assert_eq!(
                    remaining(&shared),
                    output - 4,
                    "initial page was not charged"
                );
            }
            if path == "/occupied" {
                assert!(marker.unwrap().take(&mut response).await?.is_none());
                return Ok(response);
            }
            if let Some(marker) = marker {
                let recipe = marker.take(&mut response).await?.unwrap();
                if path == "/implicit-replay" {
                    let recipe = Arc::new(recipe);
                    for (work_limit, succeeds) in [(7, true), (6, false)] {
                        let recipe = Arc::clone(&recipe);
                        let env = Environment::builder(
                            oxblade::loader::MemoryLoader::new().view("parent", "@replay()"),
                        )
                        .options(oxblade::engine::Options::default().with_limits(phase_limits(1)))
                        .work_limit(work_limit)
                        .directive_fn("replay", move |_, out, cx| {
                            assert!(cx.request().budget.is_none());
                            let rendered = recipe.render(cx.request()).map_err(|error| {
                                oxblade::error::Error::new(
                                    oxblade::error::ErrorKind::Render,
                                    error.to_string(),
                                    None,
                                )
                            })?;
                            assert_eq!(rendered, RenderedView::Html(Html::raw("page")));
                            out.raw("!")
                        })
                        .unwrap()
                        .build();
                        let result = env.render("parent", oxblade::value::ValueMap::new());
                        if succeeds {
                            assert_eq!(result.unwrap(), "!");
                        } else {
                            let error = result.unwrap_err().to_string();
                            assert!(error.contains("render work limit exceeded"), "{error}");
                        }
                    }
                    assert_eq!(remaining_work(&shared), work - 6);
                    return Ok(response);
                }

                // Model an asynchronous mount between discovery renders without
                // retaining any local RenderBudget over the suspension.
                tokio::task::yield_now().await;
                recipe.with_request_context(|mut request| {
                    assert!(request.budget.is_none());
                    if path == "/two-phases" {
                        request.budget = Some(RenderBudget::from_shared(&shared));
                        assert_eq!(
                            crate::render_view_with_request(&view("child", ()), &request)?,
                            RenderedView::Html(Html::raw("go"))
                        );
                        assert_eq!(remaining(&shared), 0);
                        // No third page render and no borrowing from discovery.
                        let final_budget = RenderBudget::new(phase_limits(6)).with_work_limit(6);
                        request.budget = Some(final_budget.clone());
                        assert_eq!(
                            recipe.render(&request)?,
                            RenderedView::Html(Html::raw("page"))
                        );
                        assert_eq!(final_budget.remaining_output(), 2);
                        assert_eq!(final_budget.remaining_work(), 0);
                    } else {
                        // Explicit opt-in can spend even the original discovery pool.
                        request.budget = Some(RenderBudget::from_shared(&shared));
                        assert_eq!(
                            recipe.render(&request)?,
                            RenderedView::Html(Html::raw("page"))
                        );
                    }
                    assert_eq!(remaining(&shared), 0);
                    assert_eq!(remaining_work(&shared), 0);
                    Ok::<_, laravel::Error>(())
                })??;
            }
            Ok(response)
        }
    }

    async fn phase_page(request: Request) -> RecordedView {
        RecordedView::new(view("phase", ()), &request)
    }

    async fn occupied_capture(mut request: Request) -> RecordedView {
        let shared = request.extensions_mut().remove::<SharedBudget>().unwrap();
        let initial = RecordedView::new(view("phase", ()), &request).into_response();
        assert!(initial.extensions().get::<ResponseKey>().is_some());
        request.extensions_mut().insert(shared);
        RecordedView::new(view("phase", ()), &request)
    }

    #[tokio::test]
    async fn recorded_discovery_and_explicit_replay_only_spend_the_selected_budgets() {
        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(views.join("phase.blade.html"), "{{ 'page' }}").unwrap();
        fs::write(views.join("child.blade.html"), "{{ 'go' }}").unwrap();
        let renders = Arc::new(AtomicUsize::new(0));
        let app = Application::configure()
            .for_testing(root.path())
            .with_middleware(|global, _| {
                global.append(DiscoveryMiddleware);
            })
            .with_views({
                let renders = renders.clone();
                move |views, _| {
                    let renders = renders.clone();
                    views.engine(
                        "blade.html",
                        phase_engine(6).extend(move |builder| {
                            let renders = renders.clone();
                            builder.composer(["phase"], move |_| {
                                renders.fetch_add(1, Ordering::Relaxed);
                                Composed { composed: "unused" }
                            })
                        }),
                    );
                }
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.get("/two-phases", phase_page);
                    routes.get("/implicit-replay", phase_page);
                    routes.get("/explicit-shared-replay", phase_page);
                    routes.get("/budget-only", phase_page);
                    routes.get("/without-extension", phase_page);
                    routes.get("/occupied", occupied_capture);
                });
            })
            .create();

        for (path, expected_renders) in [
            ("/two-phases", 2),
            ("/implicit-replay", 3),
            ("/explicit-shared-replay", 2),
            ("/budget-only", 1),
            ("/without-extension", 1),
            ("/occupied", 2),
        ] {
            let before = renders.load(Ordering::Relaxed);
            let response = app.get(path).await;
            response.assert_ok();
            assert_eq!(response.text(), "page");
            assert_eq!(renders.load(Ordering::Relaxed) - before, expected_renders);
        }
    }

    #[test]
    fn discovery_handoff_matches_exact_live_view_names_and_is_scoped() {
        let original = view("page", ());
        let equal_but_unrelated = original.clone();
        let shared = SharedBudget::new(phase_limits(6));
        let outer = ResponseScope::enter(&original, Some(shared.clone()), None);
        assert!(claim_response(equal_but_unrelated.name()).is_none());
        {
            let inner = ResponseScope::enter(&equal_but_unrelated, Some(shared.clone()), None);
            assert!(claim_response(original.name()).is_none());
            claim_response(equal_but_unrelated.name())
                .unwrap()
                .budget(|| unreachable!())
                .unwrap()
                .charge_output(2)
                .unwrap();
            assert!(claim_response(equal_but_unrelated.name()).is_none());
            drop(inner);
        }
        let budget = claim_response(original.name())
            .unwrap()
            .budget(|| unreachable!())
            .unwrap();
        assert_eq!(budget.remaining_output(), 4);
        drop(outer);
        assert!(claim_response(original.name()).is_none());
    }

    #[test]
    fn recorded_view_remains_send() {
        fn assert_send<T: Send>() {}
        assert_send::<RecordedView>();
    }

    #[cfg(feature = "structural")]
    async fn attached(request: Request) -> Response {
        use oxblade::extend::{StructuralFrameState, StructuralRender};
        let wrap = RecordedView::new(view("attached", ()), &request);
        if request.path() == "/disabled" {
            wrap.into_response()
        } else {
            wrap.into_response_with_extension(
                StructuralRender::new()
                    .frames(true)
                    .frame_state(StructuralFrameState::new()),
            )
        }
    }

    #[cfg(feature = "structural")]
    #[derive(Clone, Copy)]
    struct AttachmentMiddleware;

    #[cfg(feature = "structural")]
    impl Middleware for AttachmentMiddleware {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            if request.path() != "/shared" {
                return Ok(next.run(request).await);
            }
            let marker = CaptureRenderRecipe::install(&mut request)?;
            let limits = phase_limits(150);
            let budget = SharedBudget::new(limits).with_work_limit(1000);
            request.extensions_mut().insert(budget.clone());
            let mut response = next.run(request).await;
            {
                let remaining = RenderBudget::from_shared(&budget);
                assert!(remaining.remaining_output() < limits.output);
                assert!(remaining.remaining_work() < 1000);
            }
            let recipe = marker.take(&mut response).await?.unwrap();
            recipe.with_request_context(|request| {
                assert_eq!(
                    recipe.render(&request).unwrap(),
                    RenderedView::Html(Html::raw("off <b wire:key=\"request\"></b>off")),
                );
            })?;
            Ok(response)
        }
    }

    #[cfg(feature = "structural")]
    #[tokio::test(flavor = "current_thread")]
    async fn invocation_extension_and_frames_stay_on_the_request() {
        use oxblade::{
            extend::{MountSelection, StructuralInstrumentation},
            region::Registration,
        };

        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(
            views.join("attached.blade.html"),
            "@facts <b wire:key=\"request\"></b>@facts",
        )
        .unwrap();
        let app = Application::configure()
            .for_testing(root.path())
            .with_middleware(|global, _| {
                global.append(AttachmentMiddleware);
            })
            .with_views(|views, _| {
                views.engine(
                    "blade.html",
                    phase_engine(150).extend(|builder| {
                        builder
                            .structural_instrumentation(
                                StructuralInstrumentation::new(Registration::new(
                                    "test.attachment",
                                    "1",
                                ))
                                .smart_keys(
                                    MountSelection::default()
                                        .directive("facts")
                                        .observe_attribute("wire:key"),
                                ),
                            )
                            .unwrap()
                            .directive_fn("facts", |_, out, cx| {
                                let fact = cx.structural_frames().map_or("off", |frames| {
                                    if frames
                                        .root_to_current()
                                        .iter()
                                        .any(|frame| frame.attribute().is_some())
                                    {
                                        "set"
                                    } else {
                                        "empty"
                                    }
                                });
                                out.escaped(fact)
                            })
                            .unwrap()
                    }),
                );
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.get("/enabled", attached);
                    routes.get("/disabled", attached);
                    routes.get("/shared", attached);
                });
            })
            .create();

        for (path, expected) in [
            ("/enabled", "empty <b wire:key=\"request\"></b>set"),
            ("/disabled", "off <b wire:key=\"request\"></b>off"),
            ("/shared", "empty <b wire:key=\"request\"></b>set"),
            ("/enabled", "empty <b wire:key=\"request\"></b>set"),
        ] {
            let response = app.get(path).await;
            response.assert_ok();
            assert_eq!(response.text(), expected);
        }
    }

    struct SameNameReentrantEngine(BladeEngine);

    impl laravel::view::Engine for SameNameReentrantEngine {
        fn render(&self, template: &laravel::view::Template<'_>) -> laravel::Result<Html> {
            // The outer view has armed discovery, but Blade has not claimed it yet.
            if template.data_layers().view["text"] == "root" {
                let inner = view(template.name(), serde_json::json!({"text": "aside"}));
                assert_eq!(inner.render()?.as_str(), "aside");
            }
            self.0.render(template)
        }
    }

    #[tokio::test]
    async fn same_name_nested_render_cannot_claim_recorded_discovery() {
        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(views.join("phase.blade.html"), "{{ text }}").unwrap();
        let app = Application::configure()
            .for_testing(root.path())
            .with_views(|views, _| {
                views.engine("blade.html", SameNameReentrantEngine(phase_engine(6)));
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.get("/phase", |mut request: Request| async move {
                        let shared = SharedBudget::new(phase_limits(4));
                        request.extensions_mut().insert(shared.clone());
                        let outer = view("phase", serde_json::json!({"text": "root"}));
                        let response = RecordedView::new(outer, &request).into_response();
                        // The inner result is larger than the entire discovery allowance,
                        // but only the intended result spent that allowance.
                        assert_eq!(RenderBudget::from_shared(&shared).remaining_output(), 0);
                        response
                    });
                });
            })
            .create();

        let response = app.get("/phase").await;
        response.assert_ok();
        assert_eq!(response.text(), "root");
    }

    struct DeferredDiscovery {
        view: RecordedView,
        shared: SharedBudget,
        _origin: Context,
    }

    #[derive(Clone, Default)]
    struct DeferDiscovery(Arc<Mutex<Option<DeferredDiscovery>>>);

    impl Middleware for DeferDiscovery {
        async fn handle(&self, mut request: Request, _next: Next) -> laravel::Result<Response> {
            if request.path() == "/convert" {
                let DeferredDiscovery {
                    view,
                    shared,
                    _origin,
                } = self.0.lock().unwrap().take().unwrap();
                // Even if the origin is still alive and the current request
                // has its own tiny allowance, conversion must use neither.
                let current = SharedBudget::new(phase_limits(1));
                request.extensions_mut().insert(current.clone());
                let response = view.into_response();
                assert!(response.extensions().get::<ResponseKey>().is_none());
                assert_eq!(RenderBudget::from_shared(&shared).remaining_output(), 6);
                assert_eq!(RenderBudget::from_shared(&current).remaining_output(), 1);
                return Ok(response);
            }
            if request.path() == "/record-with-marker" {
                CaptureRenderRecipe::install(&mut request)?;
            }
            let shared = SharedBudget::new(phase_limits(6));
            request.extensions_mut().insert(shared.clone());
            *self.0.lock().unwrap() = Some(DeferredDiscovery {
                view: RecordedView::new(view("phase", ()), &request),
                shared,
                _origin: Context::current().unwrap(),
            });
            Ok(Response::new("deferred"))
        }
    }

    #[tokio::test]
    async fn recorded_view_converted_in_another_request_does_not_spend_discovery() {
        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(views.join("phase.blade.html"), "page").unwrap();
        let middleware = DeferDiscovery::default();
        let app = Application::configure()
            .for_testing(root.path())
            .with_middleware(move |global, _| {
                global.append(middleware.clone());
            })
            .with_views(|views, _| {
                views.engine("blade.html", phase_engine(6));
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    for path in ["/record", "/record-with-marker", "/convert"] {
                        routes.get(path, || async { "unused" });
                    }
                });
            })
            .create();

        for origin in ["/record", "/record-with-marker"] {
            let first = app.get(origin).await;
            first.assert_ok();
            assert_eq!(first.text(), "deferred");
            let second = app.get("/convert").await;
            second.assert_ok();
            assert_eq!(second.text(), "page");
        }
    }

    struct DropProbe {
        _marker: CaptureRenderRecipe,
        sentinel: Weak<str>,
    }

    #[derive(Clone)]
    struct CaptureMiddleware {
        drop_probe: Arc<Mutex<Option<DropProbe>>>,
    }

    impl Middleware for CaptureMiddleware {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            let path = request.path().to_owned();
            let marker = if path != "/unmarked" && path != "/bare-unmarked" {
                Some(CaptureRenderRecipe::install(&mut request)?)
            } else {
                None
            };
            let before = SNAPSHOTS.get();
            let mut response = next.run(request).await;
            if path == "/marked" {
                let marker = marker.as_ref().unwrap();
                let mut unrelated = Response::new("fallback response");
                *unrelated.extensions_mut() = response.extensions().clone();
                assert!(
                    marker.take(&mut unrelated).await?.is_none(),
                    "copied extensions authorized fallback"
                );
                let recipe = marker
                    .take(&mut response)
                    .await?
                    .expect("recorded response");
                assert!(marker.take(&mut response).await?.is_none());
                assert_eq!(SNAPSHOTS.get(), before + 1);

                // Replay must not use a later framework shared-data snapshot.
                share("request_value", "request after");
                recipe.with_request_context(|request| {
                    assert_eq!(
                        recipe.render(&request).unwrap(),
                        RenderedView::Html(Html::raw(EXPECTED))
                    );

                    for (state, section) in [
                        (RenderState::new(), ""),
                        (RenderState::with_shared_sections(), "<aside>child</aside>"),
                    ] {
                        let replay = request.clone().with_budget(
                            RenderBudget::new(Limits::default()).with_render_state(state),
                        );
                        assert_eq!(
                            crate::render_view_with_request(&view("stack-push", ()), &replay)
                                .unwrap(),
                            RenderedView::Html(Html::raw(""))
                        );
                        assert_eq!(
                            recipe.render(&replay).unwrap(),
                            RenderedView::Html(Html::raw(format!(
                                "{EXPECTED}<script src='child.js'></script>{section}"
                            )))
                        );
                    }
                    let tight =
                        request.with_budget(RenderBudget::new(Limits::default().with_output(1)));
                    let error = recipe.render(&tight).unwrap_err();
                    let diagnostic = error
                        .downcast_ref::<laravel::view::TemplateError>()
                        .unwrap();
                    let source = diagnostic
                        .source()
                        .unwrap()
                        .downcast_ref::<oxblade::error::Error>()
                        .unwrap();
                    assert_eq!(source.kind, oxblade::error::ErrorKind::Limit);
                    assert_eq!(source.limit_kind(), Some(oxblade::error::LimitKind::Output));
                    assert!(source.message.starts_with("render output limit exceeded"));
                    assert!(source.span.is_some());
                })?;
            } else if path == "/untaken" {
                let sentinel: Arc<str> = "recipe-only drop sentinel".into();
                let weak = Arc::downgrade(&sentinel);
                {
                    let recipes = marker.as_ref().unwrap().current_slot().unwrap();
                    let mut slot = recipes.0.lock().unwrap();
                    let Slot::Recorded(_, recipe) = &mut *slot else {
                        panic!("expected an untaken recipe");
                    };
                    recipe.data.source.source.text = sentinel;
                }
                assert_eq!(SNAPSHOTS.get(), before + 1);
                assert!(weak.upgrade().is_some());
                *self.drop_probe.lock().unwrap() = Some(DropProbe {
                    _marker: marker.unwrap(),
                    sentinel: weak,
                });
            } else {
                if let Some(marker) = marker {
                    assert!(marker.take(&mut response).await?.is_none());
                }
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
            "before\n@fragment('main'){{ app_shared }}|{{ request_value }}|{{ title }}|{{ winner }}|{!! raw !!}|{{ plain }}|{!! typed !!}|{{ created }}|{{ composed }}@stack('scripts')@yield('aside')@endfragment\nafter",
        ).unwrap();
        fs::write(
            views.join("partial.blade.html"),
            "<p>standalone partial</p>",
        )
        .unwrap();
        fs::write(
            views.join("stack-push.blade.html"),
            "@push('scripts')<script src='child.js'></script>@endpush\n@section('aside')<aside>child</aside>@stop",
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
                        .sentinel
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
        // Five responses, the same-name partial, three replays and a budget-limited replay.
        assert_eq!(creators.load(Ordering::SeqCst), 10);
        assert_eq!(composers.load(Ordering::SeqCst), 10);
    }

    #[derive(Clone)]
    struct PlainTextMiddleware(Arc<AtomicBool>);

    impl Middleware for PlainTextMiddleware {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            let marker = CaptureRenderRecipe::install(&mut request)?;
            let mut response = next.run(request).await;
            let recipe = marker
                .take(&mut response)
                .await?
                .expect("recorded plain-text view");

            // Even a later extension configuration that enables HTML cannot upgrade the recipe.
            self.0.store(false, Ordering::SeqCst);
            let rendered = recipe.with_request_context(|facts| recipe.render(&facts))??;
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

    #[derive(Default)]
    struct Retained {
        taken: Option<(Context, RenderRecipe)>,
        untaken: Option<(Context, CaptureRenderRecipe, Response)>,
    }

    #[derive(Clone, Default)]
    struct RetainAcrossRequests(Arc<Mutex<Retained>>);

    impl Middleware for RetainAcrossRequests {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            let path = request.path().to_owned();
            let marker = CaptureRenderRecipe::install(&mut request)?;
            laravel::context::add("probe", path.as_str());
            let mut response = next.run(request).await;
            match path.as_str() {
                "/taken" => {
                    let recipe = marker.take(&mut response).await?.unwrap();
                    recipe.with_request_context(|facts| {
                        assert_eq!(facts.context.get("probe").unwrap().as_str(), Some("/taken"));
                    })?;
                    self.0.lock().unwrap().taken = Some((Context::current().unwrap(), recipe));
                }
                "/untaken" => {
                    assert!(response.extensions().get::<ResponseKey>().is_some());
                    self.0.lock().unwrap().untaken =
                        Some((Context::current().unwrap(), marker, response));
                    return Ok(Response::new("held for test"));
                }
                "/later" => {
                    let retained = std::mem::take(&mut *self.0.lock().unwrap());
                    let (_, recipe) = retained.taken.as_ref().unwrap();
                    assert!(
                        recipe
                            .with_request_context(|_| panic!("exposed recorded facts"))
                            .is_err()
                    );
                    assert!(recipe.render(&RequestContext::default()).is_err());
                    let (_context, marker, mut response) = retained.untaken.unwrap();
                    assert!(marker.take(&mut response).await?.is_none());
                }
                _ => unreachable!(),
            }
            Ok(response)
        }
    }

    async fn probe(request: Request) -> RecordedView {
        RecordedView::new(view("probe", ()), &request)
    }

    #[tokio::test]
    async fn another_request_cannot_take_replay_or_read_recorded_facts() {
        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(
            views.join("probe.blade.html"),
            "@context('probe'){{ value }}@endcontext",
        )
        .unwrap();
        let middleware = RetainAcrossRequests::default();
        let app = Application::configure()
            .for_testing(root.path())
            .with_middleware(move |global, _| {
                global.append(middleware.clone());
            })
            .with_views(|views, _| {
                views.engine("blade.html", BladeEngine::new());
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.get("/taken", probe);
                    routes.get("/untaken", probe);
                    routes.get("/later", probe);
                });
            })
            .create();

        for (path, expected) in [
            ("/taken", "/taken"),
            ("/untaken", "held for test"),
            ("/later", "/later"),
        ] {
            let response = app
                .get(path)
                .header("x-request-id", "shared-request-id")
                .await;
            response.assert_ok();
            assert_eq!(response.text(), expected);
        }
    }

    async fn header_probe(mut request: Request) -> laravel::Result<Response> {
        let marker = CaptureRenderRecipe::install(&mut request)?;
        let mut failed = RecordedView::new(
            view("probe", ()).with_header("invalid header name", "bad"),
            &request,
        )
        .into_response();
        assert_eq!(failed.status().as_u16(), 500);
        assert!(crate::core_compat::is_pending_error(&failed));
        assert!(marker.take(&mut failed).await?.is_none());
        let recipes = marker.current_slot().unwrap();
        assert!(matches!(*recipes.0.lock().unwrap(), Slot::Empty));

        let mut valid =
            RecordedView::new(view("probe", ()).with_status(500), &request).into_response();
        assert_eq!(valid.status().as_u16(), 500);
        assert_eq!(
            marker
                .take(&mut valid)
                .await?
                .unwrap()
                .render(&RequestContext::default())?,
            RenderedView::Html(Html::raw("deliberate error page"))
        );
        Ok(valid)
    }

    #[tokio::test]
    async fn header_failure_discards_capture_but_intentional_error_status_does_not() {
        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(views.join("probe.blade.html"), "deliberate error page").unwrap();
        let app = Application::configure()
            .for_testing(root.path())
            .with_views(|views, _| {
                views.engine("blade.html", BladeEngine::new());
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes.get("/headers", header_probe);
                });
            })
            .create();

        let response = app.get("/headers").await;
        response.assert_status(500);
        response.assert_see_html("deliberate error page");
    }

    #[derive(Clone, Copy)]
    struct CheckBodyCapture;

    impl Middleware for CheckBodyCapture {
        async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
            let path = request.path().to_owned();
            let marker = CaptureRenderRecipe::install(&mut request)?;
            let mut response = next.run(request).await;
            assert!(response.extensions().get::<ResponseKey>().is_some());
            if response.status().as_u16() == 304 {
                assert!(marker.take(&mut response).await?.is_none());
            } else if path == "/rewritten" {
                // Preserve both the live extension and the length to exercise the digest.
                *response.body_mut() = Body::from("other");
                assert!(marker.take(&mut response).await?.is_none());
            } else {
                if path == "/status" {
                    response = response.with_status(201);
                }
                assert!(marker.take(&mut response).await?.is_some());
                assert!(marker.take(&mut response).await?.is_none());
            }
            Ok(response)
        }
    }

    #[tokio::test]
    async fn only_the_unchanged_response_body_can_take_the_recipe() {
        use laravel::http::middleware::CacheHeaders;
        let root = tempfile::tempdir().unwrap();
        let views = root.path().join("resources/views");
        fs::create_dir_all(&views).unwrap();
        fs::write(views.join("probe.blade.html"), "first").unwrap();
        let app = Application::configure()
            .for_testing(root.path())
            .with_middleware(|global, _| {
                global.append(CheckBodyCapture);
            })
            .with_views(|views, _| {
                views.engine("blade.html", BladeEngine::new());
            })
            .with_routing(|routing, _| {
                routing.routes(|routes| {
                    routes
                        .get("/cached", probe)
                        .middleware(CacheHeaders::new().etag());
                    routes.get("/rewritten", probe);
                    routes.get("/status", probe);
                });
            })
            .create();

        let initial = app.get("/cached").await;
        initial.assert_ok();
        assert_eq!(initial.text(), "first");
        let conditional = app
            .get("/cached")
            .header("if-none-match", initial.header("etag").unwrap())
            .await;
        conditional.assert_status(304);
        assert!(conditional.text().is_empty());
        let rewritten = app.get("/rewritten").await;
        rewritten.assert_ok();
        assert_eq!(rewritten.text(), "other");
        let changed_status = app.get("/status").await;
        changed_status.assert_status(201);
        assert_eq!(changed_status.text(), "first");
    }
}
