use std::sync::Arc;

use crate::{
    engine::EnvironmentBuilder,
    error::{Error, ErrorKind, Result},
    loader::Loader,
    region::Registration,
};

/// Compile-time registration for opt-in structural instrumentation.
#[derive(Clone, Debug)]
pub struct StructuralInstrumentation {
    identity: Registration,
    markers: Option<(Arc<str>, Arc<str>)>,
}

impl StructuralInstrumentation {
    /// Starts a registration with a stable compiler extension identity.
    pub fn new(identity: Registration) -> Self {
        Self {
            identity,
            markers: None,
        }
    }

    /// Configures the opening and closing HTML comments written by enabled renders.
    ///
    /// Each marker must be exactly one comment delimited by `<!--` and `-->`,
    /// without surrounding bytes. The payload cannot contain `--`, begin with
    /// `>` or `->`, or end with `<!-`. The builder validates both markers.
    pub fn markers(mut self, open: impl Into<Arc<str>>, close: impl Into<Arc<str>>) -> Self {
        self.markers = Some((open.into(), close.into()));
        self
    }
}

/// Request-scoped switches for compiled structural instrumentation.
#[derive(Clone, Default, Debug)]
pub struct StructuralRender {
    markers: bool,
    captured: bool,
    #[cfg(any(test, feature = "conformance-markers"))]
    pub(crate) strip_for_conformance: bool,
}

impl StructuralRender {
    /// Creates a configuration with all instrumentation disabled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enables marker writes. Attach this configuration with
    /// [`RenderBudget::with_extension`](crate::engine::RenderBudget::with_extension).
    /// A configuration forwarded from a render callback preserves its
    /// capture suppression, including across threads.
    pub fn markers(mut self, enabled: bool) -> Self {
        self.markers = enabled;
        self
    }
    pub(crate) fn writes_markers(&self) -> bool {
        self.markers && !self.captured
    }

    pub(crate) fn for_capture(&self) -> Self {
        Self {
            captured: true,
            ..self.clone()
        }
    }

    /// Returns stock-equivalent bytes from the instrumented render for conformance.
    ///
    /// Removes only recorded writes, restores their consumed newlines and applies
    /// the stock view trims. The render still incurs the instrumented work.
    #[doc(hidden)]
    #[cfg(any(test, feature = "conformance-markers"))]
    pub fn strip_for_conformance(mut self) -> Self {
        self.strip_for_conformance = true;
        self
    }
}

/// The marker capability and its compilation cache identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MarkerConfig {
    identity: (&'static str, &'static str),
    revision: u8,
    pub(crate) open: Arc<str>,
    pub(crate) close: Arc<str>,
}

impl MarkerConfig {
    // Match CompileConfig's cache identity without changing the existing
    // descriptor digest for environments with no marker registration.
    pub(crate) fn hash_selection(&self, hash: &mut blake3::Hasher) {
        use crate::region::hash_field;

        hash_field(hash, b"structural markers");
        hash_field(hash, self.identity.0.as_bytes());
        hash_field(hash, self.identity.1.as_bytes());
        hash.update(&[self.revision]);
        hash_field(hash, self.open.as_bytes());
        hash_field(hash, self.close.as_bytes());
    }
}

impl<L: Loader> EnvironmentBuilder<L> {
    /// Installs the structural compiler extension.
    ///
    /// # Errors
    ///
    /// Returns an [`ErrorKind::Compile`] error for a second registration, an empty
    /// or whitespace-only identity or version, a registration without a marker
    /// capability, or an invalid opening or closing comment.
    pub fn structural_instrumentation(
        mut self,
        registration: StructuralInstrumentation,
    ) -> Result<Self> {
        fn invalid(message: &str) -> Error {
            Error::new(ErrorKind::Compile, message, None)
        }

        let config = &mut self.0.directives.compile_config;
        if config.markers().is_some() {
            return Err(invalid("duplicate structural instrumentation registration"));
        }
        let identity = (registration.identity.id(), registration.identity.version());
        if identity.0.trim().is_empty() || identity.1.trim().is_empty() {
            return Err(invalid(
                "structural instrumentation requires an identity and version",
            ));
        }
        let Some((open, close)) = registration.markers else {
            return Err(invalid("structural instrumentation requires a capability"));
        };
        if !is_html_comment(&open) || !is_html_comment(&close) {
            return Err(invalid(
                "each structural marker must be one complete HTML comment",
            ));
        }
        config.set_markers(MarkerConfig {
            identity,
            revision: 5,
            open,
            close,
        });
        Ok(self)
    }
}

fn is_html_comment(text: &str) -> bool {
    text.strip_prefix("<!--")
        .and_then(|text| text.strip_suffix("-->"))
        .is_some_and(|payload| {
            !payload.starts_with('>')
                && !payload.starts_with("->")
                && !payload.ends_with("<!-")
                && !payload.contains("--")
        })
}
