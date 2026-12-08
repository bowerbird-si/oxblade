use super::{Error, ErrorKind, INVALID_VIEW_DATA_PREFIX, LOCATION_PREFIX, LimitKind};
use crate::span::Span;

// Error is publicly constructible with a struct literal. Share the canonical
// messages between producers and classification without changing its layout.
macro_rules! limit_diagnostics {
    ($($name:ident => $kind:ident: $message:literal,)*; $($pcre:ident => $pcre_message:literal,)*) => {
        /// Canonical engine limit diagnostics shared with the adapter crates.
        #[doc(hidden)]
        #[derive(Clone, Copy)]
        pub enum LimitDiagnostic {
            $(#[doc = $message] $name,)*
            $(#[doc = $pcre_message] $pcre,)*
        }

        impl LimitDiagnostic {
            pub(crate) const fn message(self) -> &'static str {
                match self {
                    $(Self::$name => $message,)*
                    $(Self::$pcre => $pcre_message,)*
                }
            }

            const fn kind(self) -> LimitKind {
                match self {
                    $(Self::$name => LimitKind::$kind,)*
                    $(Self::$pcre => LimitKind::Work,)*
                }
            }

            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name,)* $(Self::$pcre,)*];

            #[cfg(test)]
            const fn name(self) -> &'static str {
                match self {
                    $(Self::$name => stringify!($name),)*
                    $(Self::$pcre => stringify!($pcre),)*
                }
            }

            #[deny(unreachable_patterns)]
            fn from_message(message: &str) -> Option<Self> {
                match message {
                    $($message => Some(Self::$name),)*
                    $($pcre_message => Some(Self::$pcre),)*
                    _ => None,
                }
            }

            #[cfg(feature = "format")]
            pub(crate) fn from_pcre_message(message: &str) -> Option<Self> {
                match message {
                    $($pcre_message => Some(Self::$pcre),)*
                    _ => None,
                }
            }
        }
    };
}

limit_diagnostics! {
    Output => Output: "render output limit exceeded",
    JsonOutput => Output: "render output limit exceeded during JSON encoding",
    TextOutput => Output: "render output limit exceeded while evaluating text",
    TranslationOutput => Output: "render output limit exceeded while evaluating a translation",
    CssOutput => Output: "render output limit exceeded while building CSS attributes",
    AttributeConversion => Output: "render output limit exceeded while converting attributes",
    AttributeOutput => Output: "render output limit exceeded while writing attributes",
    TranslationKeyBytes => Output: "translation replacement key byte limit exceeded",
    MailFinalization => Output: "mail finalization limit exceeded",
    Dump => Dump: "debug dump limit exceeded",
    Iterations => Iterations: "loop iteration limit exceeded",
    Expansion => Expansion: "collection expansion limit exceeded",
    JsonExpansion => Expansion: "collection expansion limit exceeded during JSON encoding",
    FragmentSelection => Expansion: "fragment selection limit exceeded",
    TranslationMatcher => Expansion: "translation matcher state limit exceeded",
    Work => Work: "render work limit exceeded",
    ViewDepth => Depth: "view render depth limit exceeded",
    ComponentDepth => Depth: "component render depth limit exceeded",
    ViewSourceSize => SourceSize: "view source exceeds span limits",
    TemplateSourceSize => SourceSize: "template exceeds the span size limit",
    DirectiveDepth => DirectiveExpansion: "template directive expansion depth exceeded",
    DirectiveSize => DirectiveExpansion: "template directive expansion exceeds 8 MiB",
    BlockNesting => NestingDepth: "render block nesting limit exceeded",
    ExpressionDepth => NestingDepth: "expression depth limit exceeded",
    OwnedDataDepth => NestingDepth: "owned render data depth limit exceeded",
    AdapterJsonDepth => NestingDepth: "adapter JSON data depth limit exceeded",
    ComponentInputDepth => NestingDepth: "component or method input depth limit exceeded",
    ComparisonDepth => NestingDepth: "value comparison depth limit exceeded",
    CollectionDataDepth => NestingDepth: "collection data depth limit exceeded",
    JsonEncodingDepth => NestingDepth: "Maximum stack depth exceeded",
    ViewJsonDepth => NestingDepth: "view JSON data depth limit exceeded",
    ;
    // Exact format-core bounds and native pcre2 match diagnostics (codes -46, -47, -53, -63).
    PcrePatternBytes => "PCRE pattern bytes limit exceeded",
    PcreSubjectBytes => "PCRE subject bytes limit exceeded",
    PcreMatchCount => "PCRE match count limit exceeded",
    PcreJitStack => "PCRE2: error matching: JIT stack limit reached",
    PcreMatchLimit => "PCRE2: error matching: match limit exceeded",
    PcreDepth => "PCRE2: error matching: matching depth limit exceeded",
    PcreHeap => "PCRE2: error matching: heap limit exceeded",
}

// Keep implementation-only diagnostics out of the exhaustive public enum.
const ECHO_SOURCE_LIMIT: (&str, LimitKind) =
    ("echo source transform exceeds 8 MiB", LimitKind::SourceSize);

const MOUNT_ORDINAL_LIMIT: (&str, LimitKind) = ("mount ordinal overflow", LimitKind::SourceSize);
const STRUCTURAL_LOOP_LIMIT: (&str, LimitKind) =
    ("structural loop counter overflow", LimitKind::Iterations);

const RESTRICTED_LIMITS: &[(&str, LimitKind)] = &[
    ("restricted.source-size-limit", LimitKind::SourceSize),
    ("restricted.output-limit", LimitKind::Output),
    ("restricted.iteration-limit", LimitKind::Iterations),
    ("restricted.expansion-limit", LimitKind::Expansion),
    ("restricted.json-value-limit", LimitKind::Expansion),
    ("restricted.json-width-limit", LimitKind::Expansion),
    ("restricted.json-string-limit", LimitKind::Expansion),
    ("restricted.json-text-total-limit", LimitKind::Expansion),
    ("restricted.number-length-limit", LimitKind::Expansion),
    ("restricted.json-depth-limit", LimitKind::NestingDepth),
    ("restricted.ast-depth-limit", LimitKind::NestingDepth),
    ("restricted.template-depth-limit", LimitKind::NestingDepth),
    ("restricted.syntax-depth-limit", LimitKind::NestingDepth),
    ("restricted.admission-depth-limit", LimitKind::NestingDepth),
    ("restricted.eval-depth-limit", LimitKind::NestingDepth),
    ("restricted.prep-work-limit", LimitKind::Work),
    ("restricted.prep-alloc-limit", LimitKind::Work),
    ("restricted.compile-work-limit", LimitKind::Work),
    ("restricted.compile-alloc-limit", LimitKind::Work),
    ("restricted.blade-token-limit", LimitKind::Work),
    ("restricted.syntax-token-limit", LimitKind::Work),
    ("restricted.ast-node-limit", LimitKind::Work),
    ("restricted.eval-work-limit", LimitKind::Work),
    ("restricted.eval-alloc-limit", LimitKind::Work),
    ("restricted.diag-work-limit", LimitKind::Work),
    ("restricted.diag-alloc-limit", LimitKind::Work),
    ("restricted.compile-permit-busy", LimitKind::Work),
];

pub(crate) fn restricted_limit(message: String, span: Option<Span>) -> Error {
    Error::new(ErrorKind::Limit, message, span)
}

pub(crate) fn mount_ordinal_limit(span: Span) -> Error {
    Error::new(ErrorKind::Limit, MOUNT_ORDINAL_LIMIT.0, span)
}

pub(crate) fn structural_loop_limit(span: Span) -> Error {
    Error::new(ErrorKind::Limit, STRUCTURAL_LOOP_LIMIT.0, span)
}

pub(crate) fn echo_source_limit(span: Span) -> Error {
    Error::new(ErrorKind::Limit, ECHO_SOURCE_LIMIT.0, span)
}

impl LimitDiagnostic {
    /// Constructs the diagnostic with its canonical message and the supplied span.
    #[doc(hidden)]
    pub fn error(self, span: impl Into<Option<Span>>) -> Error {
        Error::new(ErrorKind::Limit, self.message(), span)
    }
}

pub(super) fn classify(message: &str) -> Option<LimitKind> {
    let message = message.trim_start_matches(INVALID_VIEW_DATA_PREFIX);
    // A view name or source path may itself contain the location separator.
    // Accept a split only when both the diagnostic and the location are valid.
    lookup(message).or_else(|| {
        let path = located_path_prefix(message)?;
        path.match_indices(LOCATION_PREFIX)
            .find_map(|(index, _)| lookup(&message[..index]))
    })
}

fn lookup(message: &str) -> Option<LimitKind> {
    for (diagnostic, kind) in [
        ECHO_SOURCE_LIMIT,
        MOUNT_ORDINAL_LIMIT,
        STRUCTURAL_LOOP_LIMIT,
    ]
    .into_iter()
    .chain(RESTRICTED_LIMITS.iter().copied())
    {
        if message == diagnostic {
            return Some(kind);
        }
    }
    if let Some(context) = message
        .strip_prefix("view '")
        .and_then(|message| message.strip_suffix(LimitDiagnostic::ViewJsonDepth.message()))
        .and_then(|message| message.strip_suffix(": "))
        && (context.ends_with("': could not serialize model")
            || context.ends_with("': could not serialize data")
            || (context.ends_with('\'') && context.contains("': could not serialize override '")))
    {
        return Some(LimitDiagnostic::ViewJsonDepth.kind());
    }
    LimitDiagnostic::from_message(message).map(LimitDiagnostic::kind)
}

fn located_path_prefix(message: &str) -> Option<&str> {
    let (path_and_line, column) = message.rsplit_once(':')?;
    let (path, line) = path_and_line.rsplit_once(':')?;
    [line, column]
        .into_iter()
        .all(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(path)
}

#[cfg(test)]
#[test]
fn every_limit_diagnostic_round_trips() {
    for &diagnostic in LimitDiagnostic::ALL {
        let error = diagnostic.error(None);
        assert_eq!(error.kind, ErrorKind::Limit);
        assert_eq!(error.message, diagnostic.message());
        assert_eq!(error.limit_kind(), Some(diagnostic.kind()));
        let located = format!("{} at path:with:colons:1:2", error.message);
        assert_eq!(classify(&located), Some(diagnostic.kind()));
    }
    let span = Span::new(crate::span::FileId(0), 0, 1);
    for (error, expected) in [
        (echo_source_limit(span), LimitKind::SourceSize),
        (mount_ordinal_limit(span), LimitKind::SourceSize),
        (structural_loop_limit(span), LimitKind::Iterations),
    ] {
        assert_eq!(error.kind, ErrorKind::Limit);
        assert_eq!(error.limit_kind(), Some(expected));
        let located = format!("{} at path:with:colons:1:2", error.message);
        assert_eq!(classify(&located), Some(expected));
    }
}

#[cfg(test)]
#[test]
fn legacy_limit_messages_are_pinned_to_v0_3_3() {
    // Add changes here only when intentionally changing the diagnostic contract.
    let expected = include_str!("limit-messages-v0.3.3.txt");
    let actual = LimitDiagnostic::ALL
        .iter()
        .map(|&diagnostic| format!("{}\t{}\n", diagnostic.name(), diagnostic.message()))
        .collect::<String>();
    assert_eq!(actual, expected);
}
