use std::collections::{HashMap, HashSet, VecDeque};

use super::{
    Mode, Token, TokenKind, argument_end, echo_delimiters,
    ends::{Ends, Scan},
    newline_len, skip_horizontal, statement_name_end, take_while, word,
};

use crate::{
    ast::DirectiveName,
    compile::structural::{LiteralMarker, MarkerKind, closer, opens},
    span::Span,
};

pub(crate) struct StructuralEligibility {
    pub(crate) directives: Vec<bool>,
    pub(crate) literal_markers: Vec<LiteralMarker>,
    pub(crate) removals: Vec<Span>,
    pub(crate) earlier_closers: Vec<(Span, Span)>,
}

/// Work in precompiler order, not storage order after expansion. Blade deletes
/// its comments entirely and replaces stored raw blocks with opaque placeholders.
pub(crate) fn structural_eligibility(source: &str, tokens: &[Token]) -> StructuralEligibility {
    let mut text = Vec::new();
    let mut offsets = Vec::with_capacity(tokens.len());
    let mut closer_spellings = HashSet::new();
    for token in tokens {
        offsets.push(text.len());
        let Some(bytes) = token.span.slice(source).map(str::as_bytes) else {
            continue;
        };
        if matches!(&token.kind, TokenKind::Directive(name, None) if closer(name)) {
            closer_spellings.insert(bytes);
        }
        match &token.kind {
            TokenKind::Comment => {}
            TokenKind::Verbatim(_)
            | TokenKind::Php(_)
            | TokenKind::RawPhp(_)
            | TokenKind::Code(_) => {
                text.push(b' ');
            }
            kind => {
                let start = text.len();
                text.extend_from_slice(bytes);
                if let TokenKind::Echo(_, body) | TokenKind::Directive(_, Some(body)) = kind
                    && let Some(expression) = text.get_mut(
                        start + body.start.saturating_sub(token.span.start) as usize
                            ..start + body.end.saturating_sub(token.span.start) as usize,
                    )
                {
                    mask_rust_comparisons(expression);
                }
            }
        }
    }

    let ignored = ignored_ranges(&text);
    let mut ranges = ignored.iter().peekable();
    let mut tag = TagInterior::default();
    let mut directives = Vec::with_capacity(tokens.len());
    let mut literal_markers = Vec::new();
    let mut removals = Vec::new();
    let mut close_boundary = None;
    let mut earlier_closers = Vec::new();
    let mut preceding_closers = HashMap::new();
    let mut relocated = Relocations::default();
    let mut segment_start = 0;
    let mut previous_end = 0;
    for (index, token) in tokens.iter().enumerate() {
        let start = offsets[index];
        let end = offsets.get(index + 1).copied().unwrap_or(text.len());
        if token.span.start != previous_end {
            // Generated chunks were lexed independently. Do not infer word
            // adjacency or relocate a spelling across a source gap.
            segment_start = start;
            relocated.by_name.clear();
            preceding_closers.clear();
            close_boundary = None;
        }
        previous_end = token.span.end;
        if matches!(
            token.kind,
            TokenKind::Escaped { .. }
                | TokenKind::Php(_)
                | TokenKind::RawPhp(_)
                | TokenKind::Code(_)
                | TokenKind::Tag(_)
        ) {
            preceding_closers.clear();
        }
        let mut eligible = false;
        let mut search = LiteralSearch::default();
        for at in start..end {
            while ranges.peek().is_some_and(|(_, end)| *end <= at) {
                ranges.next();
            }
            let outside = !tag.open && !ranges.peek().is_some_and(|(start, _)| *start <= at);
            let source_span = |from: usize, to: usize| {
                Span::new(
                    token.span.file,
                    token.span.start + (from - start) as u32,
                    token.span.start + (to - start) as u32,
                )
            };
            if let Some((boundary, trim)) = close_boundary
                && at == boundary
            {
                if trim {
                    let len = newline_len(&text[at..end]);
                    if len != 0 {
                        removals.push(source_span(at, at + len));
                    }
                }
                // The marker closes a PHP block. Blade compiles the remaining
                // inline HTML separately, so a preceding directive name no
                // longer prevents this escape from being discovered.
                if token.kind == TokenKind::Text
                    && text[at..].starts_with(b"@@")
                    && text.get(at + 2).copied().is_some_and(word)
                {
                    removals.push(source_span(at, at + 1));
                    let name_end = statement_name_end(&text[..end], at + 2);
                    let args_at = skip_horizontal(&text[..end], name_end);
                    if args_at != name_end
                        && text.get(args_at) == Some(&b'(')
                        && argument_end(&text, args_at, Mode::Template).is_some()
                    {
                        removals.push(source_span(name_end, args_at));
                    }
                }
            }
            if text[at] == b'@' {
                let before = &text[segment_start..at];
                let previous = before.last().copied();
                let word_adjacent = previous.is_some_and(word);
                // The first @ consumes an escaped statement only if it can
                // start a regex match itself. In X@@endif the second @ can match.
                let escaped = previous == Some(b'@')
                    && !before
                        .get(before.len().wrapping_sub(2))
                        .copied()
                        .is_some_and(word);
                if at == start
                    && let TokenKind::Directive(name, args) = &token.kind
                {
                    eligible = outside && !word_adjacent && !escaped;
                    let kind = if opens(name, args.is_some()) {
                        Some(MarkerKind::Open)
                    } else if args.is_none() && closer(name) {
                        Some(MarkerKind::Close)
                    } else {
                        None
                    };
                    if eligible && kind == Some(MarkerKind::Close) {
                        close_boundary = Some((end, false));
                        if let Some(&first) = preceding_closers.get(&text[start..end]) {
                            earlier_closers.push((first, token.span));
                        }
                    }
                    preceding_closers.clear();
                    if word_adjacent
                        && let Some(kind) = kind
                        && let Some(spelling) = token.span.slice(source)
                    {
                        // Blade can compile an earlier, word-adjacent spelling.
                        // Livewire writes at the occurrence its regex discovers.
                        relocated.record(source.as_bytes(), token.span, spelling.as_bytes(), kind);
                    }
                } else if word_adjacent && token.kind == TokenKind::Text {
                    let name_end = statement_name_end(&text[..end], at + 1);
                    let spelling = &text[at..name_end];
                    if closer_spellings.contains(spelling) {
                        preceding_closers
                            .entry(spelling)
                            .or_insert_with(|| source_span(at, name_end));
                    }
                } else if !word_adjacent && !escaped {
                    if token.kind == TokenKind::Text {
                        let name_at = at + 1 + usize::from(text.get(at + 1) == Some(&b'@'));
                        if text.get(name_at).copied().is_some_and(word) {
                            // Even an unknown statement advances Blade's replacement cursor.
                            preceding_closers.clear();
                        }
                    }
                    let marker = if close_boundary.is_some_and(|(boundary, _)| at == boundary + 1)
                        && previous == Some(b'@')
                        && (token.kind == TokenKind::Text
                            || matches!(token.kind, TokenKind::Escaped { .. }))
                    {
                        // Comment deletion can put an escaped closer directly
                        // against the previous closer's final word byte.
                        let name_end = take_while(&text[..end], at + 1, word);
                        let name = std::str::from_utf8(&text[at + 1..name_end]).ok();
                        name.and_then(|name| DirectiveName::builtin(&name.to_ascii_lowercase()))
                            .filter(closer)
                            .map(|_| {
                                let args_at = skip_horizontal(&text, name_end);
                                let boundary = if text.get(args_at) == Some(&b'(') {
                                    argument_end(&text, args_at, Mode::Template)
                                        .map_or(name_end, |close| close + 1)
                                } else {
                                    name_end
                                };
                                let last = offsets.partition_point(|&offset| offset < boundary) - 1;
                                let span = Span::new(
                                    token.span.file,
                                    source_span(at, name_end).start,
                                    tokens[last].span.start + (boundary - offsets[last]) as u32,
                                );
                                (
                                    LiteralMarker {
                                        span,
                                        kind: MarkerKind::Close,
                                        relocated_from: None,
                                    },
                                    boundary,
                                )
                            })
                    } else if token.kind == TokenKind::Text {
                        relocated
                            .take_match(token.span, &text[start..end], at - start, &mut search)
                            .map(|marker| {
                                let boundary =
                                    start + (marker.span.end - token.span.start) as usize;
                                (marker, boundary)
                            })
                    } else {
                        None
                    };
                    if let Some((marker, boundary)) = marker
                        && outside
                    {
                        if marker.kind == MarkerKind::Close {
                            close_boundary = Some((boundary, true));
                        }
                        literal_markers.push(marker);
                    }
                }
            }
            tag.scan(&text, at);
        }
        directives.push(eligible);
    }
    StructuralEligibility {
        directives,
        literal_markers,
        removals,
        earlier_closers,
    }
}

#[derive(Default)]
struct Relocations<'a> {
    by_name: HashMap<&'a [u8], Pending<'a>>,
}

struct Pending<'a> {
    kind: MarkerKind,
    spellings: HashMap<&'a [u8], VecDeque<Span>>,
}

#[derive(Default)]
struct LiteralSearch {
    next: usize,
    ends: Ends,
}

impl<'a> Relocations<'a> {
    fn record(&mut self, source: &'a [u8], span: Span, spelling: &'a [u8], kind: MarkerKind) {
        let name_end = take_while(spelling, 1, word);
        let full = match kind {
            MarkerKind::Open if name_end == spelling.len() => {
                // Blade includes trailing horizontal whitespace in a match
                // without arguments, even though its token doesn't own it.
                &source[span.start as usize..skip_horizontal(source, span.end as usize)]
            }
            _ => spelling,
        };
        self.by_name
            .entry(&spelling[..name_end])
            .or_insert_with(|| Pending {
                kind,
                spellings: HashMap::new(),
            })
            .spellings
            .entry(full)
            .or_default()
            .push_back(span);
    }

    fn take_match(
        &mut self,
        token: Span,
        text: &[u8],
        at: usize,
        search: &mut LiteralSearch,
    ) -> Option<LiteralMarker> {
        if at < search.next || self.by_name.is_empty() {
            return None;
        }
        let name_end = take_while(text, at + 1, word);
        let matches = self.by_name.get_mut(&text[at..name_end])?;
        if text[name_end..].starts_with(b"::") && text.get(name_end + 2).copied().is_some_and(word)
        {
            return None;
        }
        let args_at = skip_horizontal(text, name_end);
        let match_end = if text.get(args_at) == Some(&b'(') {
            search
                .ends
                .find(text, args_at + 1, Scan::Paren, Mode::Template, || {
                    argument_end(text, args_at, Mode::Template)
                })
                .map_or(args_at, |close| close + 1)
        } else if matches.kind == MarkerKind::Close {
            // Livewire right-trims closing spellings before inserting a suffix.
            name_end
        } else {
            args_at
        };
        // A directive match consumes its arguments even if its spelling does
        // not match a pending relocation. Do not scan nested matches again.
        search.next = match_end;
        let spelling = &text[at..match_end];
        let span = Span::new(
            token.file,
            token.start + at as u32,
            token.start + match_end as u32,
        );
        let pending = matches.spellings.get_mut(spelling)?;
        let kind = matches.kind;
        let relocated_from = pending.pop_front();
        if pending.is_empty() {
            matches.spellings.remove(spelling);
        }
        if matches.spellings.is_empty() {
            self.by_name.remove(&text[at..name_end]);
        }
        Some(LiteralMarker {
            span,
            kind,
            relocated_from,
        })
    }
}

// A Rust variable (possibly followed by a member chain) can abut < or <!.
// The PHP operand starts with '$', so no HTML tag candidate exists there.
fn mask_rust_comparisons(expression: &mut [u8]) {
    let mut at = 0;
    while let Some(&byte) = expression.get(at) {
        if let Some(end) = super::comment_end(expression, at, false) {
            at = end;
            continue;
        }
        if matches!(byte, b'\'' | b'"') {
            let Some(end) = super::quoted_end(expression, at, true) else {
                break;
            };
            at = end + 1;
            continue;
        }
        let rhs_start = at + 1 + usize::from(expression.get(at + 1) == Some(&b'!'));
        if byte == b'<'
            && expression
                .get(rhs_start)
                .is_some_and(u8::is_ascii_alphabetic)
        {
            let end = take_while(expression, rhs_start, word);
            let rhs = &expression[rhs_start..end];
            let after = expression[end..].trim_ascii_start();
            if !matches!(rhs, b"true" | b"false" | b"None")
                && !after.starts_with(b"(")
                && !after.starts_with(b"::")
            {
                expression[at] = b' ';
            }
        }
        at += 1;
    }
}

// The native script/style matcher uses the first '>' even in quotes, accepts
// only exact closing spellings and excludes only paired ranges.
fn ignored_ranges(text: &[u8]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut openings = [Vec::new(), Vec::new()];
    let mut brackets = text
        .iter()
        .enumerate()
        .filter(|&(_, byte)| *byte == b'>')
        .peekable();
    let mut consumed = 0;
    for (at, _) in text.iter().enumerate().filter(|&(_, byte)| *byte == b'<') {
        if at < consumed {
            continue;
        }
        let tail = &text[at + 1..];
        let (closing, tail) = tail
            .strip_prefix(b"/")
            .map_or((false, tail), |tail| (true, tail));
        for (index, name) in [b"script".as_slice(), b"style"].into_iter().enumerate() {
            if !tail
                .get(..name.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(name))
            {
                continue;
            }
            let after = tail.get(name.len()).copied();
            if closing {
                if after == Some(b'>') {
                    consumed = at + name.len() + 3;
                    if let Some(start) = openings[index].pop() {
                        ranges.push((start, consumed));
                    }
                }
            } else if after == Some(b'>')
                || after.is_some_and(|byte| byte.is_ascii_whitespace() || byte == 11)
            {
                while brackets.peek().is_some_and(|(end, _)| *end < at) {
                    brackets.next();
                }
                if let Some((end, _)) = brackets.next() {
                    consumed = end + 1;
                    openings[index].push(at);
                }
            }
            break;
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        if let Some((_, last)) = merged.last_mut()
            && start <= *last
        {
            *last = (*last).max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

#[derive(Default)]
struct TagInterior {
    open: bool,
    quote: Option<u8>,
    parentheses: usize,
    braces: usize,
}

impl TagInterior {
    fn scan(&mut self, text: &[u8], at: usize) {
        let byte = text[at];
        if byte == b'<' && tag_candidate(&text[at + 1..]) {
            // Native searches backward for the latest candidate, even when
            // a candidate appears inside an earlier tag's quote or expression.
            *self = Self {
                open: true,
                ..Self::default()
            };
        } else if self.open {
            if matches!(byte, b'\'' | b'"') && text.get(at.wrapping_sub(1)) != Some(&b'\\') {
                if self.quote == Some(byte) {
                    self.quote = None;
                } else if self.quote.is_none() {
                    self.quote = Some(byte);
                }
            } else if self.quote.is_none() {
                match byte {
                    b'(' => self.parentheses += 1,
                    b')' => self.parentheses = self.parentheses.saturating_sub(1),
                    b'{' => self.braces += 1,
                    b'}' => self.braces = self.braces.saturating_sub(1),
                    b'>' if self.parentheses == 0 && self.braces == 0 => self.open = false,
                    _ => {}
                }
            }
        }
    }
}

fn tag_candidate(tail: &[u8]) -> bool {
    if let Some(tail) = tail.strip_prefix(b"!") {
        return tail.first().is_some_and(u8::is_ascii_alphabetic);
    }
    let tail = tail.strip_prefix(b"/").unwrap_or(tail);
    tail.first().is_some_and(u8::is_ascii_alphabetic) || echo_delimiters(tail).is_some()
}
