//! The Laravel for Rust adapter for oxblade. Owner: WP11.

#[cfg(feature = "dev-wp15")]
pub mod pagination;

#[cfg(feature = "dev-wp11")]
mod abilities;
#[cfg(feature = "dev-wp11")]
mod commands;
#[cfg(feature = "dev-wp11")]
mod engine;
#[cfg(feature = "dev-wp11")]
mod facts;
#[cfg(feature = "dev-wp11")]
mod finder;
#[cfg(feature = "dev-wp11")]
mod helpers;
#[cfg(feature = "dev-wp11")]
mod provider;
#[cfg(feature = "dev-wp11")]
mod routing;
#[cfg(feature = "dev-wp11")]
mod trust;

#[cfg(feature = "dev-wp11")]
pub use abilities::{Abilities, AbilityChecks, ability};
#[cfg(feature = "dev-wp11")]
pub use commands::{BladeCheck, CheckResult, check};
#[cfg(feature = "dev-wp11")]
pub use engine::BladeEngine;
#[cfg(all(feature = "dev-wp11", feature = "mail"))]
pub use engine::markdown_mail;
#[cfg(feature = "dev-wp11")]
pub use facts::{RequestFacts, method_field};
#[cfg(feature = "dev-wp11")]
pub use finder::FinderLoader;
#[cfg(feature = "dev-wp11")]
pub use provider::{BladeServiceProvider, InjectedServices};
#[cfg(feature = "dev-wp11")]
pub use routing::{RouteAliases, RouteArguments, asset, route_is, share_route_alias, url};
#[cfg(feature = "dev-wp11")]
pub use trust::{TRUST_KEY, TrustedNodes, ViewBuilder, prepare_view, view};

/// Implementation details used by the adapter's macros.
#[cfg(feature = "dev-wp11")]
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

#[cfg(feature = "dev-wp11")]
use __private::fail;
