use super::{Token, TokenKind, echo_delimiters};

/// Precompiler input order can differ from storage order after expansion.
/// Preserve positions in the token stream while masking stored raw blocks and
/// Blade comments, just as Blade does before the native precompiler.
pub(crate) fn structural_eligibility(source: &str, tokens: &[Token]) -> Vec<bool> {
    let mut text = Vec::new();
    let mut offsets = Vec::with_capacity(tokens.len());
    for token in tokens {
        offsets.push(text.len());
        let Some(bytes) = token.span.slice(source).map(str::as_bytes) else {
            continue;
        };
        if matches!(
            token.kind,
            TokenKind::Verbatim(_)
                | TokenKind::Php(_)
                | TokenKind::RawPhp(_)
                | TokenKind::Code(_)
                | TokenKind::Comment
        ) {
            // A non-word placeholder retains source separation without letting
            // an authored '<script>' escape the protected block.
            text.push(b' ');
        } else {
            let start = text.len();
            text.extend_from_slice(bytes);
            // Keep the Blade delimiters for tag nesting and dynamic tag names,
            // but do not interpret Rust expression contents as HTML.
            if let TokenKind::Echo(_, body) | TokenKind::Directive(_, Some(body)) = token.kind
                && let Some(expression) = text.get_mut(
                    start + body.start.saturating_sub(token.span.start) as usize
                        ..start + body.end.saturating_sub(token.span.start) as usize,
                )
            {
                expression.fill(b' ');
            }
        }
    }

    let ignored = ignored_ranges(&text);
    let mut ranges = ignored.iter().peekable();
    let mut tag = TagInterior::default();
    let mut scanned = 0;
    tokens
        .iter()
        .zip(offsets)
        .map(|(token, at)| {
            while scanned < at {
                tag.scan(&text, scanned);
                scanned += 1;
            }
            while ranges.peek().is_some_and(|(_, end)| *end <= at) {
                ranges.next();
            }
            matches!(token.kind, TokenKind::Directive(..))
                && !tag.open
                && !ranges.peek().is_some_and(|(start, _)| *start <= at)
        })
        .collect()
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
