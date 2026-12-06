use super::{Error, ErrorKind, LimitKind};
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

            #[deny(unreachable_patterns)]
            fn from_message(message: &str) -> Option<Self> {
                match message {
                    $($message => Some(Self::$name),)*
                    $($pcre_message => Some(Self::$pcre),)*
                    _ => None,
                }
            }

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

impl LimitDiagnostic {
    /// Constructs the diagnostic with its canonical message and the supplied span.
    #[doc(hidden)]
    pub fn error(self, span: impl Into<Option<Span>>) -> Error {
        Error::new(ErrorKind::Limit, self.message(), span)
    }
}

pub(super) fn classify(message: &str) -> Option<LimitKind> {
    let json_depth = LimitDiagnostic::ViewJsonDepth.message();
    if message.strip_prefix("invalid view data: ") == Some(json_depth)
        || (message.starts_with("view '")
            && message
                .rsplit_once(": ")
                .is_some_and(|(_, cause)| cause == json_depth))
    {
        return Some(LimitDiagnostic::ViewJsonDepth.kind());
    }
    // Some entry points append the source location (" at path:line:column").
    let diagnostic = message
        .split_once(" at ")
        .filter(|(_, location)| has_location(location))
        .map_or(message, |(text, _)| text);
    LimitDiagnostic::from_message(diagnostic).map(LimitDiagnostic::kind)
}

fn has_location(location: &str) -> bool {
    let Some((path_and_line, column)) = location.rsplit_once(':') else {
        return false;
    };
    let Some((_, line)) = path_and_line.rsplit_once(':') else {
        return false;
    };
    [line, column]
        .into_iter()
        .all(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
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
}
