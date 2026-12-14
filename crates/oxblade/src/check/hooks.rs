use std::{cell::OnceCell, sync::Arc};

use crate::span::{FileId, SourceMap, Span};

use super::{Diagnostic, DiagnosticKind, Fix, Report};

/// Package callback run once per checked template during static checking.
pub type TemplateCheck = Arc<dyn Fn(&mut TemplateCheckContext<'_, '_>) + Send + Sync>;

/// Static or dynamic value of an HTML or component-tag attribute scanned during checking.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum HtmlAttributeValue<'a> {
    /// A literal attribute value containing no Blade echo, comment, directive, or PHP tag syntax.
    Literal {
        /// Raw unquoted source slice of the attribute value.
        raw: &'a str,
        /// Byte range of `raw` in the checked template source.
        span: Span,
    },
    /// An attribute value containing Blade interpolation, comments, directives, or PHP tags.
    Dynamic {
        /// Byte range of the unquoted value in the checked template source.
        span: Span,
    },
}

/// One statically named HTML or component-tag attribute scanned from a checked template.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct HtmlAttribute<'a> {
    /// Opening tag name of the enclosing element (for example `button`, `input`, or `x-card`).
    pub element: &'a str,
    /// Byte range of `element` in the checked template source.
    pub element_span: Span,
    /// Attribute name (for example `wire:click`, `wire:model.live`, or `@click`).
    pub name: &'a str,
    /// Byte range of `name` in the checked template source.
    pub name_span: Span,
    /// Attribute value, or `None` for a boolean attribute without `=`.
    pub value: Option<HtmlAttributeValue<'a>>,
    /// Byte range of the full attribute from `name` through the end of its value (including quotes).
    pub span: Span,
}

/// Handle to a diagnostic emitted by a package template check, allowing supplemental notes or fixes.
pub struct DiagnosticHandle<'a>(&'a mut Diagnostic);

impl DiagnosticHandle<'_> {
    /// Appends a supplemental note to this diagnostic if the same note is not already present.
    pub fn note(self, note: impl Into<String>) -> Self {
        let note = note.into();
        if !self.0.notes.contains(&note) {
            self.0.notes.push(note);
        }
        self
    }

    /// Attaches a suggested source replacement to this diagnostic if one is not already set.
    pub fn fix(self, fix: Fix) -> Self {
        self.0.fix.get_or_insert(fix);
        self
    }
}

/// Context supplied to a registered package template check during `Checker` / `blade:check` runs.
pub struct TemplateCheckContext<'a, 'r> {
    view_name: &'a str,
    source_name: &'a str,
    file: FileId,
    source: &'a str,
    attributes: &'a OnceCell<Vec<HtmlAttribute<'a>>>,
    sources: &'a SourceMap,
    report: &'r mut Report,
}

impl<'a> TemplateCheckContext<'a, '_> {
    /// Normalized logical view name (for example `livewire.counter` or `pkg::panel`).
    pub fn view_name(&self) -> &'a str {
        self.view_name
    }

    /// Source label or file path stored in the checker's [`SourceMap`].
    pub fn source_name(&self) -> &'a str {
        self.source_name
    }

    /// Identifier of this template in the checker's [`SourceMap`].
    pub fn file(&self) -> FileId {
        self.file
    }

    /// Full template source text corresponding to [`Self::file`].
    pub fn source(&self) -> &'a str {
        self.source
    }

    /// Lazily scanned statically named HTML and component-tag attributes in source order.
    ///
    /// Skips Blade comments (`{{-- ... --}}`), HTML comments (`<!-- ... -->`), `@verbatim`,
    /// `@php ... @endphp`, `@code ... @endcode`, `<?php ... ?>`, and `<script>` / `<style>`
    /// raw bodies.
    pub fn html_attributes(&self) -> &'a [HtmlAttribute<'a>] {
        self.attributes
            .get_or_init(|| scan_html_attributes(self.file, self.source))
            .as_slice()
    }

    /// Records a diagnostic of the given kind and returns a handle for optional notes or fixes.
    pub fn emit(
        &mut self,
        kind: DiagnosticKind,
        code: &'static str,
        span: Span,
        message: impl Into<String>,
    ) -> DiagnosticHandle<'_> {
        let index = self
            .report
            .add(self.sources, kind, code, span, message.into());
        DiagnosticHandle(&mut self.report.diagnostics[index])
    }

    /// Records a proven error diagnostic.
    pub fn error(
        &mut self,
        code: &'static str,
        span: Span,
        message: impl Into<String>,
    ) -> DiagnosticHandle<'_> {
        self.emit(DiagnosticKind::Error, code, span, message)
    }

    /// Records a warning diagnostic.
    pub fn warn(
        &mut self,
        code: &'static str,
        span: Span,
        message: impl Into<String>,
    ) -> DiagnosticHandle<'_> {
        self.emit(DiagnosticKind::Warning, code, span, message)
    }

    /// Records an unchecked diagnostic for a path that cannot be verified statically.
    pub fn unchecked(
        &mut self,
        code: &'static str,
        span: Span,
        message: impl Into<String>,
    ) -> DiagnosticHandle<'_> {
        self.emit(DiagnosticKind::Unchecked, code, span, message)
    }
}

pub(super) fn normalize_view_name(name: &str) -> String {
    if let Some((namespace, view)) = name.split_once("::") {
        let normalized = view
            .strip_suffix(".blade.html")
            .unwrap_or(view)
            .replace(['/', '\\'], ".");
        format!("{namespace}::{normalized}")
    } else {
        name.strip_suffix(".blade.html")
            .unwrap_or(name)
            .replace(['/', '\\'], ".")
    }
}

pub(super) fn run_template_checks(
    checks: &[TemplateCheck],
    sources: &SourceMap,
    visited: &std::collections::BTreeSet<u32>,
    file_names: &std::collections::BTreeMap<u32, String>,
    report: &mut Report,
) {
    if checks.is_empty() {
        return;
    }
    for &file_id in visited {
        let id = FileId(file_id);
        let (Some(source_name), Some(source)) = (sources.name(id), sources.source(id)) else {
            continue;
        };
        let fallback_name;
        let view_name = match file_names.get(&file_id) {
            Some(name) => name.as_str(),
            None => {
                fallback_name = normalize_view_name(source_name);
                fallback_name.as_str()
            }
        };
        let attributes = OnceCell::new();
        for check in checks {
            let mut cx = TemplateCheckContext {
                view_name,
                source_name,
                file: id,
                source,
                attributes: &attributes,
                sources,
                report,
            };
            check(&mut cx);
        }
    }
}

struct NoCloser {
    blade_comment: usize,
    html_comment: usize,
    triple_echo: usize,
    echo: usize,
    raw_echo: usize,
    raw_php: usize,
    endverbatim: usize,
    endphp: usize,
    endcode: usize,
    end_script: usize,
    end_style: usize,
}

impl NoCloser {
    fn new() -> Self {
        Self {
            blade_comment: usize::MAX,
            html_comment: usize::MAX,
            triple_echo: usize::MAX,
            echo: usize::MAX,
            raw_echo: usize::MAX,
            raw_php: usize::MAX,
            endverbatim: usize::MAX,
            endphp: usize::MAX,
            endcode: usize::MAX,
            end_script: usize::MAX,
            end_style: usize::MAX,
        }
    }
}

fn span_of(file: FileId, start: usize, end: usize) -> Span {
    let start = u32::try_from(start).unwrap_or(u32::MAX);
    let end = u32::try_from(end).unwrap_or(u32::MAX);
    Span::new(file, start, end)
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_tag_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':' | b'.')
}

fn is_attr_name_boundary(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b'=' | b'>' | b'/' | b'"' | b'\'' | b'<' | b'{')
}

fn preceded_by_word_or_at(bytes: &[u8], pos: usize) -> bool {
    pos > 0 && (is_word_byte(bytes[pos - 1]) || bytes[pos - 1] == b'@')
}

/// Returns the byte length of a raw PHP opener (`<?=` or case-insensitive `<?php` followed
/// by ASCII whitespace or EOF, matching oxblade's lexer) at `pos`, if present.
fn raw_php_open_len(bytes: &[u8], pos: usize) -> Option<usize> {
    let rest = bytes.get(pos..)?;
    if rest.starts_with(b"<?=") {
        return Some(3);
    }
    if rest.len() >= 5
        && rest[..5].eq_ignore_ascii_case(b"<?php")
        && rest.get(5).is_none_or(u8::is_ascii_whitespace)
    {
        return Some(5);
    }
    None
}

fn match_directive_keyword(bytes: &[u8], pos: usize, keyword: &[u8]) -> Option<usize> {
    if preceded_by_word_or_at(bytes, pos) {
        return None;
    }
    let after = pos.checked_add(keyword.len())?;
    if !bytes.get(pos..after)?.eq_ignore_ascii_case(keyword) {
        return None;
    }
    if bytes
        .get(after)
        .copied()
        .is_some_and(|b| is_word_byte(b) || b == b':')
    {
        return None;
    }
    Some(after)
}

/// Checks if `bytes[pos..]` starts with an inline Blade echo (`{{{`, `{{`, `{!!`) or raw PHP
/// tag (`<?=`, `<?php`), returning `Some(Some(end))` when closed or `Some(None)` when
/// unterminated.
fn try_skip_interpolation(
    bytes: &[u8],
    pos: usize,
    no_closer: &mut NoCloser,
) -> Option<Option<usize>> {
    let rest = bytes.get(pos..)?;
    if rest.starts_with(b"{{--") {
        return None;
    }
    if rest.starts_with(b"{{{") {
        return Some(find_delimited_close(
            bytes,
            pos,
            3,
            b"}}}",
            &mut no_closer.triple_echo,
        ));
    }
    if rest.starts_with(b"{{") {
        return Some(find_delimited_close(
            bytes,
            pos,
            2,
            b"}}",
            &mut no_closer.echo,
        ));
    }
    if rest.starts_with(b"{!!") {
        return Some(find_delimited_close(
            bytes,
            pos,
            3,
            b"!!}",
            &mut no_closer.raw_echo,
        ));
    }
    if let Some(open_len) = raw_php_open_len(bytes, pos) {
        return Some(find_delimited_close(
            bytes,
            pos,
            open_len,
            b"?>",
            &mut no_closer.raw_php,
        ));
    }
    None
}

fn starts_with_interpolation(bytes: &[u8], pos: usize) -> bool {
    let Some(rest) = bytes.get(pos..) else {
        return false;
    };
    !rest.starts_with(b"{{--")
        && (rest.starts_with(b"{{")
            || rest.starts_with(b"{!!")
            || raw_php_open_len(bytes, pos).is_some())
}

fn find_literal_close(
    source: &str,
    from: usize,
    close: &str,
    no_closer: &mut usize,
) -> Option<usize> {
    if from >= *no_closer {
        return None;
    }
    if let Some(rel) = source[from..].find(close) {
        Some(from + rel + close.len())
    } else {
        *no_closer = (*no_closer).min(from);
        None
    }
}

/// Scans past a Blade echo (`{{ ... }}` or `{!! ... !!}`) or raw PHP tag (`<?php ... ?>`,
/// `<?= ... ?>`) starting at `start`, skipping quoted strings inside the body.
fn find_delimited_close(
    bytes: &[u8],
    start: usize,
    open_len: usize,
    close: &[u8],
    no_closer: &mut usize,
) -> Option<usize> {
    let from = start + open_len;
    if from >= *no_closer {
        return None;
    }
    let mut i = from;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        if let Some(q) = quote {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                // Skip past the backslash and the following byte; any trailing UTF-8
                // continuation bytes (>= 0x80) never match ASCII quotes or delimiters.
                i += 2;
                continue;
            }
            if bytes[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(close) {
            return Some(i + close.len());
        }
        if matches!(bytes[i], b'"' | b'\'') {
            quote = Some(bytes[i]);
        }
        i += 1;
    }
    *no_closer = (*no_closer).min(from);
    None
}

/// Finds a closing Blade directive (`@endverbatim` or `@endphp`) using case-insensitive
/// substring matching, matching oxblade's raw-block lexer.
fn find_directive_closer(
    bytes: &[u8],
    from: usize,
    keyword: &[u8],
    no_closer: &mut usize,
) -> Option<usize> {
    if from >= *no_closer {
        return None;
    }
    let mut i = from;
    while i + keyword.len() <= bytes.len() {
        if bytes[i] == b'@' && bytes[i..i + keyword.len()].eq_ignore_ascii_case(keyword) {
            return Some(i + keyword.len());
        }
        i += 1;
    }
    *no_closer = (*no_closer).min(from);
    None
}

/// Finds `@endcode` while skipping quoted strings and `//` or `/* ... */` comments, matching
/// oxblade's `@code` block lexer.
fn find_code_closer(bytes: &[u8], from: usize, no_closer: &mut usize) -> Option<usize> {
    if from >= *no_closer {
        return None;
    }
    const CLOSE: &[u8] = b"@endcode";
    let mut i = from;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'@'
            && let Some(after) = i.checked_add(CLOSE.len())
            && bytes
                .get(i..after)
                .is_some_and(|part| part.eq_ignore_ascii_case(CLOSE))
            && !bytes.get(after).copied().is_some_and(is_word_byte)
        {
            return Some(after);
        }
        if matches!(byte, b'\'' | b'"') {
            let quote = byte;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if bytes[i..].starts_with(b"//") {
            i += 2;
            while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                i += 1;
            }
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            i += 2;
            while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        i += 1;
    }
    *no_closer = (*no_closer).min(from);
    None
}

/// Scans balanced parentheses starting at `open_paren` (`bytes[open_paren] == b'('`),
/// respecting single- and double-quoted string literals with backslash escapes.
fn find_balanced_parens(bytes: &[u8], open_paren: usize) -> Option<usize> {
    if bytes.get(open_paren) != Some(&b'(') {
        return None;
    }
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = open_paren;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(q) = quote {
            if byte == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if byte == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Skips the raw text body of `<script>` or `<style>` until its closing tag (case-insensitive).
fn find_raw_end_tag(bytes: &[u8], from: usize, tag: &[u8], no_closer: &mut usize) -> usize {
    if from >= *no_closer {
        return bytes.len();
    }
    let mut i = from;
    while i + 2 + tag.len() <= bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1] == b'/'
            && bytes[i + 2..i + 2 + tag.len()].eq_ignore_ascii_case(tag)
        {
            let after_name = i + 2 + tag.len();
            if bytes
                .get(after_name)
                .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
            {
                let mut end = after_name;
                while end < bytes.len() && bytes[end] != b'>' {
                    end += 1;
                }
                return if end < bytes.len() { end + 1 } else { end };
            }
        }
        i += 1;
    }
    *no_closer = (*no_closer).min(from);
    bytes.len()
}

fn skip_ws_and_blade_comments(source: &str, mut pos: usize, no_closer: &mut NoCloser) -> usize {
    let bytes = source.as_bytes();
    loop {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if bytes[pos..].starts_with(b"{{--") {
            match find_literal_close(source, pos + 4, "--}}", &mut no_closer.blade_comment) {
                Some(end) => {
                    pos = end;
                    continue;
                }
                None => return source.len(),
            }
        }
        return pos;
    }
}

/// Skips horizontal ASCII whitespace (`' '` / `'\t'`) only, matching oxblade's lexer rule
/// for distinguishing inline `@php(...)` / `@code(...)` from multiline block `@php` / `@code`.
fn skip_horizontal_ws(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    pos
}

/// Checks whether a raw attribute value slice contains a Blade directive or escaped `@@`.
fn value_contains_blade_directive(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] != b'@' {
            continue;
        }
        if bytes.get(i + 1) == Some(&b'@') {
            return true;
        }
        if !preceded_by_word_or_at(bytes, i)
            && bytes
                .get(i + 1)
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        {
            return true;
        }
    }
    false
}

/// Scans an optional `=value` tail of an HTML attribute starting at `eq_end` (after `=`).
/// Returns `(next_pos, value)`.
fn scan_attribute_value<'a>(
    file: FileId,
    source: &'a str,
    eq_end: usize,
    no_closer: &mut NoCloser,
) -> (usize, HtmlAttributeValue<'a>) {
    let bytes = source.as_bytes();
    let val_pos = skip_ws_and_blade_comments(source, eq_end, no_closer);
    let Some(&first) = bytes.get(val_pos) else {
        let span = span_of(file, eq_end, eq_end);
        return (val_pos, HtmlAttributeValue::Literal { raw: "", span });
    };

    if matches!(first, b'"' | b'\'') {
        let quote = first;
        let content_start = val_pos + 1;
        let mut i = content_start;
        let mut dynamic = false;
        while i < bytes.len() {
            if bytes[i..].starts_with(b"{{--") {
                dynamic = true;
                match find_literal_close(source, i + 4, "--}}", &mut no_closer.blade_comment) {
                    Some(end) => {
                        i = end;
                        continue;
                    }
                    None => {
                        return (
                            source.len(),
                            HtmlAttributeValue::Dynamic {
                                span: span_of(file, content_start, source.len()),
                            },
                        );
                    }
                }
            }
            if let Some(maybe_end) = try_skip_interpolation(bytes, i, no_closer) {
                dynamic = true;
                match maybe_end {
                    Some(end) => {
                        i = end;
                        continue;
                    }
                    None => {
                        return (
                            source.len(),
                            HtmlAttributeValue::Dynamic {
                                span: span_of(file, content_start, source.len()),
                            },
                        );
                    }
                }
            }
            if bytes[i] == quote {
                let raw = &source[content_start..i];
                let span = span_of(file, content_start, i);
                let value = if dynamic || value_contains_blade_directive(raw) {
                    HtmlAttributeValue::Dynamic { span }
                } else {
                    HtmlAttributeValue::Literal { raw, span }
                };
                return (i + 1, value);
            }
            i += 1;
        }
        let raw = &source[content_start..];
        let span = span_of(file, content_start, source.len());
        let value = if dynamic || value_contains_blade_directive(raw) {
            HtmlAttributeValue::Dynamic { span }
        } else {
            HtmlAttributeValue::Literal { raw, span }
        };
        return (source.len(), value);
    }

    // Unquoted attribute value.
    let content_start = val_pos;
    let mut i = content_start;
    let mut dynamic = false;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"{{--") {
            dynamic = true;
            match find_literal_close(source, i + 4, "--}}", &mut no_closer.blade_comment) {
                Some(end) => {
                    i = end;
                    continue;
                }
                None => {
                    return (
                        source.len(),
                        HtmlAttributeValue::Dynamic {
                            span: span_of(file, content_start, source.len()),
                        },
                    );
                }
            }
        }
        if let Some(maybe_end) = try_skip_interpolation(bytes, i, no_closer) {
            dynamic = true;
            match maybe_end {
                Some(end) => {
                    i = end;
                    continue;
                }
                None => {
                    return (
                        source.len(),
                        HtmlAttributeValue::Dynamic {
                            span: span_of(file, content_start, source.len()),
                        },
                    );
                }
            }
        }
        if bytes[i].is_ascii_whitespace()
            || bytes[i] == b'>'
            || (bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'>'))
        {
            break;
        }
        i += 1;
    }
    let raw = &source[content_start..i];
    let span = span_of(file, content_start, i);
    let value = if dynamic || value_contains_blade_directive(raw) {
        HtmlAttributeValue::Dynamic { span }
    } else {
        HtmlAttributeValue::Literal { raw, span }
    };
    (i, value)
}

/// Checks if a `@...` token inside an opening HTML tag is a Blade directive (such as
/// `@if(...)`, `@class(...)`, `@endif`) rather than an HTML/Alpine attribute (`@click="..."`).
/// Returns `Some(next_pos)` when a Blade directive was consumed, or `None` when it should be
/// parsed as an HTML attribute.
fn try_skip_tag_directive(source: &str, pos: usize, no_closer: &mut NoCloser) -> Option<usize> {
    let bytes = source.as_bytes();
    if bytes.get(pos) != Some(&b'@') {
        return None;
    }
    // `@@...` is an escaped literal, not a Blade directive.
    if bytes.get(pos + 1) == Some(&b'@') {
        return None;
    }
    if !bytes
        .get(pos + 1)
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        return None;
    }
    let mut name_end = pos + 2;
    while name_end < bytes.len() && is_word_byte(bytes[name_end]) {
        name_end += 1;
    }
    // Optional namespaced directive `@ns::name`.
    if bytes.get(name_end..name_end + 2) == Some(b"::")
        && bytes
            .get(name_end + 2)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        name_end += 3;
        while name_end < bytes.len() && is_word_byte(bytes[name_end]) {
            name_end += 1;
        }
    }
    // If immediately followed by `.` or `-` or `:` (like `@click.prevent="..."`),
    // it is an Alpine/HTML attribute name, not a Blade directive.
    if bytes
        .get(name_end)
        .is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'(' | b'=' | b'>' | b'/'))
    {
        return None;
    }
    let after_ws = skip_ws_and_blade_comments(source, name_end, no_closer);
    match bytes.get(after_ws) {
        // `@click="..."` or `@click = "..."` is an HTML attribute.
        Some(b'=') => None,
        // `@if(...)`, `@class(...)`, `@disabled(...)` is a Blade directive with arguments.
        Some(b'(') => match find_balanced_parens(bytes, after_ws) {
            Some(end) => Some(end),
            None => Some(source.len()),
        },
        // Bare `@endif`, `@else`, `@endunless`, etc.
        _ => Some(name_end),
    }
}

/// Scans statically named HTML and component-tag attributes from `source` in linear time.
pub(super) fn scan_html_attributes<'a>(file: FileId, source: &'a str) -> Vec<HtmlAttribute<'a>> {
    let mut result = Vec::new();
    let bytes = source.as_bytes();
    let mut no_closer = NoCloser::new();
    let mut i = 0usize;

    while i < bytes.len() {
        // Skip Blade comments `{{-- ... --}}`.
        if bytes[i..].starts_with(b"{{--") {
            i = find_literal_close(source, i + 4, "--}}", &mut no_closer.blade_comment)
                .unwrap_or(bytes.len());
            continue;
        }
        // Skip Blade echoes (`{{{ ... }}}`, `{{ ... }}`, `{!! ... !!}`) and raw PHP tags
        // (`<?php ... ?>`, `<?= ... ?>`).
        if let Some(maybe_end) = try_skip_interpolation(bytes, i, &mut no_closer) {
            i = maybe_end.unwrap_or(bytes.len());
            continue;
        }
        // Skip HTML comments `<!-- ... -->`.
        if bytes[i..].starts_with(b"<!--") {
            i = find_literal_close(source, i + 4, "-->", &mut no_closer.html_comment)
                .unwrap_or(bytes.len());
            continue;
        }
        // Skip `@verbatim ... @endverbatim`, `@php ... @endphp` / `@php(...)`, and
        // `@code ... @endcode` / `@code(...)`.
        if bytes[i] == b'@' {
            if let Some(after) = match_directive_keyword(bytes, i, b"@verbatim") {
                i = find_directive_closer(
                    bytes,
                    after,
                    b"@endverbatim",
                    &mut no_closer.endverbatim,
                )
                .unwrap_or(bytes.len());
                continue;
            }
            if let Some(after) = match_directive_keyword(bytes, i, b"@php") {
                let look = skip_horizontal_ws(bytes, after);
                if bytes.get(look) == Some(&b'(') {
                    i = find_balanced_parens(bytes, look).unwrap_or(bytes.len());
                } else {
                    i = find_directive_closer(bytes, after, b"@endphp", &mut no_closer.endphp)
                        .unwrap_or(bytes.len());
                }
                continue;
            }
            if let Some(after) = match_directive_keyword(bytes, i, b"@code") {
                let look = skip_horizontal_ws(bytes, after);
                if bytes.get(look) == Some(&b'(') {
                    i = find_balanced_parens(bytes, look).unwrap_or(bytes.len());
                } else {
                    i = find_code_closer(bytes, after, &mut no_closer.endcode)
                        .unwrap_or(bytes.len());
                }
                continue;
            }
        }

        // Opening HTML or component tag `<tag ...>`.
        if bytes[i] == b'<' && bytes.get(i + 1).is_some_and(u8::is_ascii_alphabetic) {
            let elem_start = i + 1;
            let mut elem_end = elem_start + 1;
            while elem_end < bytes.len() && is_tag_name_byte(bytes[elem_end]) {
                elem_end += 1;
            }
            let valid_after = bytes.get(elem_end).is_some_and(|b| {
                b.is_ascii_whitespace() || matches!(b, b'>' | b'/' | b'{' | b'@' | b'<')
            });
            if !valid_after {
                i = elem_end;
                continue;
            }
            let element = &source[elem_start..elem_end];
            let element_span = span_of(file, elem_start, elem_end);
            let mut self_closing = false;
            i = elem_end;

            // Scan attributes inside `<element ...>`.
            while i < bytes.len() {
                i = skip_ws_and_blade_comments(source, i, &mut no_closer);
                let Some(&byte) = bytes.get(i) else {
                    break;
                };
                if byte == b'>' {
                    i += 1;
                    break;
                }
                if byte == b'/' {
                    if bytes.get(i + 1) == Some(&b'>') {
                        self_closing = true;
                        i += 2;
                        break;
                    }
                    i += 1;
                    continue;
                }
                // Blade directive inside a tag (`@if(...)`, `@class(...)`, `@endif`),
                // while leaving Alpine `@click="..."` as an HTML attribute.
                if byte == b'@'
                    && let Some(next) = try_skip_tag_directive(source, i, &mut no_closer)
                {
                    i = next;
                    continue;
                }
                // Stray delimiter inside malformed tag: advance safely unless it opens an
                // inline echo or raw PHP tag (`{{`, `{{{`, `{!!`, `<?=`, `<?php`), which is
                // handled as a spread or leading dynamic attribute name below.
                if !starts_with_interpolation(bytes, i)
                    && matches!(byte, b'=' | b'"' | b'\'' | b'<' | b'{')
                {
                    i += 1;
                    continue;
                }

                // Scan attribute name.
                let name_start = i;
                let mut dynamic_name = false;
                while i < bytes.len() && !is_attr_name_boundary(bytes[i]) {
                    i += 1;
                }
                let name_end = i;

                // Consume any leading or embedded Blade echo/comment or raw PHP tag in the
                // attribute name (e.g. `{{ attributes }}`, `{{ $attr }}="a > b"`,
                // `{{ $prefix }}wire:click="x"`, `data-{{ k }}="v"`, `<?= $k ?>="v"`),
                // along with its contiguous suffix and any `=value`, without emitting it.
                while i < bytes.len() {
                    if bytes[i..].starts_with(b"{{--") {
                        dynamic_name = true;
                        i = find_literal_close(source, i + 4, "--}}", &mut no_closer.blade_comment)
                            .unwrap_or(bytes.len());
                    } else if let Some(maybe_end) = try_skip_interpolation(bytes, i, &mut no_closer)
                    {
                        dynamic_name = true;
                        i = maybe_end.unwrap_or(bytes.len());
                    } else {
                        break;
                    }
                    while i < bytes.len() && !is_attr_name_boundary(bytes[i]) {
                        i += 1;
                    }
                }

                let after_name = skip_ws_and_blade_comments(source, i, &mut no_closer);
                let (attr_end, value) = if bytes.get(after_name) == Some(&b'=') {
                    let (end, value) =
                        scan_attribute_value(file, source, after_name + 1, &mut no_closer);
                    i = end;
                    (end, Some(value))
                } else {
                    i = after_name;
                    (name_end, None)
                };

                if !dynamic_name && name_end > name_start {
                    result.push(HtmlAttribute {
                        element,
                        element_span,
                        name: &source[name_start..name_end],
                        name_span: span_of(file, name_start, name_end),
                        value,
                        span: span_of(file, name_start, attr_end),
                    });
                }
            }

            if !self_closing {
                if element.eq_ignore_ascii_case("script") {
                    i = find_raw_end_tag(bytes, i, b"script", &mut no_closer.end_script);
                } else if element.eq_ignore_ascii_case("style") {
                    i = find_raw_end_tag(bytes, i, b"style", &mut no_closer.end_style);
                }
            }
            continue;
        }

        i += 1;
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(source: &str) -> Vec<HtmlAttribute<'_>> {
        scan_html_attributes(FileId(0), source)
    }

    #[test]
    fn scans_literal_dynamic_unquoted_and_boolean_attributes_with_exact_spans() {
        let source = concat!(
            r#"<button wire:click="increment" wire:model.live='form.title' "#,
            r#"wire:loading.attr=disabled wire:ignore "#,
            r#"wire:target="items.{{ id }}.save" wire:confirm="@if(ok) Sure? @endif">"#,
            "Go</button>",
        );
        let attrs = scan(source);
        assert_eq!(attrs.len(), 6);

        assert_eq!(attrs[0].element, "button");
        assert_eq!(attrs[0].element_span.slice(source), Some("button"));
        assert_eq!(attrs[0].name, "wire:click");
        assert_eq!(attrs[0].name_span.slice(source), Some("wire:click"));
        assert_eq!(
            attrs[0].span.slice(source),
            Some(r#"wire:click="increment""#)
        );
        assert_eq!(
            attrs[0].value,
            Some(HtmlAttributeValue::Literal {
                raw: "increment",
                span: Span::new(FileId(0), 20, 29),
            })
        );
        assert_eq!(
            match attrs[0].value {
                Some(HtmlAttributeValue::Literal { span, .. }) => span.slice(source),
                _ => None,
            },
            Some("increment")
        );

        assert_eq!(attrs[1].name, "wire:model.live");
        assert_eq!(
            attrs[1].value,
            Some(HtmlAttributeValue::Literal {
                raw: "form.title",
                span: attrs[1]
                    .value
                    .map(|v| match v {
                        HtmlAttributeValue::Literal { span, .. }
                        | HtmlAttributeValue::Dynamic { span } => span,
                    })
                    .unwrap(),
            })
        );

        assert_eq!(attrs[2].name, "wire:loading.attr");
        assert!(matches!(
            attrs[2].value,
            Some(HtmlAttributeValue::Literal {
                raw: "disabled",
                ..
            })
        ));

        assert_eq!(attrs[3].name, "wire:ignore");
        assert_eq!(attrs[3].value, None);
        assert_eq!(attrs[3].span, attrs[3].name_span);

        assert_eq!(attrs[4].name, "wire:target");
        assert!(matches!(
            attrs[4].value,
            Some(HtmlAttributeValue::Dynamic { .. })
        ));

        assert_eq!(attrs[5].name, "wire:confirm");
        assert!(matches!(
            attrs[5].value,
            Some(HtmlAttributeValue::Dynamic { .. })
        ));
    }

    #[test]
    fn preserves_emails_and_dollar_actions_as_literal() {
        let source = r#"<button wire:click="$dispatch('notify', { to: 'a@b.com' })">Send</button>"#;
        let attrs = scan(source);
        assert_eq!(attrs.len(), 1);
        assert!(matches!(
            attrs[0].value,
            Some(HtmlAttributeValue::Literal {
                raw: "$dispatch('notify', { to: 'a@b.com' })",
                ..
            })
        ));
    }

    #[test]
    fn distinguishes_blade_directives_inside_tags_from_alpine_shorthand() {
        let source = concat!(
            r#"<button @if(count > 0) wire:click="save" @endif "#,
            r#"@class(['btn' => count > 0]) @click="open()" @click.prevent="close()">"#,
        );
        let attrs = scan(source);
        let names: Vec<_> = attrs.iter().map(|a| (a.name, a.value)).collect();
        assert_eq!(names.len(), 3);
        assert_eq!(names[0].0, "wire:click");
        assert!(matches!(
            names[0].1,
            Some(HtmlAttributeValue::Literal { raw: "save", .. })
        ));
        assert_eq!(names[1].0, "@click");
        assert!(matches!(
            names[1].1,
            Some(HtmlAttributeValue::Literal { raw: "open()", .. })
        ));
        assert_eq!(names[2].0, "@click.prevent");
        assert!(matches!(
            names[2].1,
            Some(HtmlAttributeValue::Literal { raw: "close()", .. })
        ));
    }

    #[test]
    fn skips_comments_verbatim_php_code_and_script_style_bodies() {
        let source = concat!(
            "{{-- <button wire:click=\"commented\"> --}}\n",
            "<!-- <button wire:click=\"html-commented\"> -->\n",
            "@verbatim <button wire:click=\"verbatim\"> @endverbatim\n",
            "@php $x = '<button wire:click=\"php-block\">'; @endphp\n",
            "@php\n(noop());\n$x = '<button wire:click=\"multiline-php-paren\">';\n@endphp\n",
            "@php($y = '<button wire:click=\"php-inline\">')\n",
            "@code\n(noop());\nlet x = '<button wire:click=\"code-block\">';\n@endcode\n",
            "@code(let y = '<button wire:click=\"code-inline\">')\n",
            "<?PHP echo '<button wire:click=\"raw-php\">'; ?>\n",
            "<script type=\"module\">const s = '<button wire:click=\"in-script\">'; if (a < b && c > d) {}</script>\n",
            "<style media=\"screen\">.x { content: '<button wire:click=\"in-style\">'; }</style>\n",
            "{{ '<button wire:click=\"in-echo\">' }}\n",
            "user@php.net <button wire:click=\"real\">Real</button>\n",
        );
        let attrs = scan(source);
        let pairs: Vec<_> = attrs
            .iter()
            .map(|a| {
                let raw = match a.value {
                    Some(HtmlAttributeValue::Literal { raw, .. }) => raw,
                    _ => "<other>",
                };
                (a.element, a.name, raw)
            })
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("script", "type", "module"),
                ("style", "media", "screen"),
                ("button", "wire:click", "real"),
            ]
        );
    }

    #[test]
    fn handles_raw_php_inside_tags_and_attribute_values() {
        let source = concat!(
            r#"<button <?php echo 'disabled'; ?> wire:click="<?= $action ?>" "#,
            r#"wire:confirm="<?php echo "are you sure?"; ?>" "#,
            r#"wire:target=<?= $target ?> data-<?= $key ?>="val" wire:model="title">"#,
        );
        let attrs = scan(source);
        assert_eq!(attrs.len(), 4);
        assert_eq!(attrs[0].name, "wire:click");
        assert!(matches!(
            attrs[0].value,
            Some(HtmlAttributeValue::Dynamic { .. })
        ));
        assert_eq!(attrs[1].name, "wire:confirm");
        assert!(matches!(
            attrs[1].value,
            Some(HtmlAttributeValue::Dynamic { .. })
        ));
        assert_eq!(attrs[2].name, "wire:target");
        assert!(matches!(
            attrs[2].value,
            Some(HtmlAttributeValue::Dynamic { .. })
        ));
        assert_eq!(attrs[3].name, "wire:model");
        assert!(matches!(
            attrs[3].value,
            Some(HtmlAttributeValue::Literal { raw: "title", .. })
        ));
    }

    #[test]
    fn handles_multibyte_utf8_everywhere_without_panicking() {
        let source = concat!(
            "<p>Café — €10 ✓ 🚀</p>\n",
            "{{-- café comment --}}\n",
            "{{ \"\\é\" }}\n",
            "@php($s = '\\é')\n",
            "<script>const x = 'café €';</script>\n",
            "<style>/* café — */</style>\n",
            "<button aria-label=\"Café €\" data-résumé=café✓ wire:click=\"save\">✓</button>\n",
        );
        let attrs = scan(source);
        assert_eq!(attrs.len(), 3);
        assert_eq!(attrs[0].name, "aria-label");
        assert_eq!(
            attrs[0].value.and_then(|v| match v {
                HtmlAttributeValue::Literal { raw, span } => {
                    assert_eq!(span.slice(source), Some(raw));
                    Some(raw)
                }
                HtmlAttributeValue::Dynamic { .. } => None,
            }),
            Some("Café €")
        );
        assert_eq!(attrs[1].name, "data-résumé");
        assert_eq!(
            attrs[1].value.and_then(|v| match v {
                HtmlAttributeValue::Literal { raw, span } => {
                    assert_eq!(span.slice(source), Some(raw));
                    Some(raw)
                }
                HtmlAttributeValue::Dynamic { .. } => None,
            }),
            Some("café✓")
        );
        assert_eq!(attrs[2].name, "wire:click");
        assert!(matches!(
            attrs[2].value,
            Some(HtmlAttributeValue::Literal { raw: "save", .. })
        ));
    }

    #[test]
    fn handles_quotes_inside_echo_values_and_skips_dynamic_attribute_names() {
        let source = concat!(
            r#"<button wire:click="{{ ok ? "a" : "b" }}" data-{{ key }}="val" "#,
            r#"{{ attr }}="a > b" <?= php_attr ?>="c > d" "#,
            r#"{{ prefix }}wire:click="bogus" <?= php_prefix ?>wire:click="bogus" "#,
            r#"{{{ legacy_attrs }}} {{ attributes }} wire:model="title" />"#,
        );
        let attrs = scan(source);
        assert_eq!(attrs.len(), 2);
        assert_eq!(attrs[0].name, "wire:click");
        assert!(matches!(
            attrs[0].value,
            Some(HtmlAttributeValue::Dynamic { .. })
        ));
        assert_eq!(attrs[1].name, "wire:model");
        assert!(matches!(
            attrs[1].value,
            Some(HtmlAttributeValue::Literal { raw: "title", .. })
        ));
    }

    #[test]
    fn handles_case_insensitive_directives_and_code_strings() {
        let source = concat!(
            "@VERBATIM <button wire:click=\"nope\">Hello@ENDVERBATIM\n",
            "@PHP echo 1@ENDPHP\n",
            "@CODE\n",
            "let marker = \"@endcode <button wire:click='nope'>\";\n",
            "// @endcode <button wire:click='nope'>\r",
            "/* @endcode <button wire:click='nope'> */\n",
            "break@ENDCODE\n",
            "@php:custom <button wire:click=\"real\" />\n",
        );
        let attrs = scan(source);
        assert_eq!(attrs.len(), 1);
        assert_eq!(attrs[0].name, "wire:click");
        assert!(matches!(
            attrs[0].value,
            Some(HtmlAttributeValue::Literal { raw: "real", .. })
        ));
    }

    #[test]
    fn scans_component_and_namespaced_tags() {
        let source = r#"<x-card wire:key="c1"><livewire:counter wire:poll="tick" /></x-card>"#;
        let attrs = scan(source);
        assert_eq!(attrs.len(), 2);
        assert_eq!((attrs[0].element, attrs[0].name), ("x-card", "wire:key"));
        assert_eq!(
            (attrs[1].element, attrs[1].name),
            ("livewire:counter", "wire:poll")
        );
    }

    #[test]
    fn handles_unterminated_constructs_without_panicking_or_quadratic_blowup() {
        let pathological = format!(
            "{}{}{}{}",
            "{{ ".repeat(500),
            "<!-- ".repeat(500),
            "<div @if(".repeat(500),
            r#"<button wire:click="unterminated café"#,
        );
        let _ = scan(&pathological);
    }
}
