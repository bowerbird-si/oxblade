use super::{Token, TokenKind, echo_delimiters};

use crate::{compile::structural::closer, span::Span};

pub(crate) struct StructuralEligibility {
    pub(crate) directives: Vec<bool>,
    pub(crate) literal_closers: Vec<Span>,
}

/// Work in precompiler order, not storage order after expansion. Blade deletes
/// its comments entirely and replaces stored raw blocks with opaque placeholders.
pub(crate) fn structural_eligibility(source: &str, tokens: &[Token]) -> StructuralEligibility {
    let mut text = Vec::new();
    let mut offsets = Vec::with_capacity(tokens.len());
    for token in tokens {
        offsets.push(text.len());
        let Some(bytes) = token.span.slice(source).map(str::as_bytes) else {
            continue;
        };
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
    let mut literal_closers = Vec::new();
    let mut relocated = std::collections::HashMap::<Vec<u8>, Vec<usize>>::new();
    for (index, token) in tokens.iter().enumerate() {
        let start = offsets[index];
        let end = offsets.get(index + 1).copied().unwrap_or(text.len());
        let mut eligible = false;
        for at in start..end {
            while ranges.peek().is_some_and(|(_, end)| *end <= at) {
                ranges.next();
            }
            let outside = !tag.open && !ranges.peek().is_some_and(|(start, _)| *start <= at);
            if text[at] == b'@' {
                let previous = text.get(at.wrapping_sub(1)).copied();
                if at == start
                    && let TokenKind::Directive(name, args) = &token.kind
                {
                    eligible = outside;
                    // Blade may compile a word-adjacent spelling using a later
                    // regex match. Livewire instead inserts at the match itself.
                    if args.is_none() && closer(name) && previous.is_some_and(super::word) {
                        relocated
                            .entry(text[start..end].to_ascii_lowercase())
                            .or_default()
                            .push(index);
                    }
                } else if token.kind == TokenKind::Text
                    && !relocated.is_empty()
                    && !previous.is_some_and(|byte| super::word(byte) || byte == b'@')
                {
                    let close_end = at
                        + 1
                        + text[at + 1..]
                            .iter()
                            .take_while(|&&byte| super::word(byte))
                            .count();
                    if close_end <= end
                        && let Some(matches) =
                            relocated.get_mut(&text[at..close_end].to_ascii_lowercase())
                        && let Some(original) = matches.pop()
                    {
                        directives[original] = false;
                        if outside {
                            let start = token.span.start + (at - start) as u32;
                            literal_closers.push(Span::new(
                                token.span.file,
                                start,
                                start + (close_end - at) as u32,
                            ));
                        }
                    }
                }
            }
            tag.scan(&text, at);
        }
        directives.push(eligible);
    }
    StructuralEligibility {
        directives,
        literal_closers,
    }
}

// A Rust identifier can abut the less-than operator. The equivalent PHP
// variable starts with '$', so no HTML tag candidate exists in that spelling.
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
        if byte == b'<' && expression.get(at + 1).is_some_and(u8::is_ascii_alphabetic) {
            let end = at
                + 1
                + expression[at + 1..]
                    .iter()
                    .take_while(|&&byte| super::word(byte))
                    .count();
            let rhs = &expression[at + 1..end];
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
