use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use laravel::{
    config::Config,
    context::Context,
    view::{Html, TemplateError, View, ViewFinder},
};
use oxblade::{
    engine::{RenderBudget, RequestContext},
    error::{Error, ErrorKind},
    extend::Output,
    region::{RegionEntry, RegionIdentity, RegionSelection, RegionState},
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
///     let request = RequestContext {
///         budget: Some(RenderBudget::new(Limits::default()).with_render_state(RenderState::new())),
///         ..Default::default()
///     };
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
    require_application()?;
    for (_, value) in view.data().iter() {
        crate::input::validate(value)?;
    }
    // A caller can reenter the original View. Only this invocation can render its
    // private copy, whose live name allocation Laravel borrows for Template::name.
    dispatch(&view.clone(), request.budget.clone())
}

/// Renders only the selected region through the application's registered Blade engine.
///
/// Keep the value from [`oxblade::region::Region::bound_selection`] in trusted host
/// state at an explicit response mount. Unbound selections from
/// [`oxblade::region::Region::selection`] are never accepted here. The
/// defining source can be an include or component. Its surrounding template is
/// not executed and supplies no view locals. The region callback receives the
/// supplied state, request facts and effective budget, including any shared
/// allowance or attached render state. Both engine and environment limits apply.
/// Use the same application and engine that minted the selection. Remount after
/// replacing the engine. A plain-text mount stays plain text on update.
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
        |(engine, _)| engine.region_budget(request),
    );
    let entry = RegionEntry::charge(budget)
        .map_err(|error| TemplateError::new(&error.message, "<Blade region>").caused_by(error))?;
    let Some((engine, finder)) = origin else {
        return Err(
            TemplateError::new("missing or stale region selection", "<Blade region>")
                .caused_by(Error::new(
                    ErrorKind::Load,
                    "missing or stale region selection",
                    None,
                ))
                .into(),
        );
    };
    engine.render_selected(&finder, &config, selection, state, request, entry)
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

fn dispatch(view: &View, budget: Option<RenderBudget>) -> laravel::Result<RenderedView> {
    let result = Rc::new(Cell::new(None));
    let id = NEXT_INVOCATION
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| crate::fail("explicit Blade invocation identities exhausted"))?;
    let carrier = format!("<!--oxblade:explicit-render:{id}-->");
    let pending = PendingRender {
        target: LiveViewIdentity::of(view),
        budget,
        result: Rc::clone(&result),
        carrier: carrier.clone(),
    };
    let _restore = RestorePending(PENDING.with(|slot| slot.replace(Some(pending))));
    let returned = view.render()?;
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

static NEXT_INVOCATION: AtomicU64 = AtomicU64::new(0);

// View::render owns Template creation and has no engine-argument hook. Transfer only
// the owned budget at engine entry. Only the innermost invocation is visible.
thread_local! {
    static PENDING: RefCell<Option<PendingRender>> = const { RefCell::new(None) };
}

pub(crate) struct PendingRender {
    target: LiveViewIdentity,
    pub(crate) budget: Option<RenderBudget>,
    result: Rc<Cell<Option<RenderedView>>>,
    carrier: String,
}

impl PendingRender {
    pub(crate) fn complete(self, rendered: RenderedView) -> Html {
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
