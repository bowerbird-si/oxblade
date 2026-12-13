//! The Laravel for Rust adapter for oxblade.
//!
//! Register [`BladeServiceProvider`] on your Laravel application and configure custom helpers,
//! directives, tag namespaces, or `blade:check` hooks on [`BladeEngine`]:
//!
//! ```
//! use oxblade_laravel::{BladeEngine, BladeServiceProvider};
//!
//! let _provider = BladeServiceProvider::new(|_services| {
//!     BladeEngine::new()
//!         .tag_namespace("ui", "ui::")
//!         .expect("valid namespace")
//!         .extend(|builder| builder.directive("upper", "{{ ({0}).to_uppercase() }}").unwrap())
//! });
//! ```

pub mod pagination;
pub mod translation;

mod abilities;
mod commands;
mod core_compat;
mod engine;
mod facts;
mod finder;
mod helpers;
mod input;
mod nested;
mod packages;
mod provider;
mod recipe;
mod routing;
mod trust;
mod views;
mod warming;

pub use abilities::{Abilities, AbilityChecks, ability};
#[cfg(feature = "check")]
pub use commands::{BladeCheck, CheckResult, check};
pub use engine::BladeEngine;
#[cfg(feature = "mail")]
pub use engine::markdown_mail;
pub use facts::{RequestFacts, method_field};
pub use finder::FinderLoader;
pub use nested::{
    RenderedView, check_region_selection, check_region_selection_with_budget,
    remint_region_selection, remint_region_selection_with_budget,
    render_region_marked_with_request, render_region_marked_with_request_and_values,
    render_region_response_with_request, render_region_response_with_request_and_values,
    render_region_with_request, render_region_with_request_and_values,
    render_view_marked_with_request, render_view_marked_with_request_and_values,
    render_view_with_request, render_view_with_request_and_values,
};
pub use packages::{BladeExtensions, register_blade_extensions, try_register_blade_extensions};
pub use provider::{BladeServiceProvider, InjectedServices};
pub use recipe::{CaptureRenderRecipe, RecordedView, RenderRecipe};
pub use routing::{
    RouteAliases, RouteArguments, asset, current_route_alias, route_is, secure_url,
    share_route_alias, url,
};
pub use translation::effective_locale;
pub use trust::{TRUST_KEY, TrustedNodes, ViewBuilder, prepare_view, view};
pub use views::{
    EachFallback, exists, first, fragments, fragments_if, nest, render_each, render_sections,
    render_unless, render_when,
};
pub use warming::warm;

/// Implementation details used by the adapter's macros.
#[doc(hidden)]
pub mod __private {
    /// Creates an adapter failure as a framework error.
    pub fn fail(message: impl Into<String>) -> laravel::Error {
        std::io::Error::other(message.into()).into()
    }
    /// Parameter conversion used by the alias macro.
    pub use crate::routing::RouteArgument;
    /// Framework URL generation for macro callers.
    pub use laravel::url::route;
}

use __private::fail;
