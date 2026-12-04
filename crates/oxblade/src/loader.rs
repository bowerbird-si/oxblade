//! View source loading contract. Implementations resolve names and namespaces.

use crate::error::Result;
use std::sync::Arc;

/// An owned view source, suitable for file-backed and embedded templates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Filename or logical name used in diagnostics.
    pub name: String,
    /// Original template text.
    pub text: Arc<str>,
}

impl Source {
    /// Constructs a named template source.
    pub fn new(name: impl Into<String>, text: impl Into<Arc<str>>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
        }
    }
}

/// Resolves a view name to its source. Implementations own namespace and path lookup.
pub trait Loader {
    /// Loads a view by its logical name.
    fn load(&self, name: &str) -> Result<Source>;
}
