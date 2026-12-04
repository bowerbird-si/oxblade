//! oxblade: Blade templates for Rust.
//!
//! Blade's markup and directives, Laravel's helpers, Rust's expressions. See `design/SPEC.md`.
//!
//! The template engine is available with the default Cargo features.

pub mod ast;
pub mod attributes;
pub mod encode;
pub mod error;
pub mod lexer;
pub mod loader;
pub mod parser;
pub mod shape;
pub mod span;
pub mod syntax;
pub mod value;
extern crate self as oxblade;
pub use oxblade_macros::{component, expose, methods};
pub use shape::{Html, Shape, Shared, Text, View, view};
pub mod check;
pub mod collections;
pub mod compile;
pub mod engine;
pub mod eval;
pub mod extend;
pub mod formatting;
pub mod library;
pub mod render;
pub mod translate;
