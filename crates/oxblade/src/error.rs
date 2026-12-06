//! Source-aware diagnostics shared by compilation and rendering.

use crate::span::Span;
use std::{cell::Cell, fmt};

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
    /// Also used for the combined debug-dump and mail-finalization limits.
    Output,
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
            Self::Output | Self::Iterations | Self::Expansion | Self::Work | Self::Depth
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
        classify_limit(&self.message)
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

// Error has public fields and can be constructed with a struct literal. Classify
// the existing diagnostics instead of changing its layout or adding hidden state.
fn classify_limit(message: &str) -> Option<LimitKind> {
    use LimitKind::*;

    const JSON_DEPTH: &str = "view JSON data depth limit exceeded";
    if message.strip_prefix("invalid view data: ") == Some(JSON_DEPTH)
        || (message.starts_with("view '")
            && message
                .rsplit_once(": ")
                .is_some_and(|(_, cause)| cause == JSON_DEPTH))
    {
        return Some(NestingDepth);
    }
    // Some entry points append the source location (" at path:line:column").
    let diagnostic = message.split_once(" at ").map_or(message, |(text, _)| text);
    Some(match diagnostic {
        "render output limit exceeded"
        | "render output limit exceeded during JSON encoding"
        | "render output limit exceeded while evaluating text"
        | "render output limit exceeded while evaluating a translation"
        | "render output limit exceeded while building CSS attributes"
        | "render output limit exceeded while converting attributes"
        | "render output limit exceeded while writing attributes"
        | "translation replacement key byte limit exceeded"
        | "debug dump limit exceeded"
        | "mail finalization limit exceeded" => Output,
        "loop iteration limit exceeded" => Iterations,
        "collection expansion limit exceeded"
        | "collection expansion limit exceeded during JSON encoding"
        | "fragment selection limit exceeded"
        | "translation matcher state limit exceeded" => Expansion,
        "render work limit exceeded"
        | "PCRE pattern bytes limit exceeded"
        | "PCRE subject bytes limit exceeded"
        | "PCRE match count limit exceeded" => Work,
        "view render depth limit exceeded" | "component render depth limit exceeded" => Depth,
        "view source exceeds span limits" | "template exceeds the span size limit" => SourceSize,
        "template directive expansion depth exceeded"
        | "template directive expansion exceeds 8 MiB" => DirectiveExpansion,
        "render block nesting limit exceeded"
        | "expression depth limit exceeded"
        | "owned render data depth limit exceeded"
        | "adapter JSON data depth limit exceeded"
        | "component or method input depth limit exceeded"
        | "value comparison depth limit exceeded"
        | "collection data depth limit exceeded"
        | "Maximum stack depth exceeded"
        | JSON_DEPTH => NestingDepth,
        // The format crate forwards native PCRE2 limit diagnostics for preg_match.
        text if text.starts_with("PCRE2: ") => Work,
        _ => return None,
    })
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
