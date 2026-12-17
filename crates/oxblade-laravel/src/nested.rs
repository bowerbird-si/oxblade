use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use laravel::{
    config::Config,
    context::Context,
    view::{Engine, Html, Template, TemplateError, View, ViewFinder},
};
use oxblade::{
    MarkedHtml,
    engine::{RenderBudget, RequestContext},
    error::{Error, ErrorKind},
    extend::Output,
    region::{RegionEntry, RegionIdentity, RegionSelection, RegionState, SelectionDescriptor},
    value::ValueMap,
};

/// The result of rendering a Blade view or region with an explicit request.
#[derive(Debug, PartialEq, Eq)]
pub enum RenderedView {
    /// Already rendered, trusted HTML.
    Html(Html),
    /// Unescaped plain text, not safe to insert directly into HTML.
    PlainText(String),
}

impl RenderedView {
    /// Writes HTML as markup and escapes plain text before writing it.
    pub fn write_to(&self, output: &mut Output) -> oxblade::error::Result<()> {
        match self {
            Self::Html(html) => output.raw(html.as_str()),
            Self::PlainText(text) => output.escaped(text),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenderMode {
    Value,
    Response,
    Marked,
}

pub(crate) enum RenderProduct {
    Value(RenderedView),
    Marked(MarkedHtml),
}

impl RenderProduct {
    pub(crate) fn value(self) -> laravel::Result<RenderedView> {
        match self {
            Self::Value(value) => Ok(value),
            Self::Marked(_) => Err(crate::fail("unexpected marked Blade result")),
        }
    }

    fn marked(self) -> laravel::Result<MarkedHtml> {
        match self {
            Self::Value(_) => Err(crate::fail("expected a marked Blade result")),
            Self::Marked(value) => Ok(value),
        }
    }
}

/// Renders a named Laravel view with an explicit Oxblade request.
///
/// The application's registered Blade engine renders the supplied view with the same finder,
/// data, creators, composers and extensions as [`View::render`]. Laravel still supplies the
/// view data and request facts. The explicit request supplies the response budget and its
/// attachments, including any [`oxblade::engine::RenderState`]. If it has no budget, the
/// view starts its own. Tighter limits on the Blade engine still apply.
///
/// The directly registered Blade engine can mint bound region selections during this render.
/// Forward the enclosing callback's request to share resource counters and active view depth.
/// For stacks and once keys to cross the view boundary, attach a fresh render state to the
/// outermost view's budget and render that view with this function too.
///
/// Each invocation renders a private clone of the supplied view. Reentrant
/// renders, including renders of the original view, do not claim its handoff.
/// Keep attached old input from custom request transforms bounded for the clone.
/// The result distinguishes plain text from trusted HTML.
///
/// # Example
///
/// ```
/// use laravel::view::view;
/// use oxblade::engine::{Limits, RenderBudget, RenderState, RequestContext};
/// use oxblade_laravel::{RenderedView, render_view_with_request};
///
/// # #[allow(dead_code)]
/// fn render_page() -> laravel::Result<RenderedView> {
///     // Run inside the Laravel application with Blade registered.
///     let request = RequestContext::default()
///         .with_budget(RenderBudget::new(Limits::default()).with_render_state(RenderState::new()));
///     render_view_with_request(&view("dashboard", ()), &request)
/// }
/// ```
///
/// # Errors
///
/// Returns the usual view error, or an error if there is no Laravel application context,
/// the data is too deep to clone, Blade did not render the view, or the registered engine
/// replaced Blade's return value.
pub fn render_view_with_request(
    view: &View,
    request: &RequestContext<'_>,
) -> laravel::Result<RenderedView> {
    render_explicit_view(view, request, RenderMode::Value, None)?.value()
}

/// Renders a named Blade view as clean HTML with deferred response marker sites.
///
/// Like [render_view_with_request], this uses the application's registered engine
/// and the supplied request budget. Sites require both registration and a marker
/// request flag. Forward the exact carrier for replay. Single-fragment views
/// created with [`View::fragment`] are supported and keep deferred marker sites
/// inside the selected `@fragment`. Plain-text views, mail transformations, and
/// internal multi-view operations (`render_sections`, `render_each`, `fragments`)
/// cannot produce marked HTML.
pub fn render_view_marked_with_request(
    view: &View,
    request: &RequestContext<'_>,
) -> laravel::Result<MarkedHtml> {
    render_explicit_view(view, request, RenderMode::Marked, None)?.marked()
}

/// Renders a named Laravel view with an explicit Oxblade request and top-level native values.
///
/// Works like [`render_view_with_request`], layering engine-native values (such as an
/// [`oxblade::attributes::AttributeBag`] wrapped with [`oxblade::value::Value::object`]) over
/// the view's JSON data for this single render.
///
/// Native values are visible **only** to this top-level view. Nested `@include`s, components,
/// and layouts do not implicitly inherit them unless the template passes them explicitly (for
/// example, `@include('partial', { attributes: attributes })` or `<x-child :attributes="attributes" />`).
/// The supplied [`View`]'s JSON data is never mutated, and passing an `AttributeBag` keeps its
/// bag methods (such as `merge()` and `class()`) and normal attribute escaping intact. Method
/// calls on supplied `AttributeBag` values route through Oxblade's standard attribute-bag method
/// dispatcher (`Bag` in `oxblade::render::components::attributes`), so any built-in or custom bag
/// methods registered on that dispatcher apply uniformly to both component and top-level bags.
///
/// # Example
///
/// ```
/// use laravel::view::view;
/// use oxblade::{
///     attributes::{AttributeBag, AttributeValue, Attributes},
///     engine::RequestContext,
///     value::{Value, ValueMap},
/// };
/// use oxblade_laravel::{RenderedView, render_view_with_request_and_values};
///
/// # #[allow(dead_code)]
/// fn render_button(request: &RequestContext<'_>) -> laravel::Result<RenderedView> {
///     let mut attrs = Attributes::new();
///     attrs.insert("class".into(), AttributeValue::Text("btn".into()));
///     let mut values = ValueMap::new();
///     values.insert("attributes".into(), Value::object(AttributeBag::new(attrs)));
///     render_view_with_request_and_values(&view("button", ()), request, values)
/// }
/// ```
///
/// # Errors
///
/// Returns the same errors as [`render_view_with_request`], or a render error if a supplied
/// native value exceeds the owned-data depth limit.
pub fn render_view_with_request_and_values(
    view: &View,
    request: &RequestContext<'_>,
    values: ValueMap<'static>,
) -> laravel::Result<RenderedView> {
    let values = oxblade::value::__check_owned_layer(values)
        .map_err(|error| TemplateError::new(&error.message, view.name()).caused_by(error))?;
    render_explicit_view(view, request, RenderMode::Value, Some(values))?.value()
}

/// Renders a named Blade view with top-level native values and deferred response marker sites.
///
/// Combines [`render_view_marked_with_request`] and [`render_view_with_request_and_values`]:
/// supplied native values (such as an [`oxblade::attributes::AttributeBag`]) are layered over the
/// view's JSON data strictly for this top-level render while recording deferred response marker
/// sites when registered and requested.
///
/// # Errors
///
/// Returns the same errors as [`render_view_marked_with_request`], or a render error if a supplied
/// native value exceeds the owned-data depth limit.
pub fn render_view_marked_with_request_and_values(
    view: &View,
    request: &RequestContext<'_>,
    values: ValueMap<'static>,
) -> laravel::Result<MarkedHtml> {
    let values = oxblade::value::__check_owned_layer(values)
        .map_err(|error| TemplateError::new(&error.message, view.name()).caused_by(error))?;
    render_explicit_view(view, request, RenderMode::Marked, Some(values))?.marked()
}

fn render_explicit_view(
    view: &View,
    request: &RequestContext<'_>,
    mode: RenderMode,
    values: Option<ValueMap<'static>>,
) -> laravel::Result<RenderProduct> {
    require_application()?;
    for (_, value) in view.data().iter() {
        crate::input::validate(value)?;
    }
    // A caller can reenter the original View. Only this invocation can render its
    // private copy, whose live name allocation Laravel borrows for Template::name.
    dispatch(&view.clone(), request.budget.clone(), mode, values)
}

/// Renders only the selected region as a marker-free value.
///
/// Use [`render_region_response_with_request`] for a terminal HTTP response.
///
/// Keep the value from [`oxblade::region::Region::bound_selection`] in trusted host
/// state at an explicit response mount. Unbound selections from
/// [`oxblade::region::Region::selection`] are never accepted here. The
/// defining source can be an include or component. Its surrounding template is
/// not executed and supplies no view locals. The region callback receives the
/// supplied state, request facts and effective budget, including any shared
/// allowance or attached render state. Both engine and environment limits apply.
/// Use the same application and engine that minted the selection. Remount after
/// replacing the engine, or re-mint from a [trusted descriptor](remint_region_selection).
/// A plain-text mount stays plain text on update.
/// Use [`RequestContext::with_context_attachment`] with a [`crate::Abilities`]
/// snapshot for subject-specific policy checks. A flat request ability can only answer a global check.
///
/// Register [`crate::BladeEngine`] directly through [`crate::BladeServiceProvider`].
/// A custom engine wrapper cannot dispatch selected renders. The result
/// distinguishes trusted HTML from unescaped plain text.
///
/// # Example
///
/// ```
/// use oxblade::{engine::RequestContext, region::{RegionSelection, RegionState}};
/// use oxblade_laravel::{RenderedView, render_region_with_request};
///
/// fn update(selection: &RegionSelection, request: &RequestContext<'_>)
///     -> laravel::Result<RenderedView>
/// {
///     render_region_with_request(selection, &RegionState::default(), request)
/// }
/// ```
///
/// # Errors
/// Returns the core load error for an unbound, missing, stale or incompatible selection,
/// or a render error. Also fails outside a Laravel application.
pub fn render_region_with_request(
    selection: &RegionSelection,
    state: &RegionState,
    request: &RequestContext<'_>,
) -> laravel::Result<RenderedView> {
    render_selected(selection, state, request, RenderMode::Value, None)?.value()
}

/// Renders only the selected region as a marker-free value with top-level native values.
///
/// Works like [`render_region_with_request`], layering supplied native values (such as an
/// [`oxblade::attributes::AttributeBag`]) over the region callback's body scope for this selected
/// region only. Nested `@include`s, components, layouts, and nested inline regions do not
/// implicitly inherit these values unless passed explicitly.
///
/// # Errors
///
/// Returns the same errors as [`render_region_with_request`], or a render error if a supplied
/// native value exceeds the owned-data depth limit.
pub fn render_region_with_request_and_values(
    selection: &RegionSelection,
    state: &RegionState,
    request: &RequestContext<'_>,
    values: ValueMap<'static>,
) -> laravel::Result<RenderedView> {
    let values = oxblade::value::__check_owned_layer(values)
        .map_err(|error| TemplateError::new(&error.message, "<Blade region>").caused_by(error))?;
    render_selected(selection, state, request, RenderMode::Value, Some(values))?.value()
}

/// Renders the selected region with deferred response marker sites.
///
/// The same selection checks as [render_region_with_request] apply. A
/// plain-text region cannot produce marked HTML. For a terminal update
/// response use [render_region_response_with_request].
pub fn render_region_marked_with_request(
    selection: &RegionSelection,
    state: &RegionState,
    request: &RequestContext<'_>,
) -> laravel::Result<MarkedHtml> {
    render_selected(selection, state, request, RenderMode::Marked, None)?.marked()
}

/// Renders the selected region with top-level native values and deferred response marker sites.
///
/// Combines [`render_region_marked_with_request`] and [`render_region_with_request_and_values`].
///
/// # Errors
///
/// Returns the same errors as [`render_region_marked_with_request`], or a render error if a
/// supplied native value exceeds the owned-data depth limit.
pub fn render_region_marked_with_request_and_values(
    selection: &RegionSelection,
    state: &RegionState,
    request: &RequestContext<'_>,
    values: ValueMap<'static>,
) -> laravel::Result<MarkedHtml> {
    let values = oxblade::value::__check_owned_layer(values)
        .map_err(|error| TemplateError::new(&error.message, "<Blade region>").caused_by(error))?;
    render_selected(selection, state, request, RenderMode::Marked, Some(values))?.marked()
}

/// Renders the selected region as a terminal HTTP response, not an HTML value.
///
/// Use [`render_region_with_request`] if the result will be inspected or assembled
/// into other markup.
///
/// # Errors
/// Returns the same selection and render failures as [`render_region_with_request`].
pub fn render_region_response_with_request(
    selection: &RegionSelection,
    state: &RegionState,
    request: &RequestContext<'_>,
) -> laravel::Result<laravel::http::Response> {
    use laravel::http::IntoResponse as _;
    Ok(
        match render_selected(selection, state, request, RenderMode::Response, None)?.value()? {
            RenderedView::Html(html) => html.into_response(),
            RenderedView::PlainText(text) => text.into_response(),
        },
    )
}

/// Renders the selected region as a terminal HTTP response with top-level native values.
///
/// Combines [`render_region_response_with_request`] and [`render_region_with_request_and_values`]:
/// supplied native values are visible only to the selected region's body while preserving response
/// instrumentation and marker finalization.
///
/// # Errors
///
/// Returns the same errors as [`render_region_response_with_request`], or a render error if a
/// supplied native value exceeds the owned-data depth limit.
pub fn render_region_response_with_request_and_values(
    selection: &RegionSelection,
    state: &RegionState,
    request: &RequestContext<'_>,
    values: ValueMap<'static>,
) -> laravel::Result<laravel::http::Response> {
    use laravel::http::IntoResponse as _;
    let values = oxblade::value::__check_owned_layer(values)
        .map_err(|error| TemplateError::new(&error.message, "<Blade region>").caused_by(error))?;
    Ok(
        match render_selected(
            selection,
            state,
            request,
            RenderMode::Response,
            Some(values),
        )?
        .value()?
        {
            RenderedView::Html(html) => html.into_response(),
            RenderedView::PlainText(text) => text.into_response(),
        },
    )
}

fn render_selected(
    selection: &RegionSelection,
    state: &RegionState,
    request: &RequestContext<'_>,
    mode: RenderMode,
    values: Option<ValueMap<'static>>,
) -> laravel::Result<RenderProduct> {
    require_application()?;
    let config = laravel::config();
    let origin = RegionOrigins::current(&config, selection);
    let budget = origin.as_ref().map_or_else(
        || {
            request
                .budget
                .clone()
                .unwrap_or_else(|| RenderBudget::new(Default::default()))
        },
        |(engine, _)| engine.region_budget(request.budget.as_ref()),
    );
    let entry = RegionEntry::charge(budget)
        .map_err(|error| TemplateError::new(&error.message, "<Blade region>").caused_by(error))?;
    let Some((engine, finder)) = origin else {
        return Err(stale_region());
    };
    engine.render_selected(
        &finder,
        &config,
        crate::engine::SelectedRegion {
            selection,
            state,
            request,
            entry,
        },
        mode,
        values,
    )
}

/// Checks that a live selection can still enter its region in this application.
///
/// Run this compile-only preflight before dispatching actions for a saved mount.
/// It runs neither the caller nor the region and evaluates no expressions. A
/// successful check is not a reservation: rendering rechecks the current source
/// and can still fail if it changed after the check.
///
/// # Errors
///
/// Returns the stale-selection load error for an unbound, foreign, missing or
/// changed selection. Preparation and compilation remain subject to limits.
pub fn check_region_selection(selection: &RegionSelection) -> laravel::Result<()> {
    check_selection(selection, None)
}

/// Checks a live selection while drawing from an existing render allowance.
///
/// See [`check_region_selection`] for the preflight and its freshness guarantee.
pub fn check_region_selection_with_budget(
    selection: &RegionSelection,
    budget: &RenderBudget,
) -> laravel::Result<()> {
    check_selection(selection, Some(budget))
}

fn check_selection(
    selection: &RegionSelection,
    budget: Option<&RenderBudget>,
) -> laravel::Result<()> {
    let config = Context::current().map(|_| laravel::config());
    let origin = config
        .as_ref()
        .and_then(|config| RegionOrigins::current(config, selection));
    let entry = charge_preflight(origin.as_ref().map(|(engine, _)| engine.as_ref()), budget)?;
    let (engine, finder) = origin.ok_or_else(stale_region)?;
    let config = config.ok_or_else(stale_region)?;
    engine.check_selection(&finder, &config, selection, entry)
}

/// Re-mints a bound selection using the current application's registered Blade engine.
///
/// The trusted descriptor must come from server-side mount state or from a
/// snapshot authenticated by the host. This only reopens and compiles the
/// defining source. It does not evaluate expressions, run the region callback,
/// or render any view. In Laravel 0.4, call [`crate::warm`] in the booted
/// callback to capture the finder before the first ordinary Blade render.
///
/// # Errors
///
/// Returns the existing stale-selection load error outside a Laravel application,
/// without a directly registered Blade engine, or if the catalogue, revisions,
/// configuration or entry no longer match. Resource limit errors are preserved.
pub fn remint_region_selection(
    descriptor: &SelectionDescriptor,
) -> laravel::Result<RegionSelection> {
    remint(descriptor, None)
}

/// Re-mints a trusted descriptor while drawing from an existing render allowance.
///
/// As with [`remint_region_selection`], the current engine and environment also
/// apply their limits. An attempt charges one expansion unit and meters work
/// before hashing or compiling the source.
pub fn remint_region_selection_with_budget(
    descriptor: &SelectionDescriptor,
    budget: &RenderBudget,
) -> laravel::Result<RegionSelection> {
    remint(descriptor, Some(budget))
}

fn remint(
    descriptor: &SelectionDescriptor,
    budget: Option<&RenderBudget>,
) -> laravel::Result<RegionSelection> {
    let config = Context::current().map(|_| laravel::config());
    let registered = config.as_ref().and_then(RegisteredBlade::current);
    let entry = charge_preflight(
        registered
            .as_ref()
            .map(|registered| registered.engine.as_ref()),
        budget,
    )?;
    let registered = registered.ok_or_else(stale_region)?;
    let config = config.ok_or_else(stale_region)?;
    let finder = registered.finder().ok_or_else(stale_region)?;
    let engine = &registered.engine;
    let (selection, identity) = engine.remint(&finder, &config, descriptor, entry)?;
    RegionOrigins::record(&config, &finder, identity, &Arc::downgrade(engine));
    Ok(selection)
}

fn charge_preflight(
    engine: Option<&crate::BladeEngine>,
    budget: Option<&RenderBudget>,
) -> laravel::Result<RegionEntry> {
    let budget = engine.map_or_else(
        || {
            budget
                .cloned()
                .unwrap_or_else(|| RenderBudget::new(Default::default()))
        },
        |engine| engine.region_budget(budget),
    );
    RegionEntry::charge(budget).map_err(|error| {
        TemplateError::new(&error.message, "<Blade region>")
            .caused_by(error)
            .into()
    })
}

fn stale_region() -> laravel::Error {
    let message = "missing or stale region selection";
    TemplateError::new(message, "<Blade region>")
        .caused_by(Error::new(ErrorKind::Load, message, None))
        .into()
}

// Only the framework's `blade.html` slot holds a strong reference to this
// wrapper. A provider or command may keep the underlying engine alive after
// an override, but that cannot authorize re-minting.
pub(crate) struct RegisteredBlade {
    pub(crate) engine: Arc<crate::BladeEngine>,
    finder: OnceLock<Weak<ViewFinder>>,
}

type RegisteredApp = (Weak<Config>, Weak<RegisteredBlade>);
static REGISTRATIONS: Mutex<Vec<RegisteredApp>> = Mutex::new(Vec::new());

impl RegisteredBlade {
    pub(crate) fn new(engine: Arc<crate::BladeEngine>) -> Self {
        Self {
            engine,
            finder: OnceLock::new(),
        }
    }

    pub(crate) fn record(app: &Arc<Config>, slot: &Weak<Self>) {
        if slot.strong_count() == 0 {
            return;
        }
        let mut registrations = REGISTRATIONS.lock().unwrap_or_else(PoisonError::into_inner);
        registrations.retain(|(app, slot)| app.strong_count() > 0 && slot.strong_count() > 0);
        registrations.push((Arc::downgrade(app), slot.clone()));
    }

    pub(crate) fn current(app: &Arc<Config>) -> Option<Arc<Self>> {
        let app = Arc::downgrade(app);
        let registrations = REGISTRATIONS.lock().unwrap_or_else(PoisonError::into_inner);
        registrations.iter().find_map(|(registered_app, slot)| {
            registered_app
                .ptr_eq(&app)
                .then(|| slot.upgrade())
                .flatten()
        })
    }

    pub(crate) fn finder(&self) -> Option<Arc<ViewFinder>> {
        self.finder.get()?.upgrade()
    }
}

impl Engine for RegisteredBlade {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        // Laravel 0.4 lends out its actual finder only during engine dispatch.
        let warmup = crate::warming::claim(self, template)?;
        let _ = self.finder.set(Arc::downgrade(template.finder()));
        if let Some(captured) = warmup {
            captured.set(
                self.finder()
                    .is_some_and(|finder| Arc::ptr_eq(&finder, template.finder())),
            );
            return Ok(Html::raw(""));
        }
        self.engine.render(template)
    }
}

// Only a directly registered BladeEngine can record a mount. This registry is
// weak and keyed by the live application, not by cloned Config sections.
pub(crate) struct RegionOrigins;
static ORIGINS: Mutex<Vec<RegionOrigin>> = Mutex::new(Vec::new());

struct RegionOrigin {
    app: Weak<Config>,
    engine: Weak<crate::BladeEngine>,
    finder: Weak<ViewFinder>,
    identity: RegionIdentity,
}

impl RegionOrigins {
    #[cfg(test)]
    pub(crate) fn entries_for(app: &Arc<Config>) -> usize {
        let app = Arc::downgrade(app);
        ORIGINS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|origin| origin.app.ptr_eq(&app))
            .count()
    }

    pub(crate) fn record(
        app: &Arc<Config>,
        finder: &Arc<ViewFinder>,
        identity: RegionIdentity,
        engine: &Weak<crate::BladeEngine>,
    ) {
        if !identity.matches(identity) {
            return;
        }
        let app = Arc::downgrade(app);
        let mut origins = ORIGINS.lock().unwrap_or_else(PoisonError::into_inner);
        origins.retain(|origin| origin.app.strong_count() > 0 && origin.engine.strong_count() > 0);
        if !origins
            .iter()
            .any(|origin| origin.app.ptr_eq(&app) && origin.identity.matches(identity))
        {
            origins.push(RegionOrigin {
                app,
                engine: engine.clone(),
                finder: Arc::downgrade(finder),
                identity,
            });
        }
    }

    fn current(
        app: &Arc<Config>,
        selection: &RegionSelection,
    ) -> Option<(Arc<crate::BladeEngine>, Arc<ViewFinder>)> {
        let app = Arc::downgrade(app);
        let origins = ORIGINS.lock().unwrap_or_else(PoisonError::into_inner);
        let origin = origins
            .iter()
            .find(|origin| origin.app.ptr_eq(&app) && selection.belongs_to(origin.identity))?;
        Some((origin.engine.upgrade()?, origin.finder.upgrade()?))
    }
}

fn require_application() -> laravel::Result<()> {
    Context::current()
        .ok_or_else(|| crate::fail("rendering a view requires a Laravel application context"))?;
    Ok(())
}

struct PendingDispatch {
    result: Rc<Cell<Option<RenderProduct>>>,
    carrier: String,
    _restore: RestorePending,
}

#[inline(never)]
fn begin_pending_render(
    view: &View,
    budget: Option<RenderBudget>,
    mode: RenderMode,
    values: Option<ValueMap<'static>>,
) -> laravel::Result<PendingDispatch> {
    let result = Rc::new(Cell::new(None));
    let id = NEXT_INVOCATION
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| crate::fail("explicit Blade invocation identities exhausted"))?;
    let carrier = format!("<!--oxblade:explicit-render:{id}-->");
    let pending = PendingRender {
        target: LiveViewIdentity::of(view),
        budget,
        mode,
        values,
        result: Rc::clone(&result),
        carrier: carrier.clone(),
    };
    let restore = RestorePending(PENDING.with(|slot| slot.replace(Some(pending))));
    Ok(PendingDispatch {
        result,
        carrier,
        _restore: restore,
    })
}

#[inline(never)]
fn finish_pending_render(
    result: Rc<Cell<Option<RenderProduct>>>,
    carrier: &str,
    returned: Html,
) -> laravel::Result<RenderProduct> {
    let rendered = result
        .take()
        .ok_or_else(|| crate::fail("the selected view was not rendered by the Blade engine"))?;
    if returned.as_str() != carrier {
        return Err(crate::fail(
            "the registered engine replaced the explicit Blade render result",
        ));
    }
    Ok(rendered)
}

#[inline(never)]
fn dispatch(
    view: &View,
    budget: Option<RenderBudget>,
    mode: RenderMode,
    values: Option<ValueMap<'static>>,
) -> laravel::Result<RenderProduct> {
    let pending = begin_pending_render(view, budget, mode, values)?;
    let returned = view.render()?;
    finish_pending_render(pending.result, &pending.carrier, returned)
}

static NEXT_INVOCATION: AtomicU64 = AtomicU64::new(0);

// View::render owns Template creation and has no engine-argument hook. Transfer only
// the owned budget at engine entry. Only the innermost invocation is visible.
thread_local! {
    static PENDING: RefCell<Option<PendingRender>> = const { RefCell::new(None) };
}

pub(crate) struct PendingRender {
    target: LiveViewIdentity,
    pub(crate) budget: Option<RenderBudget>,
    pub(crate) mode: RenderMode,
    pub(crate) values: Option<ValueMap<'static>>,
    result: Rc<Cell<Option<RenderProduct>>>,
    carrier: String,
}

impl PendingRender {
    pub(crate) fn complete(self, rendered: RenderProduct) -> Html {
        self.result.set(Some(rendered));
        Html::raw(self.carrier)
    }
}

/// Identifies a live view by the allocation address of its name buffer.
///
/// Laravel borrows that buffer for `Template::name`. The match compares addresses,
/// never name text or dereferenced pointers. Store this identity only in a guarded
/// handoff whose matching scope ends before the view is dropped, so a later
/// allocation cannot reuse the address and match. The existing holders are
/// `PendingRender` under `RestorePending`, the response under `ResponseScope`,
/// and recipe capture's `Pending` under `Attempt`. New holders must follow the
/// same RAII pattern. The type itself does not enforce the lifetime.
pub(crate) struct LiveViewIdentity(*const u8);

impl LiveViewIdentity {
    pub(crate) fn of(view: &View) -> Self {
        Self(view.name().as_ptr())
    }

    pub(crate) fn matches(&self, name: &str) -> bool {
        // Empty strings need not have distinct allocations.
        !name.is_empty() && std::ptr::eq(self.0, name.as_ptr())
    }
}

pub(crate) fn take_pending_render(name: &str) -> Option<PendingRender> {
    PENDING.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot
            .as_ref()
            .is_some_and(|pending| pending.target.matches(name))
        {
            slot.take()
        } else {
            None
        }
    })
}

struct RestorePending(Option<PendingRender>);

impl Drop for RestorePending {
    fn drop(&mut self) {
        PENDING.with(|slot| slot.replace(self.0.take()));
    }
}
