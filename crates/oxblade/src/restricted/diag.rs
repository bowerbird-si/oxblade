//! Bounded fail-fast diagnostics and line-index resolution for restricted mode.

use std::fmt::Write as _;

use crate::{
    error::{Error, ErrorKind, restricted_limit},
    span::Span,
};

use super::budget::{CompileMeter, PhaseMeter, RestrictedLimits};

pub(crate) const INLINE_SOURCE_NAME: &str = "<inline>";

/// Internal failure category for restricted execution.
///
/// Resource-limit errors are constructed exclusively through [`crate::error::restricted_limit`]
/// so [`Error::limit_kind`] classifies every restricted resource failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureKind {
    Error(ErrorKind),
    Exceeded,
}

/// Compact failure record retained until formatted under the reserved diagnostic budget (D).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RestrictedFailure {
    pub(crate) kind: FailureKind,
    pub(crate) code: &'static str,
    pub(crate) offset: Option<u32>,
    pub(crate) span: Option<Span>,
}

impl RestrictedFailure {
    #[inline]
    pub(crate) const fn new(
        kind: ErrorKind,
        code: &'static str,
        offset: Option<u32>,
        span: Option<Span>,
    ) -> Self {
        Self {
            kind: FailureKind::Error(kind),
            code,
            offset,
            span,
        }
    }

    #[inline]
    pub(crate) const fn check(code: &'static str, span: Span) -> Self {
        Self {
            kind: FailureKind::Error(ErrorKind::Check),
            code,
            offset: Some(span.start),
            span: Some(span),
        }
    }

    #[inline]
    pub(crate) const fn limit(code: &'static str, offset: Option<u32>, span: Option<Span>) -> Self {
        Self {
            kind: FailureKind::Exceeded,
            code,
            offset,
            span,
        }
    }

    #[inline]
    pub(crate) const fn render(
        code: &'static str,
        offset: Option<u32>,
        span: Option<Span>,
    ) -> Self {
        Self {
            kind: FailureKind::Error(ErrorKind::Render),
            code,
            offset,
            span,
        }
    }
}

/// Compact line-start offset table built under phase C and reused under phase D.
///
/// Counts `\r\n` as a single newline, matching [`crate::span::SourceMap::location`].
#[derive(Debug)]
pub(crate) struct LineIndex {
    starts: Vec<u32>,
}

impl LineIndex {
    pub(crate) fn build(source: &str, meter: &mut CompileMeter) -> Result<Self, RestrictedFailure> {
        let bytes = source.as_bytes();
        // Count lines first so we reserve and charge the exact allocation once.
        meter.charge_work(1usize.saturating_add(bytes.len()), Some(0))?;
        let mut line_count = 1usize;
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\r' {
                line_count += 1;
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
            } else if bytes[i] == b'\n' {
                line_count += 1;
                i += 1;
            } else {
                i += 1;
            }
        }
        let alloc = line_count.checked_mul(size_of::<u32>()).ok_or_else(|| {
            RestrictedFailure::limit("restricted.compile-alloc-limit", None, None)
        })?;
        meter.charge_owned(alloc, line_count, Some(0))?;
        let mut starts = Vec::with_capacity(line_count);
        starts.push(0);
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\r' {
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
                starts.push(i as u32);
            } else if bytes[i] == b'\n' {
                i += 1;
                starts.push(i as u32);
            } else {
                i += 1;
            }
        }
        Ok(Self { starts })
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.starts.len().saturating_mul(size_of::<u32>())
    }

    /// Resolves a byte offset to 1-based `(line, scalar_column)` charged to phase D.
    pub(crate) fn resolve(
        &self,
        source: &str,
        offset: u32,
        diag: &mut PhaseMeter,
    ) -> (usize, usize) {
        let clamped = clamp_char_boundary(source, offset as usize);
        let clamped_u32 = clamped as u32;
        let line_idx = self
            .starts
            .partition_point(|&start| start <= clamped_u32)
            .saturating_sub(1);
        let line_start = self.starts.get(line_idx).copied().unwrap_or(0) as usize;
        let line_slice = &source[line_start..clamped];
        let _ = diag.charge_work(
            1 + self.starts.len().ilog2() as usize + line_slice.len(),
            None,
        );
        let column = line_slice.chars().count() + 1;
        (line_idx + 1, column)
    }
}

/// Resolves a byte offset by scanning the admitted source prefix once under phase D.
///
/// Counts `\r\n` as one newline and computes 1-based `(line, scalar_column)`.
pub(crate) fn resolve_cold(source: &str, offset: u32, diag: &mut PhaseMeter) -> (usize, usize) {
    let clamped = clamp_char_boundary(source, offset as usize);
    let prefix = &source[..clamped];
    let all_bytes = source.as_bytes();
    let bytes = prefix.as_bytes();
    let _ = diag.charge_work(1 + bytes.len(), None);
    let mut line = 1usize;
    let mut line_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            if all_bytes.get(i + 1) == Some(&b'\n') {
                // If offset lands strictly between `\r` and `\n`, stay on the current line
                // just as `LineIndex::resolve` does (the CRLF terminates at `i + 2`).
                if i + 2 > bytes.len() {
                    break;
                }
                line += 1;
                i += 2;
            } else {
                line += 1;
                i += 1;
            }
            line_start = i;
        } else if bytes[i] == b'\n' {
            line += 1;
            i += 1;
            line_start = i;
        } else {
            i += 1;
        }
    }
    let column = prefix[line_start..].chars().count() + 1;
    (line, column)
}

#[inline]
fn clamp_char_boundary(source: &str, offset: usize) -> usize {
    let clamped = offset.min(source.len());
    source.floor_char_boundary(clamped)
}

/// Formats one bounded diagnostic using the reserved D phase meter.
///
/// Never includes data values, token spellings, source lines, enumerated keys, or render chains.
/// Guaranteed `<= limits.diag_max_bytes` UTF-8 bytes.
pub(crate) fn format_diagnostic(
    failure: RestrictedFailure,
    admitted_source: Option<&str>,
    lines: Option<&LineIndex>,
    limits: &RestrictedLimits,
    diag: &mut PhaseMeter,
) -> Error {
    let (line, column) = match (failure.offset, admitted_source, lines) {
        (Some(offset), Some(source), Some(index)) => index.resolve(source, offset, diag),
        (Some(offset), Some(source), None) => resolve_cold(source, offset, diag),
        _ => (1, 1),
    };

    let cap = limits.diag_max_bytes;
    let _ = diag.charge_owned(cap, 4, None);
    let mut message = String::with_capacity(cap.min(128));
    let _ = write!(
        &mut message,
        "{} at {INLINE_SOURCE_NAME}:{line}:{column}",
        failure.code
    );
    if message.len() > cap {
        let cut = message.floor_char_boundary(cap);
        message.truncate(cut);
    }
    match failure.kind {
        FailureKind::Exceeded => restricted_limit(message, failure.span),
        FailureKind::Error(kind) => Error::new(kind, message, failure.span),
    }
}
