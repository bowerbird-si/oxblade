use std::{cell::RefCell, collections::BTreeSet, rc::Rc, sync::Arc};

use crate::{
    attributes::AttributeValue,
    engine::EnvironmentBuilder,
    error::{Error, ErrorKind, Result},
    loader::Loader,
    region::Registration,
    span::Span,
};

/// Compile-time registration for opt-in structural instrumentation.
#[derive(Clone, Debug)]
pub struct StructuralInstrumentation {
    identity: Registration,
    markers: Option<(Arc<str>, Arc<str>)>,
    selection: Option<MountSelection>,
}

impl StructuralInstrumentation {
    /// Starts a registration with a stable compiler extension identity.
    pub fn new(identity: Registration) -> Self {
        Self {
            identity,
            markers: None,
            selection: None,
        }
    }

    /// Installs smart-key hook and mount selection rules.
    pub fn smart_keys(mut self, selection: MountSelection) -> Self {
        self.selection = Some(selection);
        self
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
#[derive(Clone, Default)]
pub struct StructuralRender {
    pub(crate) markers: bool,
    pub(crate) frames: bool,
    pub(crate) state: Option<StructuralFrameState>,
    pub(crate) sink: Option<Arc<EventSink>>,
}

impl std::fmt::Debug for StructuralRender {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StructuralRender")
            .field("markers", &self.markers)
            .field("frames", &self.frames)
            .field("has_frame_state", &self.state.is_some())
            .field("has_observer", &self.sink.is_some())
            .finish()
    }
}

impl StructuralRender {
    /// Creates a configuration with all instrumentation disabled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enables interpretation of compiled key hooks.
    ///
    /// On an environment with smart keys registered, enabling frames without
    /// supplying a handle through [`Self::frame_state`] makes the render fail.
    pub fn frames(mut self, enabled: bool) -> Self {
        self.frames = enabled;
        self
    }

    /// Shares a request's live key frames with synchronous renders.
    pub fn frame_state(mut self, state: StructuralFrameState) -> Self {
        self.state = Some(state);
        self
    }

    /// Observes executed hooks without enabling them.
    pub fn observe<F>(mut self, sink: F) -> Self
    where
        F: for<'r> Fn(StructuralEvent<'r>) + Send + Sync + 'static,
    {
        self.sink = Some(Arc::new(sink));
        self
    }

    /// Enables marker writes. Attach this configuration with
    /// [`RenderBudget::with_extension`](crate::engine::RenderBudget::with_extension).
    pub fn markers(mut self, enabled: bool) -> Self {
        self.markers = enabled;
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

impl<L: Loader> EnvironmentBuilder<L> {
    /// Installs the structural compiler extension.
    ///
    /// # Errors
    ///
    /// Returns an [`ErrorKind::Compile`] error for a second registration, an empty
    /// or whitespace-only identity or version, a registration without either
    /// capability, or an invalid opening or closing comment. Smart keys also
    /// reject a selection with no mount selectors, or an invalid component
    /// prefix, directive name, or observed attribute name.
    pub fn structural_instrumentation(
        mut self,
        registration: StructuralInstrumentation,
    ) -> Result<Self> {
        fn invalid(message: &str) -> Error {
            Error::new(ErrorKind::Compile, message, None)
        }

        let config = &mut self.0.directives.compile_config;
        if config.has_structural() {
            return Err(invalid("duplicate structural instrumentation registration"));
        }
        let identity = (registration.identity.id(), registration.identity.version());
        if identity.0.trim().is_empty() || identity.1.trim().is_empty() {
            return Err(invalid(
                "structural instrumentation requires an identity and version",
            ));
        }
        if registration.markers.is_none() && registration.selection.is_none() {
            return Err(invalid("structural instrumentation requires a capability"));
        }
        if let Some((open, close)) = registration.markers {
            if !is_html_comment(&open) || !is_html_comment(&close) {
                return Err(invalid(
                    "each structural marker must be one complete HTML comment",
                ));
            }
            config.set_markers(MarkerConfig {
                identity,
                revision: 2,
                open,
                close,
            });
        }
        if let Some(selection) = registration.selection {
            if selection.prefixes.is_empty() && selection.directives.is_empty() {
                return Err(invalid("smart keys require at least one mount selector"));
            }
            if selection
                .prefixes
                .iter()
                .any(|name| name.is_empty() || !name.bytes().all(crate::lexer::component_name_byte))
                || selection
                    .directives
                    .iter()
                    .any(|name| !directive_selector(name))
                || selection
                    .attribute
                    .as_deref()
                    .is_some_and(|name| crate::attributes::validate_name(name).is_err())
            {
                return Err(invalid("invalid smart key selector"));
            }
            config.set_keys(KeyConfig {
                identity,
                revision: 1,
                selection,
                prefixes: BTreeSet::new(),
                exact: BTreeSet::new(),
                functions: BTreeSet::new(),
            });
        }
        Ok(self)
    }
}

fn directive_selector(name: &str) -> bool {
    let word = |part: &str| !part.is_empty() && part.bytes().all(crate::lexer::word);
    name.split_once("::")
        .map_or_else(|| word(name), |(left, right)| word(left) && word(right))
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

type EventSink = dyn for<'r> Fn(StructuralEvent<'r>) + Send + Sync;

/// Name-based selection of compile-time mount sites and an optional key attribute.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct MountSelection {
    pub(crate) prefixes: BTreeSet<String>,
    pub(crate) directives: BTreeSet<String>,
    pub(crate) attribute: Option<String>,
}

impl MountSelection {
    /// Selects sites resolved by this registered component prefix.
    pub fn prefix(mut self, id: impl Into<String>) -> Self {
        self.prefixes.insert(id.into());
        self
    }

    /// Selects calls to this inline function directive.
    pub fn directive(mut self, name: impl Into<String>) -> Self {
        self.directives.insert(name.into());
        self
    }

    /// Sets the attribute name used by lexical and component bag hooks.
    pub fn observe_attribute(mut self, name: impl Into<String>) -> Self {
        self.attribute = Some(name.into());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct KeyConfig {
    identity: (&'static str, &'static str),
    revision: u8,
    pub(crate) selection: MountSelection,
    pub(crate) prefixes: BTreeSet<String>,
    pub(crate) exact: BTreeSet<String>,
    pub(crate) functions: BTreeSet<String>,
}

impl KeyConfig {
    pub(crate) fn selected_prefix(&self, name: &str) -> bool {
        !self.exact.contains(name)
            && self
                .prefixes
                .iter()
                .filter(|prefix| {
                    name.strip_prefix(prefix.as_str())
                        .and_then(|s| s.strip_prefix('-'))
                        .is_some_and(|s| !s.is_empty())
                })
                .max_by_key(|prefix| prefix.len())
                .is_some_and(|prefix| self.selection.prefixes.contains(prefix))
    }
}

/// Render-local handle created once per request. Clones share live frames.
#[derive(Clone, Debug, Default)]
pub struct StructuralFrameState(pub(crate) Rc<RefCell<FrameFacts>>);

impl StructuralFrameState {
    /// Starts with one empty current frame.
    pub fn new() -> Self {
        Self::default()
    }
}

/// Identity of a selected compiled mount.
#[derive(Clone, Copy, Debug)]
pub struct MountSite<'r> {
    pub(crate) ordinal: u32,
    pub(crate) source_identity: &'r str,
}

impl<'r> MountSite<'r> {
    /// The zero-based ordinal in the defining program.
    pub fn ordinal(&self) -> u32 {
        self.ordinal
    }

    /// The defining logical loader key or diagnostic source name.
    pub fn source_identity(&self) -> &'r str {
        self.source_identity
    }
}

/// Read-only facts at an executed hook or before a callback.
#[derive(Clone, Copy, Debug)]
pub struct StructuralFrames<'r>(pub(crate) &'r FrameFacts);

impl<'r> StructuralFrames<'r> {
    /// All non-null frames in ancestor-to-current order.
    pub fn root_to_current(&self) -> &'r [StructuralFrame] {
        &self.0.frames
    }

    /// Whether the current frame is null after an empty pop.
    pub fn current_is_null(&self) -> bool {
        self.0.current_is_null
    }
}

#[derive(Clone, Debug)]
pub(crate) struct FrameFacts {
    pub(crate) frames: Vec<StructuralFrame>,
    pub(crate) current_is_null: bool,
}

impl Default for FrameFacts {
    fn default() -> Self {
        Self {
            frames: vec![StructuralFrame::empty()],
            current_is_null: false,
        }
    }
}

/// Key facts retained for one loop frame.
#[derive(Clone, Debug)]
pub struct StructuralFrame {
    pub(crate) count: Option<usize>,
    pub(crate) index: Option<usize>,
    pub(crate) attribute: Option<Rc<OwnedAttribute>>,
}

impl StructuralFrame {
    pub(crate) fn empty() -> Self {
        Self {
            count: None,
            index: None,
            attribute: None,
        }
    }

    /// Count of loop openings in this frame, if set.
    pub fn nested_loop_ordinal(&self) -> Option<usize> {
        self.count
    }

    /// Zero-based index of the last started iteration, if set.
    pub fn iteration_index(&self) -> Option<usize> {
        self.index
    }

    /// Last key attribute assigned to this frame, if set.
    pub fn attribute(&self) -> Option<ObservedAttribute<'_>> {
        self.attribute.as_deref().map(OwnedAttribute::borrowed)
    }
}

#[derive(Debug)]
pub(crate) enum OwnedAttribute {
    Text(String, AttributeQuote),
    Bag(AttributeValue),
}

impl OwnedAttribute {
    pub(crate) fn borrowed(&self) -> ObservedAttribute<'_> {
        match self {
            Self::Text(value, quote) => ObservedAttribute::Text {
                value,
                quote: *quote,
            },
            Self::Bag(value) => ObservedAttribute::Bag(value),
        }
    }
}

/// Attribute value observed by a key hook.
#[derive(Debug)]
#[non_exhaustive]
pub enum ObservedAttribute<'r> {
    /// Evaluated lexical recipe and the original quote form.
    #[non_exhaustive]
    Text {
        /// The evaluated key text.
        value: &'r str,
        /// The original quote form.
        quote: AttributeQuote,
    },
    /// A borrowed effective component bag entry.
    Bag(&'r AttributeValue),
}

/// Quote form of a lexical attribute assignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttributeQuote {
    /// Double quotes.
    Double,
    /// Single quotes.
    Single,
}

/// Authored Blade loop form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StructuralLoop {
    /// A foreach loop.
    Foreach,
    /// A foreach loop with an empty arm.
    Forelse,
    /// A for loop.
    For,
    /// A while loop.
    While,
}

/// Executed loop hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoopPhase {
    /// Open a new frame.
    Enter,
    /// Increment the iteration index.
    IterationStart,
    /// Clear the current facts except the iteration index.
    NormalTail,
    /// Restore the top ancestor.
    Leave(LoopLeave),
}

/// Control path that reached a frame close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoopLeave {
    /// Loop exhausted.
    Exhausted,
    /// Empty forelse arm entered.
    ForelseTransition,
    /// Loop exited by a break.
    Break,
}

/// Borrowed notification of a completed structural hook.
#[derive(Debug)]
#[non_exhaustive]
pub enum StructuralEvent<'r> {
    /// A loop hook and its resulting state.
    #[non_exhaustive]
    Loop {
        /// Authored loop kind.
        kind: StructuralLoop,
        /// Hook executed.
        phase: LoopPhase,
        /// Compiled hook position.
        span: Span,
        /// Logical source name.
        source_identity: &'r str,
        /// Facts immediately after this hook.
        frames: StructuralFrames<'r>,
    },
    /// An attribute assignment and its resulting state.
    #[non_exhaustive]
    Attribute {
        /// Observed selector.
        name: &'r str,
        /// Value assigned.
        value: ObservedAttribute<'r>,
        /// Authored assignment or component opener.
        span: Span,
        /// Logical source name.
        source_identity: &'r str,
        /// Facts immediately after this hook.
        frames: StructuralFrames<'r>,
    },
}
