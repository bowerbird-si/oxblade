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

    /// Applies final processing within the supplied byte ceiling.
    ///
    /// An HTML theme overrides the default theme for this render.
    pub fn finish_bounded(
        self,
        rendered: &str,
        theme: Option<&str>,
        limit: usize,
    ) -> Result<String, crate::LimitExceeded> {
        match self {
            Self::Html => {
                crate::render_html_bounded(rendered, theme.unwrap_or(crate::DEFAULT_THEME), limit)
            }
            Self::Text => crate::text::render_text_bounded(rendered, limit),
        }
    }

    /// Applies final processing to a rendered Markdown mail layout.
    pub fn finish(self, rendered: &str) -> String {
        match self {
            Self::Html => crate::render_html(rendered),
            Self::Text => crate::render_text(rendered),
        }
    }
}
