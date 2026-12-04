//! oxblade: Blade templates for Rust.
//!
//! Blade's markup and directives, Laravel's helpers, Rust's expressions. See `docs/SPEC.md`.

pub mod span;
pub mod error;
pub mod ast;
pub mod lexer;
pub mod syntax;
pub mod parser;
pub mod value;
pub mod eval;
pub mod library;
pub mod encode;
pub mod attributes;
pub mod shape;
pub mod compile;
pub mod render;
pub mod engine;
pub mod loader;
pub mod check;
pub mod translate;
