//! The component set and final processing for an engine-selected mail format.

use crate::{HTML_COMPONENTS, TEXT_COMPONENTS};

/// Which Markdown mail component set a render should use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Parse Markdown slots and inline the HTML theme in the rendered document.
    Html,
    /// Use the text components and normalize the rendered slots.
    Text,
}

impl Format {
    /// The name of this format's component directory.
    pub fn directory(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Text => "text",
        }
    }

    /// The built-in source for a component in this format.
    pub fn component(self, name: &str) -> Option<&'static str> {
        let components = match self {
            Self::Html => HTML_COMPONENTS,
            Self::Text => TEXT_COMPONENTS,
        };
        components
            .iter()
            .find_map(|&(component, source)| (component == name).then_some(source))
    }

    /// Applies final processing to a rendered Markdown mail layout.
    pub fn finish(self, rendered: &str) -> String {
        match self {
            Self::Html => crate::render_html(rendered),
            Self::Text => crate::render_text(rendered),
        }
    }
}
