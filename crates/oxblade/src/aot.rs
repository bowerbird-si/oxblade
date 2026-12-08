//! Ahead-of-time (AOT) Blade-to-Rust compilation.
//!
//! Compile `.blade.html` templates at Cargo build time with [`Builder`] (using oxblade's own
//! parser, with no raw Rust escape hatch), then include the generated macros with
//! [`crate::include_compiled_templates!`].

mod builder;
mod codegen;
mod json_ser;
mod ops;
pub mod rt;

pub use builder::Builder;
pub use codegen::compile_views;
pub use rt::{AotBudget, CompiledTemplate};
