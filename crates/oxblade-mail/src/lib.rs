//! Laravel Markdown mail rendering after the Blade components have been rendered.
//!
//! Register the HTML or text components according to the requested mail format.
//! In HTML mode, components call [parse_markdown] where Laravel calls
//! `Markdown::parse`. Pass the resulting document to [render_html].
//! In text mode, the layout calls [strip_tags] on its slots before [render_text]
//! decodes entities and normalises blank lines.
//!
//! The integration supplies the shared `app_name`, `app_url`, `app_locale` and
//! `year` values. Register `mail::parse_markdown` as a trusted HTML helper
//! and adapt `mail::strip_tags` to a trusted fragment in the text render only.
//! Select the mail format explicitly and retain ordinary Blade echo escaping
//! until the text post-processing step.

#![forbid(unsafe_code)]

pub mod engine;
mod html;
mod markdown;
mod style;
mod text;

pub use markdown::parse_markdown;
pub use text::{render_text, strip_tags};

/// Laravel's default Markdown mail theme.
pub const DEFAULT_THEME: &str = include_str!("../resources/views/html/themes/default.css");

macro_rules! components {
    ($format:literal) => {
        components!($format; "button", "footer", "header", "layout", "message", "panel", "subcopy", "table")
    };
    ($format:literal; $($component:literal),+) => {
        &[$(($component, include_str!(concat!(
            "../resources/views/", $format, "/", $component, ".blade.html"
        )))),+]
    };
}

/// Source files for the built-in HTML mail components, keyed by local component name.
pub const HTML_COMPONENTS: &[(&str, &str)] = components!("html");

/// Source files for the built-in plain-text mail components, keyed by local component name.
pub const TEXT_COMPONENTS: &[(&str, &str)] = components!("text");

/// Inline the default theme into the HTML document from the HTML components.
pub fn render_html(component_html: &str) -> String {
    render_html_with_theme(component_html, DEFAULT_THEME)
}

/// Inline a theme into the HTML document from the HTML components.
///
/// Style elements stay in the document, including media queries. External
/// stylesheets are never fetched. Run [parse_markdown] on each Markdown
/// component slot before calling this function.
pub fn render_html_with_theme(component_html: &str, theme: &str) -> String {
    render_html_bounded(component_html, theme, usize::MAX).unwrap_or_default()
}

/// The mail finalizer exceeded its output or inlining work limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LimitExceeded;

impl std::fmt::Display for LimitExceeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("mail finalization limit exceeded")
    }
}

impl std::error::Error for LimitExceeded {}

/// Inlines a theme and serializes the finished HTML within the supplied byte ceiling.
///
/// The limit also bounds intermediate styles and the work spent applying selectors.
pub fn render_html_bounded(
    component_html: &str,
    theme: &str,
    limit: usize,
) -> Result<String, LimitExceeded> {
    if component_html.len() > limit.saturating_mul(16) {
        return Err(LimitExceeded);
    }
    let document = html::parse(&component_html.replace("\\[", "["));
    style::inline(&document, theme, limit)?;
    html::serialize(&document, limit).map_err(|_| LimitExceeded)
}

/// Compiles a regular expression written as a literal in this crate.
///
/// Every pattern passed here is a constant that the crate's tests compile, so a failure is a bug in this
/// crate rather than something a caller can cause or handle.
#[allow(clippy::expect_used)]
pub(crate) fn pattern(source: &str) -> regex::Regex {
    regex::Regex::new(source).expect("a built-in pattern is valid")
}
