//! oxblade: Blade templates for Rust.
//!
//! Blade's markup and directives, Laravel's helpers, Rust's expressions. See `design/SPEC.md`.
//!
//! All five opt-out Cargo features (`markdown`, `format`, `check`, `derive`, `structural`) are
//! enabled by default. Standalone applications that only need the core template engine can set
//! `default-features = false` and opt back into individual features such as `derive` (for
//! `#[derive(TemplateData)]`, `#[derive(Shape)]`, `#[oxblade::methods]`, etc.).

#[doc(hidden)]
pub mod ast;
pub mod attributes;
#[doc(hidden)]
pub mod data_json;
pub mod encode;
pub mod error;
#[doc(hidden)]
pub mod implicit;
#[doc(hidden)]
pub mod lexer;
pub mod loader;
pub mod native;
#[doc(hidden)]
pub mod parser;
pub mod region;
pub mod shape;
pub mod span;
#[doc(hidden)]
pub mod syntax;
pub mod value;
extern crate self as oxblade;
pub use extend::MarkedHtml;
pub use native::TemplateData;
#[cfg(feature = "check")]
#[doc(hidden)]
#[macro_export]
macro_rules! __oxblade_submit_check_metadata {
    ($($item:tt)*) => {
        $($item)*
    };
}

#[cfg(not(feature = "check"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __oxblade_submit_check_metadata {
    ($($item:tt)*) => {};
}

#[cfg(feature = "derive")]
pub use oxblade_macros::{component, expose, methods};
pub use shape::{Html, Shape, Shared, Text, View, view};
#[cfg(feature = "check")]
pub mod check;
/// Template closures: block bodies that a package binds in the view as callable values.
pub mod closures;
pub mod collections;
#[doc(hidden)]
pub mod compile;
pub mod engine;
#[doc(hidden)]
pub mod eval;
pub use eval::Helper;
pub mod extend;
#[cfg(feature = "format")]
pub mod formatting;
pub mod library;
pub(crate) mod php_compat;
#[doc(hidden)]
pub mod render;
pub(crate) mod restricted;
pub mod translate;
