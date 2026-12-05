use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use laravel::view::{Html, View};
use oxblade::{
    engine::{RenderBudget, RequestContext},
    extend::Output,
};

/// The result of rendering a Blade view with an explicit request.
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
/// Forward the enclosing callback's request to share resource counters and active view depth.
/// For stacks and once keys to cross the view boundary, attach a fresh render state to the
/// outermost view's budget and render that view with this function too.
///
/// Only the supplied view receives the request. Reentrant renders of another view,
/// even one with the same name, do not claim the handoff.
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
/// Returns the usual view error, or an error if there is no Laravel application context or
/// the view was not rendered by the Blade engine.
pub fn render_view_with_request(
    view: &View,
    request: &RequestContext<'_>,
) -> laravel::Result<RenderedView> {
    laravel::context::Context::current()
        .ok_or_else(|| crate::fail("rendering a view requires a Laravel application context"))?;
    let result = Rc::new(Cell::new(None));
    let pending = PendingRender {
        // Laravel 0.2 borrows this exact live View's name buffer for Template::name.
        target: view.name().as_ptr(),
        budget: request.budget.clone(),
        result: Rc::clone(&result),
    };
    let _restore = RestorePending(PENDING.with(|slot| slot.replace(Some(pending))));
    let _ = view.render()?;
    result
        .take()
        .ok_or_else(|| crate::fail("the selected view was not rendered by the Blade engine"))
}

// View::render owns Template creation and has no engine-argument hook. Transfer only the
// owned budget handle, not the request's borrowed values. Take it at engine entry so
// further Laravel renders from callbacks only inherit when they explicitly ask to.
thread_local! {
    static PENDING: RefCell<Option<PendingRender>> = const { RefCell::new(None) };
}

pub(crate) struct PendingRender {
    target: *const u8,
    pub(crate) budget: Option<RenderBudget>,
    result: Rc<Cell<Option<RenderedView>>>,
}

impl PendingRender {
    pub(crate) fn complete(self, rendered: RenderedView) {
        self.result.set(Some(rendered));
    }
}

pub(crate) fn take_pending_render(name: &str) -> Option<PendingRender> {
    // Empty strings need not have distinct allocations.
    if name.is_empty() {
        return None;
    }
    PENDING.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot
            .as_ref()
            .is_some_and(|pending| std::ptr::eq(pending.target, name.as_ptr()))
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
