//! Source-aware diagnostics shared by compilation and rendering.
//!
//! ```
//! use oxblade::{
//!     engine::{Environment, Limits, Options},
//!     error::{ErrorKind, LimitKind},
//!     loader::MemoryLoader,
//! };
//! use serde_json::json;
//!
//! let views = MemoryLoader::new().view("big", "{{ text }}");
//! let env = Environment::builder(views)
//!     .options(Options::default().with_limits(Limits::default().with_output(8)))
//!     .build();
//!
//! let err = env
//!     .render_json("big", &json!({ "text": "more than eight bytes" }))
//!     .unwrap_err();
//! assert_eq!(err.kind, ErrorKind::Limit);
//! assert_eq!(err.limit_kind(), Some(LimitKind::Output));
//! ```

use crate::span::{Location, Span};
use std::{cell::Cell, fmt};

mod limits;

#[doc(hidden)]
pub use limits::LimitDiagnostic;
pub(crate) use limits::{
    echo_source_limit, mount_ordinal_limit, restricted_limit, structural_loop_limit,
};

const INVALID_VIEW_DATA_PREFIX: &str = "invalid view data: ";
const LOCATION_PREFIX: &str = " at ";

/// The operation that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// An invalid Blade token.
    Lex,
    /// Invalid template structure.
    Parse,
    /// An invalid expression, statement, or pattern.
    Syntax,
    /// A source could not be loaded.
    Load,
    /// Compilation failed.
    Compile,
    /// A static check failed.
    Check,
    /// Rendering or expression evaluation failed.
    Render,
    /// A configured resource limit was exceeded.
    Limit,
    /// Rendering deliberately stopped through a debug directive.
    DebugAbort,
}

/// The resource or structural limit exceeded by an engine operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LimitKind {
    /// Output or intermediate text exceeded its byte allowance.
    /// Also used for the combined mail-finalization limit.
    Output,
    /// A debug dump exhausted its value or byte allowance.
    Dump,
    /// A loop exceeded its iteration allowance.
    Iterations,
    /// Collection entries or selections exceeded their expansion allowance.
    Expansion,
    /// Evaluation exceeded its work allowance or an operation-specific work cap.
    Work,
    /// A chain of rendered views or components exceeded its depth allowance.
    Depth,
    /// Template source or its identifier cannot be represented by source spans.
    SourceSize,
    /// Compile-time template directive expansion exceeded its size or recursion cap.
    DirectiveExpansion,
    /// Template, expression, or data nesting exceeded a structural cap.
    NestingDepth,
}

impl LimitKind {
    /// Returns whether this is a request budget limit rather than an authoring limit.
    pub const fn is_budget(self) -> bool {
        matches!(
            self,
            Self::Output
                | Self::Dump
                | Self::Iterations
                | Self::Expansion
                | Self::Work
                | Self::Depth
        )
    }
}

/// One step in the chain leading from a view to a nested render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Description of the view, component or slot.
    pub name: String,
    /// Call site in the caller, when available.
    pub span: Option<Span>,
}

/// An engine diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// Category of the failure.
    pub kind: ErrorKind,
    /// Diagnostic text.
    pub message: String,
    /// Source range, when known.
    pub span: Option<Span>,
    /// Optional explanation or suggested correction.
    pub help: Option<String>,
    /// Render call chain, most recent frame last.
    pub chain: Vec<Frame>,
}

impl Error {
    /// Creates a diagnostic with an optional source range.
    pub fn new(kind: ErrorKind, message: impl Into<String>, span: impl Into<Option<Span>>) -> Self {
        Self {
            kind,
            message: message.into(),
            span: span.into(),
            help: None,
            chain: Vec::new(),
        }
    }

    /// Classifies an engine limit without changing its diagnostic text or source span.
    ///
    /// Returns `None` for non-limit errors and unrecognized limit messages from
    /// application code. Replacing the message may remove its classification.
    pub fn limit_kind(&self) -> Option<LimitKind> {
        if self.kind != ErrorKind::Limit {
            return None;
        }
        limits::classify(&self.message)
    }

    pub(crate) fn for_invalid_view_data(mut self) -> Self {
        self.message = format!("{INVALID_VIEW_DATA_PREFIX}{self}");
        self
    }

    pub(crate) fn append_location(&mut self, location: Location<'_>) {
        self.message.push_str(&format!(
            "{LOCATION_PREFIX}{}:{}:{}",
            location.name, location.line, location.column
        ));
    }

    /// Attaches help text to this diagnostic.
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Adds the call site for a view, component or slot.
    pub fn with_frame(mut self, frame: Frame) -> Self {
        self.chain.push(frame);
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// The result of an engine operation.
pub type Result<T> = std::result::Result<T, Error>;

/// The site of a rejected completion in the current failing instruction.
///
/// A successful instruction clears it. Ordinary diagnostics cannot create this state.
#[derive(Default)]
pub(crate) struct CompletionRejection(Cell<Option<Span>>);

impl CompletionRejection {
    pub(crate) fn reject(rejection: Option<&Self>, span: Span) -> Error {
        if let Some(rejection) = rejection {
            rejection.0.set(Some(span));
        }
        Error::new(
            ErrorKind::Render,
            "cannot complete a region inside a capture",
            span,
        )
    }

    pub(crate) fn matches(&self, error: &Error) -> bool {
        error.kind == ErrorKind::Render && self.0.get().is_some_and(|span| error.span == Some(span))
    }

    pub(crate) fn clear(&self) {
        self.0.set(None);
    }
}
