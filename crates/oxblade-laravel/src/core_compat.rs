//! Compatibility shim isolating the three `laravel-rust-core` internals that have
//! no public equivalent in `laravel-rust` 0.3:
//!
//! 1. Synchronous typed request-local storage (`Context::current()?.request()?.local()`).
//! 2. Detecting a `PendingError` response produced by `View::into_response` on header errors.
//! 3. Running a synchronous closure in a fresh application-only context (`of_application().sync_scope`).

use std::sync::Arc;

use laravel::{context::Context, http::Response};
use laravel_core::{context::Internals as _, errors::report::PendingError};

/// Returns the active HTTP request's typed local slot, or `None` outside a request.
pub(crate) fn request_local<T: Default + Send + Sync + 'static>() -> Option<Arc<T>> {
    Some(Context::current()?.request()?.local())
}

/// Reports whether `response` carries Laravel's pending-error extension.
pub(crate) fn is_pending_error(response: &Response) -> bool {
    response.extensions().get::<PendingError>().is_some()
}

/// Runs `run` synchronously inside a fresh application-only context derived from `context`.
pub(crate) fn in_fresh_application_context<R>(context: &Context, run: impl FnOnce() -> R) -> R {
    context.of_application().sync_scope(run)
}
