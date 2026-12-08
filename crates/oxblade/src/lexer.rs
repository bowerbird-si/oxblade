//! Blade tokenization in Laravel's compiler phase order.
//!
//! Token spans always partition the original text. Newline decisions are metadata, so a migration
//! can use the same token stream without reconstituting or normalizing the input.

use crate::{
    ast::{DirectiveName, EchoKind},
    closures::{ClosureParser, ClosureStyle},
    error::{Error, ErrorKind, LimitDiagnostic},
    loader::CompileConfig,
    span::{FileId, Span},
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
};

mod ends;
#[cfg(feature = "structural")]
mod structural;
#[cfg(not(feature = "structural"))]
mod structural {
    use std::collections::HashMap;

    use super::{DirectiveTable, Token};
    use crate::{
        compile::structural::{CloseTail, KeyRecipe, LiteralMarker},
        loader::{CompileConfig, Loader, MarkerComponents},
        span::Span,
    };

    pub(crate) struct LoopMove {
        pub(crate) original: usize,
        pub(crate) text: usize,
        pub(crate) destination: Span,
    }

    pub(crate) struct StructuralEligibility {
        pub(crate) loop_hooks: Vec<bool>,
        pub(crate) loop_moves: Vec<LoopMove>,
        pub(crate) recipes: HashMap<u32, Vec<KeyRecipe>>,
        pub(crate) directives: Vec<bool>,
        pub(crate) prefixes: Vec<bool>,
        pub(crate) suffixes: Vec<bool>,
        pub(crate) close_tails: Vec<(Span, CloseTail)>,
        pub(crate) literal_markers: Vec<(u32, LiteralMarker)>,
        pub(crate) removals: Vec<Span>,
    }

    pub(crate) fn may_project_component_tags(_source: &str) -> bool {
        false
    }

    pub(crate) fn resolved_marker_views(
        _source: &str,
        _config: &CompileConfig,
        _loader: &impl Loader,
    ) -> MarkerComponents {
        MarkerComponents::default()
    }

    pub(crate) fn structural_eligibility(
        _source: &str,
        tokens: &[Token],
        _table: &DirectiveTable,
        _echo: Option<&crate::parser::EchoMemo>,
    ) -> StructuralEligibility {
        StructuralEligibility {
            loop_hooks: vec![false; tokens.len()],
            loop_moves: Vec::new(),
            recipes: HashMap::new(),
            directives: vec![false; tokens.len()],
            prefixes: vec![false; tokens.len()],
            suffixes: vec![false; tokens.len()],
            close_tails: Vec::new(),
            literal_markers: Vec::new(),
            removals: Vec::new(),
        }
    }

    pub(crate) fn class_identity(tag: &str) -> String {
        let studly = |segment: &str| {
            let camel = component_parameter(segment);
            let mut chars = camel.chars();
            chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(chars)
                .collect::<String>()
        };
        format!(
            "App\\View\\Components\\{}",
            tag.split(['.', ':'])
                .filter(|piece| !piece.is_empty())
                .map(studly)
                .collect::<Vec<_>>()
                .join("\\"),
        )
    }

    pub(crate) fn component_parameter(s: &str) -> String {
        let mut first_word = true;
        let mut out = String::new();
        for word in s.split(['-', '_', ' ']).filter(|word| !word.is_empty()) {
            let mut letters = word.chars();
            if let Some(initial) = letters.next() {
                if first_word {
                    out.extend(initial.to_lowercase());
                    first_word = false;
                } else {
                    out.extend(initial.to_uppercase());
                }
                out.push_str(letters.as_str());
            }
        }
        out
    }
}
mod tag_shape;
use ends::{Ends, Scan};
#[cfg(all(test, feature = "structural"))]
pub(crate) use structural::component_fixtures::ComponentFixtures;
pub(crate) use structural::{
    StructuralEligibility, class_identity, component_parameter, may_project_component_tags,
    resolved_marker_views, structural_eligibility,
};

/// Registered names that extend the built-in directive inventory.
#[derive(Clone, Debug, Default)]
pub struct DirectiveTable {
    block_ends: HashSet<String>,
    closure_parsers: BTreeMap<String, ClosureParser>,
    closure_closers: HashSet<String>,
    pub(crate) compile_config: CompileConfig,
    region_closers: HashSet<String>,
}

impl DirectiveTable {
    /// Creates a table containing just the built-in directives.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a validated tag namespace for lossless lexing or template compilation.
    #[doc(hidden)]
    pub fn register_tag_namespace(&mut self, registration: TagNamespace) {
        self.compile_config
            .register_tag_namespace(registration.namespace, registration.prefix);
    }

    pub(crate) fn disable_component_tags(&mut self) {
        self.compile_config.disable_component_tags();
    }

    /// Registers a case-sensitive inline directive. The newline flag models W2 for its expansion.
    pub fn register_directive(&mut self, name: &str, consumes_newline: bool) {
        if self.compile_config.remove_block_directive(name) {
            self.update_block_ends();
        }
        self.compile_config
            .set_inline_directive(name, consumes_newline);
    }

    /// Registers a case-sensitive condition and recognizes its unless, else and end forms.
    pub fn register_condition(&mut self, name: &str) {
        self.compile_config.register_condition(name);
    }

    pub(crate) fn register_exact_directive(&mut self, name: &str, consumes_newline: bool) {
        self.register_directive(name, consumes_newline);
    }

    pub(crate) fn register_block_directive(&mut self, name: &str, end: &str, lazy: bool) {
        self.compile_config.remove_inline_directive(name);
        self.compile_config.set_block_directive(name, end, lazy);
        self.update_block_ends();
    }

    fn update_block_ends(&mut self) {
        self.block_ends = self
            .compile_config
            .block_directives()
            .values()
            .cloned()
            .collect();
    }

    pub(crate) fn is_block_closer(&self, name: &str) -> bool {
        self.block_ends.contains(name)
    }

    pub(crate) fn is_region_directive(&self, name: &str) -> bool {
        self.compile_config.regions().contains_key(name) || self.region_closers.contains(name)
    }

    pub(crate) fn is_closure_directive(&self, name: &str) -> bool {
        self.compile_config.closures().contains_key(name) || self.closure_closers.contains(name)
    }

    pub(crate) fn register_region(
        &mut self,
        open: &str,
        close: &str,
        reg: crate::region::Registration,
    ) {
        self.compile_config.register_region(open, close, reg);
        self.region_closers = self
            .compile_config
            .regions()
            .values()
            .map(|(close, _)| close.clone())
            .collect();
    }

    pub(crate) fn has_regions(&self) -> bool {
        !self.compile_config.regions().is_empty()
    }

    pub(crate) fn register_closure(
        &mut self,
        open: &str,
        close: &str,
        registration: crate::region::Registration,
        style: ClosureStyle,
        parser: ClosureParser,
    ) {
        self.compile_config
            .register_closure(open, close, registration, style);
        let closures = self.compile_config.closures();
        self.closure_parsers
            .retain(|name, _| closures.contains_key(name));
        self.closure_closers = closures.values().map(|entry| entry.close.clone()).collect();
        self.closure_parsers.insert(open.to_owned(), parser);
    }

    pub(crate) fn closure_parsers(&self) -> &BTreeMap<String, ClosureParser> {
        &self.closure_parsers
    }

    /// Whether a closure directive pair is registered.
    pub(crate) fn has_closures(&self) -> bool {
        !self.closure_parsers.is_empty()
    }

    /// Whether a region or closure pair is registered. Both compile bodies to sub-programs.
    pub(crate) fn has_bodies(&self) -> bool {
        self.has_regions() || self.has_closures()
    }

    /// Looks up a directive without its leading @, respecting the registration's case rules.
    pub fn resolve(&self, name: &str) -> Option<DirectiveName> {
        use DirectiveName::*;
        if let Some((close, _)) = self.compile_config.regions().get(name) {
            return Some(RegionOpen(name.into(), close.clone()));
        }
        if self.region_closers.contains(name) {
            return Some(RegionClose(name.into()));
        }
        if let Some(entry) = self.compile_config.closures().get(name) {
            return Some(ClosureOpen(name.into(), entry.close.clone()));
        }
        if self.closure_closers.contains(name) {
            return Some(ClosureClose(name.into()));
        }
        if self.compile_config.inline_directives().contains_key(name) {
            return Some(Custom(name.to_owned()));
        }
        if let Some(end) = self.compile_config.block_directives().get(name) {
            return Some(CustomBlock(name.to_owned(), end.clone()));
        }
        if self.compile_config.conditions().contains(name) {
            return Some(Condition(name.to_owned()));
        }
        for (prefix, variant) in [
            ("unless", UnlessCondition as fn(String) -> DirectiveName),
            ("else", ElseCondition),
            ("end", EndCondition),
        ] {
            if let Some(base) = name
                .strip_prefix(prefix)
                .filter(|base| self.compile_config.conditions().contains(*base))
            {
                return Some(variant(base.to_owned()));
            }
        }
        DirectiveName::builtin(&name.to_ascii_lowercase()).or_else(|| {
            self.block_ends
                .contains(name)
                .then(|| EndCustomBlock(name.to_owned()))
        })
    }

    pub(crate) fn whole_tag(&self, name: &DirectiveName, arguments: bool) -> bool {
        use DirectiveName::*;
        match name {
            Custom(name) => self
                .compile_config
                .inline_directives()
                .get(name)
                .copied()
                .unwrap_or(false),
            Php => arguments,
            ClosureOpen(..) | ClosureClose(_) => false,
            Class | Style | Extends | ExtendsFirst | Switch | Verbatim | Endverbatim | Endphp
            | Endcode => false,
            _ => true,
        }
    }
}

/// A validated tag namespace registration shared with framework adapters.
#[doc(hidden)]
#[derive(Clone)]
pub struct TagNamespace {
    pub(crate) namespace: String,
    pub(crate) prefix: String,
}

impl TagNamespace {
    /// Validates a namespace and the component prefix to which its tags map.
    pub fn new(
        namespace: impl Into<String>,
        prefix: impl Into<String>,
    ) -> crate::error::Result<Self> {
        let namespace = namespace.into();
        let prefix = prefix.into();
        let invalid = |message| Error::new(ErrorKind::Compile, message, None);
        if namespace == "x" || namespace.starts_with("x-") {
            return Err(invalid("tag namespace is reserved by Blade's x-tags"));
        }
        if !namespace
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            || !namespace.bytes().all(namespace_name_byte)
        {
            return Err(invalid(
                "tag namespace must start with an ASCII letter and contain only letters, digits, underscores, hyphens or dots",
            ));
        }
        if prefix.is_empty()
            || prefix.starts_with("slot:")
            || !prefix.bytes().all(component_name_byte)
        {
            return Err(invalid(
                "tag namespace requires a valid, non-slot component prefix",
            ));
        }
        Ok(Self { namespace, prefix })
    }
}

/// Controls the interpretation of opaque expression bodies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Treat echo delimiters as Rust-aware.
    #[default]
    Template,
    /// Keep PHP echo expressions opaque and use Blade's first closing delimiter.
    Lossless,
}

/// A lexer token, with its source spelling available by slicing its span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// Source extent, excluding any following newline.
    pub span: Span,
    /// Whether this token consumes the immediately following newline under W2 or W5.
    /// The newline itself still appears in the source token stream.
    pub consumes_newline: bool,
    /// Token category and any interior ranges.
    pub kind: TokenKind,
}

/// The syntax recognized by the Blade lexer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// Literal text.
    Text,
    /// An escaped construct, with the original leading @ removed in its output.
    /// The gap before directive arguments is also omitted when present.
    Escaped {
        /// Literal prefix after the @.
        head: Span,
        /// Parentheses and contents of an escaped directive.
        arguments: Option<Span>,
    },
    /// A Blade comment.
    Comment,
    /// A verbatim region.
    Verbatim(Span),
    /// A Rust code block.
    Code(Span),
    /// An opaque PHP block, for the migration CLI.
    Php(Span),
    /// A native PHP tag with an opaque body, for the migration CLI.
    RawPhp(Span),
    /// An echo expression and its delimiters' mode.
    Echo(EchoKind, Span),
    /// A recognized directive and its argument range, excluding parentheses.
    Directive(DirectiveName, Option<Span>),
    /// A component or slot tag.
    Tag(Tag),
}

/// A component tag, with unparsed attributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// Canonical x-tag name. Slot shorthand retains its suffix.
    pub name: String,
    /// Attribute range, excluding the tag terminator.
    pub attributes: Span,
    /// Whether this is an end tag.
    pub closing: bool,
    /// Whether this is a self-closing tag.
    pub self_closing: bool,
}

impl Tag {
    /// Whether this is a named slot tag.
    pub fn is_slot(&self) -> bool {
        self.name == "slot" || self.name.starts_with("slot:")
    }

    /// The original tag name as written in the template source (without `<`, `</`,
    /// or embedded closed Blade comments), before `x-`/`x:` stripping or namespace resolution.
    pub(crate) fn source_name<'a>(&self, source: &'a str, span: Span) -> Option<Cow<'a, str>> {
        let start = span.start.checked_add(1)?;
        let raw = Span::new(span.file, start, self.attributes.start).slice(source)?;
        let stripped = strip_closed_comments(raw);
        let name = if self.closing {
            match stripped {
                Cow::Borrowed(text) => Cow::Borrowed(text.strip_prefix('/')?),
                Cow::Owned(text) => Cow::Owned(text.strip_prefix('/')?.to_owned()),
            }
        } else {
            stripped
        };
        (!name.is_empty()).then_some(name)
    }

    /// The original name of a custom namespaced tag, before prefix resolution.
    pub(crate) fn source_namespace_name<'a>(
        &self,
        source: &'a str,
        span: Span,
    ) -> Option<Cow<'a, str>> {
        let name = self.source_name(source, span)?;
        (!name.starts_with("x-") && !name.starts_with("x:")).then_some(name)
    }
}

pub(crate) fn strip_closed_comments(text: &str) -> Cow<'_, str> {
    let Some(mut comment) = text.find("{{--") else {
        return Cow::Borrowed(text);
    };
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    while let Some(close) = text[comment + 4..].find("--}}") {
        let end = comment + 4 + close + 4;
        out.push_str(&text[copied..comment]);
        copied = end;
        let Some(next) = text[copied..].find("{{--") else {
            break;
        };
        comment = copied + next;
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// Lexer results. Diagnostics are recoverable where tokens can still be identified.
#[derive(Debug, Default)]
pub struct Lexed {
    /// Tokens in byte order.
    pub tokens: Vec<Token>,
    /// Lexical diagnostics.
    pub errors: Vec<Error>,
}

fn check_source_size(bytes: usize) -> crate::error::Result<()> {
    u32::try_from(bytes)
        .map(|_| ())
        .map_err(|_| LimitDiagnostic::TemplateSourceSize.error(None))
}

#[cfg(all(test, target_pointer_width = "64"))]
#[allow(clippy::unwrap_used)]
#[test]
fn source_size_limit_kind() {
    assert!(check_source_size(u32::MAX as usize).is_ok());
    let error = check_source_size(u32::MAX as usize + 1).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.message, "template exceeds the span size limit");
    assert_eq!(error.span, None);
    assert_eq!(
        error.limit_kind(),
        Some(crate::error::LimitKind::SourceSize)
    );
}

/// Tokenizes a template or PHP Blade migration input.
pub fn lex(file: FileId, source: &str, table: &DirectiveTable, mode: Mode) -> Lexed {
    if let Err(error) = check_source_size(source.len()) {
        return Lexed {
            tokens: Vec::new(),
            errors: vec![error],
        };
    }

    let mut lexer = Lexer {
        file,
        source,
        compact_source: Cow::Borrowed(source),
        masked: source.as_bytes().to_vec(),
        removed_comments: Vec::new(),
        table,
        mode,
        tokens: BTreeMap::new(),
        errors: Vec::new(),
        restricted: None,
    };
    lexer.raw_blocks("verbatim", TokenKind::Verbatim, false);
    lexer.raw_blocks("php", TokenKind::Php, true);
    lexer.raw_blocks("code", TokenKind::Code, true);
    lexer.comments();
    if mode == Mode::Template {
        lexer.strip_comments();
    }
    if table.compile_config.component_tags_enabled() {
        lexer.tags();
    }
    lexer.statements();
    lexer.finish()
}

/// Tokenizes a restricted template fail-fast under phase C token, work, and allocation budgets.
///
/// Never allocates the ordinary suffix recovery table (`Ends`), debits every Blade token
/// (including text gaps and tokens later replaced) before insertion, and stops on the first
/// lexical or budget error.
pub(crate) fn lex_restricted(
    file: FileId,
    source: &str,
    table: &DirectiveTable,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<Vec<Token>, crate::restricted::diag::RestrictedFailure> {
    let len = source.len();
    meter.charge_work(1usize.saturating_add(len), Some(0))?;
    meter.charge_owned(len, len.max(1), Some(0))?;

    let mut lexer = Lexer {
        file,
        source,
        compact_source: Cow::Borrowed(source),
        masked: source.as_bytes().to_vec(),
        removed_comments: Vec::new(),
        table,
        mode: Mode::Template,
        tokens: BTreeMap::new(),
        errors: Vec::new(),
        restricted: Some(meter),
    };
    lexer.raw_blocks("verbatim", TokenKind::Verbatim, false);
    if !lexer.restricted_failed() {
        lexer.raw_blocks("php", TokenKind::Php, true);
    }
    if !lexer.restricted_failed() {
        lexer.raw_blocks("code", TokenKind::Code, true);
    }
    if !lexer.restricted_failed() {
        lexer.comments();
    }
    if !lexer.restricted_failed() {
        lexer.strip_comments();
    }
    if !lexer.restricted_failed() && table.compile_config.component_tags_enabled() {
        lexer.tags();
    }
    if !lexer.restricted_failed() {
        lexer.statements();
    }
    lexer.finish_restricted()
}

#[derive(Clone, Copy, Debug)]
struct RemovedComment {
    /// Byte offset in the comment-stripped buffer where this comment stood.
    compact: usize,
    /// Total removed comment bytes up to and including this comment.
    cumulative: usize,
}

struct Lexer<'a, 'r> {
    file: FileId,
    source: &'a str,
    compact_source: Cow<'a, str>,
    masked: Vec<u8>,
    removed_comments: Vec<RemovedComment>,
    table: &'a DirectiveTable,
    mode: Mode,
    tokens: BTreeMap<usize, Token>,
    errors: Vec<Error>,
    restricted: Option<&'r mut crate::restricted::budget::CompileMeter>,
}

impl Lexer<'_, '_> {
    #[inline]
    fn is_restricted(&self) -> bool {
        self.restricted.is_some()
    }

    #[inline]
    fn restricted_failed(&self) -> bool {
        self.restricted.as_ref().is_some_and(|m| m.failed())
    }

    #[inline]
    fn charge_scan(&mut self, bytes: usize, offset: usize) -> bool {
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.charge_work(bytes, Some(offset as u32)).is_ok()
        } else {
            true
        }
    }

    #[inline]
    fn probe_delim(
        &mut self,
        ends: &mut Ends,
        at: usize,
        scan: Scan,
        forward: impl FnOnce(&[u8], usize) -> Option<usize>,
    ) -> Option<usize> {
        if self.is_restricted() {
            // Restricted mode never builds the 18-u32/byte suffix recovery table (`Ends`).
            // Charge the worst-case forward scan bytes BEFORE probing.
            let rem = self.masked.len().saturating_sub(at);
            if !self.charge_scan(1usize.saturating_add(rem), self.to_orig_start(at)) {
                return None;
            }
            forward(&self.masked, at)
        } else {
            ends.find(&self.masked, at, scan, self.mode, || {
                forward(&self.masked, at)
            })
        }
    }
    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.file, start as u32, end as u32)
    }

    fn to_orig_start(&self, compact: usize) -> usize {
        if self.removed_comments.is_empty() {
            return compact;
        }
        let index = self
            .removed_comments
            .partition_point(|removed| removed.compact <= compact);
        compact
            + index
                .checked_sub(1)
                .map_or(0, |index| self.removed_comments[index].cumulative)
    }

    fn to_orig_end(&self, compact: usize) -> usize {
        if self.removed_comments.is_empty() {
            return compact;
        }
        let index = self
            .removed_comments
            .partition_point(|removed| removed.compact < compact);
        compact
            + index
                .checked_sub(1)
                .map_or(0, |index| self.removed_comments[index].cumulative)
    }

    fn orig_span(&self, start: usize, end: usize) -> Span {
        if start == end {
            let at = self.to_orig_end(start);
            self.span(at, at)
        } else {
            self.span(self.to_orig_start(start), self.to_orig_end(end))
        }
    }

    fn insert_token(&mut self, start: usize, end: usize, kind: TokenKind, whole_tag: bool) {
        if let Some(meter) = self.restricted.as_deref_mut() {
            let extra = match &kind {
                TokenKind::Tag(tag) => tag.name.len(),
                _ => 0,
            };
            if meter.charge_blade_token(start as u32, extra).is_err() {
                return;
            }
        }
        let span = self.span(start, end);
        if self
            .tokens
            .last_key_value()
            .is_some_and(|(_, token)| token.span.end as usize > start)
        {
            let mut covered: Vec<_> = self.tokens.range(start..end).map(|(&at, _)| at).collect();
            if let Some((&at, token)) = self.tokens.range(..start).next_back()
                && token.span.end as usize > start
            {
                covered.push(at);
            }
            for at in covered {
                self.tokens.remove(&at);
            }
        }
        self.tokens.insert(
            start,
            Token {
                span,
                kind,
                consumes_newline: whole_tag,
            },
        );
    }

    fn add(&mut self, start: usize, end: usize, kind: TokenKind, whole_tag: bool) {
        self.insert_token(start, end, kind, whole_tag);
        self.masked[start..end].fill(b' ');
    }

    fn add_compact(&mut self, start: usize, end: usize, kind: TokenKind, whole_tag: bool) {
        self.masked[start..end].fill(b' ');
        let orig_start = self.to_orig_start(start);
        let orig_end = self.to_orig_end(end);
        self.insert_token(orig_start, orig_end, kind, whole_tag);
    }

    fn add_escaped_compact(
        &mut self,
        span_start: usize,
        span_end: usize,
        head_start: usize,
        head_end: usize,
        arguments: Option<Span>,
    ) {
        self.masked[span_start..span_end].fill(b' ');
        if self.removed_comments.is_empty() {
            let head = self.span(head_start, head_end);
            self.insert_token(
                span_start,
                span_end,
                TokenKind::Escaped { head, arguments },
                false,
            );
            return;
        }
        let first_break = self
            .removed_comments
            .partition_point(|removed| removed.compact <= head_start);
        let end_break = self
            .removed_comments
            .partition_point(|removed| removed.compact < head_end);
        if first_break == end_break {
            let head = self.orig_span(head_start, head_end);
            self.insert_token(
                self.to_orig_start(span_start),
                self.to_orig_end(span_end),
                TokenKind::Escaped { head, arguments },
                false,
            );
            return;
        }
        // Comments split the escaped text itself: keep those Comment tokens intact, emit the
        // leading escaped piece, and overwrite any non-comment slices (such as component tags
        // lexed before statements) between comments and up to `span_end`.
        let first_at = self.removed_comments[first_break].compact;
        let first_head = self.orig_span(head_start, first_at);
        self.insert_token(
            self.to_orig_start(span_start),
            self.to_orig_end(first_at),
            TokenKind::Escaped {
                head: first_head,
                arguments: None,
            },
            false,
        );
        for index in first_break..end_break {
            let removed = self.removed_comments[index];
            let prev_cumulative = index
                .checked_sub(1)
                .map_or(0, |prev| self.removed_comments[prev].cumulative);
            self.insert_token(
                removed.compact + prev_cumulative,
                removed.compact + removed.cumulative,
                TokenKind::Comment,
                false,
            );
            if index + 1 < end_break {
                let next_at = self.removed_comments[index + 1].compact;
                if removed.compact < next_at {
                    self.insert_token(
                        self.to_orig_start(removed.compact),
                        self.to_orig_end(next_at),
                        TokenKind::Text,
                        false,
                    );
                }
            }
        }
        let last_at = self.removed_comments[end_break - 1].compact;
        if head_end < span_end {
            let tail_head = self.orig_span(last_at, head_end);
            self.insert_token(
                self.to_orig_start(last_at),
                self.to_orig_end(span_end),
                TokenKind::Escaped {
                    head: tail_head,
                    arguments: None,
                },
                false,
            );
        } else if last_at < span_end {
            self.insert_token(
                self.to_orig_start(last_at),
                self.to_orig_end(span_end),
                TokenKind::Text,
                false,
            );
        }
    }

    fn error(&mut self, start: usize, end: usize, message: impl Into<String>) {
        let span = self.span(start, end);
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.fail_syntax(
                ErrorKind::Lex,
                "restricted.lex-error",
                span.start,
                Some(span),
            );
            return;
        }
        self.errors.push(Error::new(ErrorKind::Lex, message, span));
    }

    fn error_compact(&mut self, start: usize, end: usize, message: impl Into<String>) {
        let span = self.orig_span(start, end);
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.fail_syntax(
                ErrorKind::Lex,
                "restricted.lex-error",
                span.start,
                Some(span),
            );
            return;
        }
        self.errors.push(Error::new(ErrorKind::Lex, message, span));
    }

    fn strip_comments(&mut self) {
        let comment_spans: Vec<(usize, usize)> = self
            .tokens
            .values()
            .filter(|token| token.kind == TokenKind::Comment)
            .map(|token| (token.span.start as usize, token.span.end as usize))
            .collect();
        if comment_spans.is_empty() {
            return;
        }
        if let Some(meter) = self.restricted.as_deref_mut() {
            let alloc = self
                .masked
                .len()
                .saturating_add(self.source.len())
                .saturating_add(
                    comment_spans
                        .len()
                        .saturating_mul(size_of::<RemovedComment>()),
                );
            if meter
                .charge_owned(alloc, self.source.len().max(1), Some(0))
                .is_err()
            {
                return;
            }
        }
        let mut compact_masked = Vec::with_capacity(self.masked.len());
        let mut compact_source = String::with_capacity(self.source.len());
        let mut removed = Vec::with_capacity(comment_spans.len());
        let mut copied = 0;
        let mut cumulative = 0;
        for (orig_start, orig_end) in comment_spans {
            compact_masked.extend_from_slice(&self.masked[copied..orig_start]);
            compact_source.push_str(&self.source[copied..orig_start]);
            cumulative += orig_end - orig_start;
            removed.push(RemovedComment {
                compact: compact_source.len(),
                cumulative,
            });
            copied = orig_end;
        }
        compact_masked.extend_from_slice(&self.masked[copied..]);
        compact_source.push_str(&self.source[copied..]);
        self.masked = compact_masked;
        self.compact_source = Cow::Owned(compact_source);
        self.removed_comments = removed;
    }

    fn raw_blocks(&mut self, name: &str, token: fn(Span) -> TokenKind, whole_tag: bool) {
        if !self.charge_scan(1usize.saturating_add(self.masked.len()), 0) {
            return;
        }
        let open = format!("@{name}");
        let close = format!("@end{name}");
        let mut cursor = 0;
        let mut ends = Ends::default();
        while !self.restricted_failed()
            && let Some(start) = find_ascii(&self.masked, cursor, open.as_bytes(), true)
        {
            let body = start + open.len();
            cursor = body;
            if self.masked.get(start.wrapping_sub(1)) == Some(&b'@')
                || self
                    .masked
                    .get(body)
                    .is_some_and(|byte| word(*byte) || *byte == b':')
                || (whole_tag
                    && self.masked.get(skip_horizontal(&self.masked, body)) == Some(&b'('))
            {
                continue;
            }

            let closing = if name == "code" {
                let close_bytes = close.as_bytes();
                self.probe_delim(&mut ends, body, Scan::Code, |masked, at| {
                    closing_code(masked, at, close_bytes)
                })
            } else {
                if !self.charge_scan(1usize.saturating_add(self.masked.len() - body), body) {
                    return;
                }
                find_ascii(&self.masked, body, close.as_bytes(), true)
            };
            if let Some(closing) = closing {
                cursor = closing + close.len();
                self.add(start, cursor, token(self.span(body, closing)), whole_tag);
            } else if name != "code" {
                break;
            }
        }
    }

    fn comments(&mut self) {
        if !self.charge_scan(1usize.saturating_add(self.masked.len()), 0) {
            return;
        }
        let mut cursor = 0;
        let mut has_closer = true;
        while !self.restricted_failed()
            && let Some(start) = find_ascii(&self.masked, cursor, b"{{--", false)
        {
            cursor = start + 4;
            if !self.charge_scan(1usize.saturating_add(self.masked.len() - cursor), start) {
                return;
            }
            if has_closer && let Some(close) = find_ascii(&self.masked, cursor, b"--}}", false) {
                cursor = close + 4;
                self.add(start, cursor, TokenKind::Comment, false);
            } else {
                has_closer = false;
                self.error(start, cursor, "unclosed Blade comment");
                if self.restricted_failed() {
                    return;
                }
                self.add(start, cursor, TokenKind::Text, false);
            }
        }
    }

    fn tags(&mut self) {
        if !self.charge_scan(1usize.saturating_add(self.masked.len()), 0) {
            return;
        }
        let mut start = 0;
        let mut ends = Ends::default();
        let mode = self.mode;
        while !self.restricted_failed()
            && let Some(at) = find_ascii(&self.masked, start, b"<", false)
        {
            start = at + 1;
            let name_at = start + usize::from(self.masked.get(start) == Some(&b'/'));
            let Some((name_start, prefix)) = self.tag_prefix(name_at) else {
                continue;
            };
            let prefix = prefix.map(str::to_owned);
            let name_end = take_while(&self.masked, name_start, component_name_byte);
            if name_start == name_end
                || !self
                    .masked
                    .get(name_end)
                    .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'))
            {
                continue;
            }
            let Some(end_at) = self.probe_delim(&mut ends, name_end, Scan::Tag, |masked, at| {
                tag_end(masked, at, mode)
            }) else {
                continue;
            };
            let closing = name_at != start;
            let self_closing = !closing && self.masked.get(end_at.wrapping_sub(1)) == Some(&b'/');
            let attrs_end = end_at - usize::from(self_closing);
            let attrs = &self.masked[name_end..attrs_end];
            if if closing {
                !attrs.iter().all(u8::is_ascii_whitespace)
            } else {
                !tag_shape::attributes(attrs, self.mode)
            } {
                continue;
            }
            let local = &self.compact_source[name_start..name_end];
            let name =
                prefix.map_or_else(|| local.to_owned(), |prefix| format!("{prefix}-{local}"));
            let preserve_closing_newline =
                closing && self.table.compile_config.preserves_closing_newline(&name);
            let tag = Tag {
                name,
                attributes: self.orig_span(name_end, attrs_end),
                closing,
                self_closing,
            };
            let whole_tag =
                (closing && !preserve_closing_newline) || (self_closing && !tag.is_slot());
            start = end_at + 1;
            self.add_compact(at, start, TokenKind::Tag(tag), whole_tag);
        }
    }

    fn tag_prefix(&self, at: usize) -> Option<(usize, Option<&str>)> {
        let rest = self.masked.get(at..)?;
        if rest.starts_with(b"x-") || rest.starts_with(b"x:") {
            return Some((at + 2, None));
        }
        if self.table.compile_config.tag_namespaces().is_empty()
            || !rest.first()?.is_ascii_alphabetic()
        {
            return None;
        }
        let end = take_while(&self.masked, at, namespace_name_byte);
        if self.masked.get(end) != Some(&b':') {
            return None;
        }
        let prefix = self
            .table
            .compile_config
            .tag_namespaces()
            .get(self.compact_source.get(at..end)?)?;
        Some((end + 1, Some(prefix)))
    }

    fn preceded_by_word(&self, compact_at: usize) -> bool {
        let Some(&prev) = self
            .compact_source
            .as_bytes()
            .get(compact_at.wrapping_sub(1))
        else {
            return false;
        };
        if !word(prev) {
            return false;
        }
        if self.mode == Mode::Lossless {
            return true;
        }
        // In template mode, raw blocks (@verbatim/@php/@code) are stored as non-word
        // placeholders before comments and statements run, matching Laravel's phase order.
        let prev_end = self.to_orig_end(compact_at);
        !self
            .tokens
            .range(..prev_end)
            .next_back()
            .is_some_and(|(_, token)| {
                token.span.end as usize == prev_end
                    && matches!(
                        token.kind,
                        TokenKind::Verbatim(_) | TokenKind::Php(_) | TokenKind::Code(_)
                    )
            })
    }

    fn statements(&mut self) {
        if !self.charge_scan(1usize.saturating_add(self.masked.len()), 0) {
            return;
        }
        let mut start = 0;
        let mut statement_offset = 0;
        let mut statement_end = 0;
        let mut ends = Ends::default();
        while start < self.masked.len() && !self.restricted_failed() {
            let rest = &self.masked[start..];
            if !matches!(rest[0], b'<' | b'@' | b'{') {
                start += 1;
                continue;
            }
            let php_open = if rest.starts_with(b"<?=") {
                3
            } else if rest
                .get(..5)
                .is_some_and(|open| open.eq_ignore_ascii_case(b"<?php"))
                && rest.get(5).is_none_or(u8::is_ascii_whitespace)
            {
                5
            } else {
                0
            };
            if php_open > 0 {
                let body = start + php_open;
                if !self.charge_scan(1usize.saturating_add(self.masked.len() - body), start) {
                    return;
                }
                let close = php_end(&self.masked, body);
                let body_end = close.unwrap_or(self.masked.len());
                let end = close.map_or(body_end, |close| close + 2);
                self.add_compact(
                    start,
                    end,
                    TokenKind::RawPhp(self.orig_span(body, body_end)),
                    close.is_some(),
                );
                start = end;
                statement_offset = end;
                continue;
            }
            let escaped = rest.starts_with(b"@");
            let body_at = start + usize::from(escaped);
            if let Some((kind, open, close)) = echo_delimiters(&self.masked[body_at..]) {
                let body = body_at + open;
                let opaque = escaped || self.mode == Mode::Lossless;
                if let Some(end_at) = self.probe_delim(
                    &mut ends,
                    body,
                    Ends::echo_scan(close, opaque),
                    |masked, at| echo_end(masked, at, close, opaque),
                ) {
                    let end = end_at + close.len();
                    if escaped {
                        self.add_escaped_compact(start, end, body_at, end, None);
                    } else {
                        let body_span = self.orig_span(body, end_at);
                        self.add_compact(start, end, TokenKind::Echo(kind, body_span), false);
                    }
                    start = end;
                } else {
                    if self.restricted_failed() {
                        return;
                    }
                    self.error_compact(start, body, "unclosed echo");
                    if self.restricted_failed() {
                        return;
                    }
                    start = body;
                }
                continue;
            }
            if escaped && start >= statement_end && !self.preceded_by_word(start) {
                (start, statement_end) = self.directive(start, &mut statement_offset, &mut ends);
            } else {
                start += 1;
            }
        }
    }

    fn directive(
        &mut self,
        candidate: usize,
        offset: &mut usize,
        ends: &mut Ends,
    ) -> (usize, usize) {
        let escaped = self.masked.get(candidate + 1) == Some(&b'@');
        let name_at = candidate + 1 + usize::from(escaped);
        let name_end = statement_name_end(&self.masked, name_at);
        if name_end == name_at {
            return (candidate + 1, candidate + 1);
        }

        let name = self.table.resolve(&self.compact_source[name_at..name_end]);
        let args_at = skip_horizontal(&self.masked, name_end);
        let mut end = name_end;
        let mode = self.mode;
        let has_args = if self.masked.get(args_at) == Some(&b'(') {
            if let Some(close) = self.probe_delim(ends, args_at + 1, Scan::Paren, |masked, _| {
                argument_end(masked, args_at, mode)
            }) {
                end = close + 1;
                true
            } else {
                if self.restricted_failed() {
                    return (self.masked.len(), self.masked.len());
                }
                if !escaped && name.is_some() {
                    self.error_compact(args_at, args_at + 1, "unclosed directive arguments");
                    if self.restricted_failed() {
                        return (self.masked.len(), self.masked.len());
                    }
                }
                false
            }
        } else {
            false
        };

        // Blade discovers statements with the ASCII word boundary, then replaces the first
        // occurrence of each spelling after its last replacement. That occurrence may start
        // at an @ that the discovery pass skipped because it followed a word.
        let match_end = if has_args { end } else { args_at };
        let start = if self.mode == Mode::Template && *offset < candidate {
            if !self.charge_scan(
                1usize.saturating_add(match_end - *offset),
                self.to_orig_start(candidate),
            ) {
                return (self.masked.len(), self.masked.len());
            }
            find_linear(
                &self.masked[..match_end],
                *offset,
                &self.masked[candidate..match_end],
            )
            .unwrap_or(candidate)
        } else {
            candidate
        };
        *offset = start + (match_end - candidate);
        let shift = candidate - start;
        if escaped {
            // The echo pass still sees the arguments of an escaped statement. Skip only
            // the head and the whitespace Blade removes before the opening parenthesis.
            let (prefix_end, arguments) = match (self.mode, has_args) {
                (Mode::Template, true) => (args_at, None),
                (Mode::Lossless, true) => (end, Some(self.orig_span(args_at, end))),
                (_, false) => (end, None),
            };
            self.add_escaped_compact(
                start,
                prefix_end - shift,
                start + 1,
                name_end - shift,
                arguments,
            );
            return (
                if start == candidate {
                    prefix_end
                } else {
                    name_end
                },
                end,
            );
        }
        if let Some(name) = name {
            let arguments = has_args.then(|| self.orig_span(args_at + 1 - shift, end - 1 - shift));
            let whole_tag = self.table.whole_tag(&name, has_args);
            self.add_compact(
                start,
                end - shift,
                TokenKind::Directive(name, arguments),
                whole_tag,
            );
            if start == candidate {
                return (end, end);
            }
        }
        (name_end, end)
    }

    fn finish_restricted(
        mut self,
    ) -> std::result::Result<Vec<Token>, crate::restricted::diag::RestrictedFailure> {
        let Some(meter) = self.restricted.take() else {
            return Ok(Vec::new());
        };
        if let Some(failure) = meter.failure {
            return Err(failure);
        }
        let mut cursor = 0;
        let mut tokens = Vec::new();
        for (at, token) in self.tokens {
            if cursor < at {
                meter.charge_blade_token(cursor as u32, 0)?;
                tokens.push(text_token(self.file, cursor, at));
            }
            cursor = token.span.end as usize;
            tokens.push(token);
        }
        if cursor < self.source.len() {
            meter.charge_blade_token(cursor as u32, 0)?;
            tokens.push(text_token(self.file, cursor, self.source.len()));
        }
        let mut following_newline = false;
        for token in tokens.iter_mut().rev() {
            meter.charge_work(1, Some(token.span.start))?;
            if token.kind == TokenKind::Comment {
                continue;
            }
            token.consumes_newline &= following_newline;
            following_newline = token.kind == TokenKind::Text
                && newline_len(&self.source.as_bytes()[token.span.start as usize..]) != 0;
        }
        Ok(tokens)
    }

    fn finish(mut self) -> Lexed {
        let mut cursor = 0;
        let mut tokens = Vec::new();
        for (at, token) in self.tokens {
            if cursor < at {
                tokens.push(text_token(self.file, cursor, at));
            }
            cursor = token.span.end as usize;
            tokens.push(token);
        }
        if cursor < self.source.len() {
            tokens.push(text_token(self.file, cursor, self.source.len()));
        }
        // Comments disappear before directives compile. A newline may therefore
        // follow a whole tag even when a comment occupies the intervening bytes.
        let mut following_newline = false;
        for token in tokens.iter_mut().rev() {
            if token.kind == TokenKind::Comment {
                continue;
            }
            token.consumes_newline &= following_newline;
            following_newline = token.kind == TokenKind::Text
                && newline_len(&self.source.as_bytes()[token.span.start as usize..]) != 0;
        }
        self.errors
            .sort_by_key(|error| error.span.map(|span| span.start));
        Lexed {
            tokens,
            errors: self.errors,
        }
    }
}

fn text_token(file: FileId, start: usize, end: usize) -> Token {
    Token {
        span: Span::new(file, start as u32, end as u32),
        consumes_newline: false,
        kind: TokenKind::Text,
    }
}

pub(crate) fn newline_len(source: &[u8]) -> usize {
    if source.starts_with(b"\r\n") {
        2
    } else {
        usize::from(matches!(source.first(), Some(b'\r' | b'\n')))
    }
}

pub(crate) fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

pub(crate) fn component_name_byte(byte: u8) -> bool {
    word(byte) || matches!(byte, b'-' | b'.' | b':')
}

fn namespace_name_byte(byte: u8) -> bool {
    word(byte) || matches!(byte, b'-' | b'.')
}

fn take_while(source: &[u8], mut at: usize, test: impl Fn(u8) -> bool) -> usize {
    while source.get(at).is_some_and(|byte| test(*byte)) {
        at += 1;
    }
    at
}

fn statement_name_end(source: &[u8], start: usize) -> usize {
    let end = take_while(source, start, word);
    if end > start
        && source[end..].starts_with(b"::")
        && source.get(end + 2).copied().is_some_and(word)
    {
        take_while(source, end + 2, word)
    } else {
        end
    }
}

fn skip_horizontal(source: &[u8], at: usize) -> usize {
    take_while(source, at, |byte| matches!(byte, b' ' | b'\t'))
}

fn find_linear(source: &[u8], at: usize, needle: &[u8]) -> Option<usize> {
    let haystack = source.get(at..)?;
    if needle.is_empty() {
        return Some(at);
    }
    if let (Ok(h), Ok(n)) = (std::str::from_utf8(haystack), std::str::from_utf8(needle)) {
        return h.find(n).map(|offset| at + offset);
    }
    find_ascii(source, at, needle, false)
}

fn find_ascii(source: &[u8], at: usize, needle: &[u8], insensitive: bool) -> Option<usize> {
    source
        .get(at..)?
        .windows(needle.len())
        .position(|window| {
            if insensitive {
                window.eq_ignore_ascii_case(needle)
            } else {
                window == needle
            }
        })
        .map(|offset| at + offset)
}

pub(crate) fn echo_delimiters(source: &[u8]) -> Option<(EchoKind, usize, &'static [u8])> {
    if source.starts_with(b"{{{") {
        Some((EchoKind::Legacy, 3, b"}}}"))
    } else if source.starts_with(b"{{--") {
        None
    } else if source.starts_with(b"{{") {
        Some((EchoKind::Escaped, 2, b"}}"))
    } else if source.starts_with(b"{!!") {
        Some((EchoKind::Raw, 3, b"!!}"))
    } else {
        None
    }
}

pub(crate) fn echo_end(source: &[u8], at: usize, close: &[u8], opaque: bool) -> Option<usize> {
    if opaque {
        find_ascii(source, at, close, false)
    } else {
        scan_expression(source, at, close, false)
    }
}

pub(crate) fn argument_end(source: &[u8], at: usize, mode: Mode) -> Option<usize> {
    scan_expression(source, at + 1, b")", mode == Mode::Lossless)
}

fn scan_expression(source: &[u8], mut at: usize, close: &[u8], php: bool) -> Option<usize> {
    let mut delimiters = Vec::new();
    while let Some(&next) = source.get(at) {
        if delimiters.is_empty() && source[at..].starts_with(close) {
            return Some(at);
        }
        if matches!(next, b'\'' | b'"') || (php && next == b'`') {
            at = quoted_end(source, at, true)? + 1;
            continue;
        }
        if let Some(end) = comment_end(source, at, php) {
            at = end;
            continue;
        }
        match next {
            b'(' => delimiters.push(b')'),
            b'[' if !php => delimiters.push(b']'),
            b'{' if !php => delimiters.push(b'}'),
            _ if delimiters.last() == Some(&next) => {
                delimiters.pop();
            }
            _ => {}
        }
        at += 1;
    }
    None
}

pub(crate) fn quoted_end(source: &[u8], at: usize, escapes: bool) -> Option<usize> {
    let quote = source[at];
    let mut cursor = at + 1;
    while let Some(&next) = source.get(cursor) {
        if next == quote {
            return Some(cursor);
        }
        cursor += if escapes && next == b'\\' { 2 } else { 1 };
    }
    None
}

pub(crate) fn comment_end(source: &[u8], at: usize, php: bool) -> Option<usize> {
    let rest = &source[at..];
    if rest.starts_with(b"//") || (php && rest.starts_with(b"#")) {
        Some(take_while(source, at + 1, |byte| {
            !matches!(byte, b'\r' | b'\n')
        }))
    } else if rest.starts_with(b"/*") {
        Some(find_ascii(source, at + 2, b"*/", false).map_or(source.len(), |close| close + 2))
    } else {
        None
    }
}

fn closing_code(source: &[u8], mut at: usize, close: &[u8]) -> Option<usize> {
    while let Some(&next) = source.get(at) {
        if source
            .get(at..at + close.len())
            .is_some_and(|part| part.eq_ignore_ascii_case(close))
            && !source.get(at + close.len()).is_some_and(|b| word(*b))
        {
            return Some(at);
        }
        at = match next {
            b'\'' | b'"' => quoted_end(source, at, true)? + 1,
            _ => comment_end(source, at, false).unwrap_or(at + 1),
        };
    }
    None
}

fn tag_end(source: &[u8], mut cursor: usize, mode: Mode) -> Option<usize> {
    while let Some(&next) = source.get(cursor) {
        if let Some((_, open, close)) = echo_delimiters(&source[cursor..]) {
            cursor = echo_end(source, cursor + open, close, mode == Mode::Lossless)? + close.len();
            continue;
        }
        if next == b'@' {
            let name_at = cursor + 1;
            let name_end = take_while(source, name_at, word);
            let name = &source[name_at..name_end];
            if name.eq_ignore_ascii_case(b"class") || name.eq_ignore_ascii_case(b"style") {
                let args_at = skip_horizontal(source, name_end);
                if source.get(args_at) == Some(&b'(') {
                    cursor = argument_end(source, args_at, mode)? + 1;
                    continue;
                }
            }
        }
        match next {
            b'>' => return Some(cursor),
            b'<' => return None,
            b'\'' | b'"' => cursor = tag_quote_end(source, cursor, mode)?,
            b'(' => cursor = argument_end(source, cursor, mode)?,
            _ => {}
        }
        cursor += 1;
    }
    None
}

pub(crate) fn tag_quote_end(source: &[u8], at: usize, mode: Mode) -> Option<usize> {
    let quote = source[at];
    let mut cursor = at + 1;
    while let Some(&next) = source.get(cursor) {
        if next == quote {
            return Some(cursor);
        }
        if let Some((_, open, close)) = echo_delimiters(&source[cursor..]) {
            cursor = echo_end(source, cursor + open, close, mode == Mode::Lossless)? + close.len();
        } else {
            cursor += 1;
        }
    }
    None
}

fn php_end(source: &[u8], mut at: usize) -> Option<usize> {
    while let Some(&next) = source.get(at) {
        if source[at..].starts_with(b"?>") {
            return Some(at);
        }
        if matches!(next, b'\'' | b'"' | b'`') {
            at = quoted_end(source, at, true)? + 1;
        } else if source[at..].starts_with(b"/*") {
            at = comment_end(source, at, true)?;
        } else {
            at += 1;
        }
    }
    None
}
