//! oxblade: Blade templates for Rust.
//!
//! Blade's markup and directives, Laravel's helpers, Rust's expressions. See `design/SPEC.md`.
//!
//! The template engine is available with the default Cargo features.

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
pub use oxblade_macros::{component, expose, methods};
pub use shape::{Html, Shape, Shared, Text, View, view};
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
pub mod formatting;
pub mod library;
#[doc(hidden)]
pub mod render;
pub(crate) mod restricted;
pub mod translate;
