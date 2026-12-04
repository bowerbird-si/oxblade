//! oxblade: Blade templates for Rust.
//!
//! Blade's markup and directives, Laravel's helpers, Rust's expressions. See `docs/SPEC.md`.
//!
//! While work packages are built in parallel, each module group sits behind a `dev-wpNN` feature (see
//! `docs/ARCHITECTURE.md`); the gates are removed as packages are integrated.

#[cfg(feature = "dev-wp01")]
pub mod ast;
#[cfg(feature = "dev-wp04")]
pub mod attributes;
#[cfg(feature = "dev-wp03")]
pub mod encode;
#[cfg(feature = "dev-wp01")]
pub mod error;
#[cfg(feature = "dev-wp01")]
pub mod lexer;
#[cfg(feature = "dev-wp01")]
pub mod loader;
#[cfg(feature = "dev-wp01")]
pub mod parser;
#[cfg(feature = "dev-wp05")]
pub mod shape;
#[cfg(feature = "dev-wp01")]
pub mod span;
#[cfg(feature = "dev-wp01")]
pub mod syntax;
#[cfg(feature = "dev-wp01")]
pub mod value;
#[cfg(feature = "dev-wp05")]
extern crate self as oxblade;
#[cfg(feature = "dev-wp09")]
pub use oxblade_macros::{component, expose, methods};
#[cfg(feature = "dev-wp05")]
pub use shape::{Html, Shape, Shared, Text, View, view};
#[cfg(feature = "dev-wp12")]
pub mod check;
#[cfg(feature = "dev-wp08")]
pub mod collections;
#[cfg(feature = "dev-wp09")]
pub mod compile;
#[cfg(feature = "dev-wp09")]
pub mod engine;
#[cfg(feature = "dev-wp07")]
pub mod eval;
#[cfg(feature = "dev-wp09")]
pub mod extend;
#[cfg(feature = "dev-wpfmt")]
pub mod formatting;
#[cfg(feature = "dev-wp07")]
pub mod library;
#[cfg(feature = "dev-wp09")]
pub mod render;
#[cfg(feature = "dev-wp13")]
pub mod translate;
