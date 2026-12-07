//! Statement discovery from Livewire 4.4.11 and Laravel Blade 13.39.0 (MIT).
//!
//! Livewire and Blade use the same byte regex, but their second passes differ.
//! Livewire visits matches backwards and rewrites at the discovered position.
//! Blade visits them forwards and replaces the first spelling after its cursor.
//! AST projection, including the latter's relocated statements, is separate.

use std::{borrow::Cow, collections::BTreeMap, ops::Range, sync::LazyLock};

use regex::bytes::Regex;

use super::super::{comment_end, take_while, word};
use crate::lexer::DirectiveTable;

static STATEMENTS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    // PCRE has no /u or UCP here. [\s\S] includes newlines and invalid UTF-8.
    Regex::new(r"(?-u:\B@(@?\w+(?:::\w+)?)([ \t]*)(\(([\s\S]*?)\))?)").ok()
});

#[derive(Clone)]
pub(super) struct Statement {
    pub(super) head: usize,
    pub(super) name_end: usize,
    pub(super) end: usize,
    pub(super) args: Option<Range<usize>>,
    pub(super) escaped: bool,
}

pub(super) fn discover(text: &[u8]) -> Vec<Statement> {
    let Some(regex) = STATEMENTS.as_ref() else {
        return Vec::new();
    };
    regex
        .captures_iter(text)
        .filter_map(|captures| {
            let full = captures.get(0)?;
            let name = captures.get(1)?;
            Some(Statement {
                head: full.start(),
                name_end: name.end(),
                end: full.end(),
                args: captures.get(4).map(|part| part.range()),
                escaped: name.as_bytes().starts_with(b"@"),
            })
        })
        .collect()
}

impl Statement {
    /// Extend the lazy match to the first ')' which is a PHP punctuation
    /// token and leaves equal counts. PCRE doesn't balance parentheses, and
    /// braces/brackets (including Blade echo delimiters) aren't parens.
    pub(super) fn balance(&mut self, text: &[u8]) {
        let Some(args) = &mut self.args else { return };
        // PHP constructs the capture with `?: null`.
        if args.start == args.end || &text[args.clone()] == b"0" {
            return;
        }
        let mut depth = 1_usize;
        let mut at = args.start;
        while let Some(&next) = text.get(at) {
            if matches!(next, b'\'' | b'"' | b'`') {
                let Some(end) = quoted_end(text, at) else {
                    break;
                };
                at = end + 1;
                continue;
            }
            let tail = &text[at..];
            if tail.starts_with(b"<<<")
                && let Some(end) = heredoc_end(tail)
            {
                at += end;
                continue;
            }
            if tail.starts_with(b"?>") {
                let Some(open) = next_php_open(&tail[2..]) else {
                    break;
                };
                at += 2 + open;
                continue;
            }
            if !tail.starts_with(b"#[")
                && let Some(end) = comment_end(text, at, true)
            {
                // In PHP a single-line comment ends before T_CLOSE_TAG.
                at = if tail.starts_with(b"/*") {
                    end
                } else {
                    text[at..end]
                        .windows(2)
                        .position(|pair| pair == b"?>")
                        .map_or(end, |offset| at + offset)
                };
                continue;
            }
            match next {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        self.end = at + 1;
                        args.end = at;
                        return;
                    }
                }
                _ => {}
            }
            at += 1;
        }
        // Livewire appends the remaining bytes and a synthetic ')' if no
        // raw ')' remains. The replacement cannot match the actual subject.
        self.end = text.len() + usize::from(!text.ends_with(b")"));
    }
}

fn quoted_end(text: &[u8], start: usize) -> Option<usize> {
    let mut quote = text[start];
    let mut at = start + 1;
    let mut enclosing = Vec::new();
    while let Some(&next) = text.get(at) {
        if quote == b'{' {
            // PHP in a double-quoted interpolation can itself contain
            // quotes, braces and comments. Only the matching closing brace
            // returns to the outer encapsed string.
            if let Some(end) = comment_end(text, at, true) {
                at = end;
                continue;
            }
            match next {
                b'}' => quote = enclosing.pop()?,
                b'{' | b'"' | b'\'' | b'`' => {
                    enclosing.push(quote);
                    quote = next;
                }
                _ => {}
            }
        } else if next == quote {
            let Some(parent) = enclosing.pop() else {
                return Some(at);
            };
            quote = parent;
        } else if next == b'\\' {
            at += 2;
            continue;
        } else if quote != b'\'' {
            let tail = &text[at..];
            if tail.starts_with(b"{$") || tail.starts_with(b"${") {
                enclosing.push(quote);
                quote = b'{';
                at += usize::from(next == b'$');
            }
        }
        at += 1;
    }
    None
}

// The parenthesis check only needs to know which bytes are punctuation
// tokens. Labels and indentation here are PHP byte identifiers, not a
// Blade statement name or a Rust identifier.
fn heredoc_end(tail: &[u8]) -> Option<usize> {
    static LABEL: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"(?-u:\A<<<[ \t]*(?:'([a-zA-Z_\x80-\xff][a-zA-Z_0-9\x80-\xff]*)'"#,
            r#"|"([a-zA-Z_\x80-\xff][a-zA-Z_0-9\x80-\xff]*)""#,
            r#"|([a-zA-Z_\x80-\xff][a-zA-Z_0-9\x80-\xff]*))(?:\r\n|\r|\n))"#,
        ))
        .ok()
    });
    let groups = LABEL.as_ref()?.captures(tail)?;
    let label = groups
        .get(1)
        .or_else(|| groups.get(2))
        .or_else(|| groups.get(3))?
        .as_bytes();
    let mut at = groups.get(0)?.end();
    while at < tail.len() {
        let start = super::super::skip_horizontal(tail, at);
        if tail[start..].starts_with(label)
            && !tail
                .get(start + label.len())
                .is_some_and(|&byte| word(byte) || byte >= 128)
        {
            return Some(start + label.len());
        }
        let end = take_while(tail, at, |byte| !matches!(byte, b'\r' | b'\n'));
        at = end + super::super::newline_len(&tail[end..]);
    }
    Some(tail.len())
}

fn next_php_open(text: &[u8]) -> Option<usize> {
    for (at, _) in text
        .windows(2)
        .enumerate()
        .filter(|(_, bytes)| *bytes == b"<?")
    {
        let tail = &text[at + 2..];
        if tail.starts_with(b"=") {
            return Some(at + 3);
        }
        if tail
            .get(..3)
            .is_some_and(|bytes| bytes.eq_ignore_ascii_case(b"php"))
            && tail.get(3).is_none_or(u8::is_ascii_whitespace)
        {
            return Some(at + 5);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Open,
    Close,
    Exit,
}

const OPEN: &[&[u8]] = &[
    b"if", b"unless", b"error", b"isset", b"empty", b"auth", b"guest", b"switch", b"foreach",
    b"forelse", b"while", b"for",
];

/// Livewire searches the complete match, not only capture group 1. The
/// regex alternatives are unanchored, and openings win over closings/exits.
/// Translating the lookaheads instead of consuming a byte keeps an @ in a
/// quoted argument eligible *only* as part of this statement's classification.
pub(super) fn classify(spelling: &[u8], table: &DirectiveTable) -> Option<Kind> {
    let mentions = || {
        spelling
            .iter()
            .enumerate()
            .filter(|&(_, byte)| *byte == b'@')
            .map(|(index, _)| &spelling[index + 1..])
    };
    let starts = |tail: &[u8], name: &[u8]| {
        tail.get(..name.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(name))
            && !tail.get(name.len()).is_some_and(u8::is_ascii_alphabetic)
    };
    let conditions = table.compile_config.conditions();
    let opening = |tail: &[u8], name: &[u8]| {
        starts(tail, name)
            && (!name.starts_with(b"empty")
                || tail[take_while(tail, name.len(), |b| matches!(b, b' ' | b'\t' | 11 | 12))..]
                    .starts_with(b"("))
    };
    if mentions().any(|tail| {
        OPEN.iter().any(|name| opening(tail, name))
            || conditions.iter().any(|name| opening(tail, name.as_bytes()))
    }) {
        return Some(Kind::Open);
    }
    if mentions().any(|tail| {
        tail.get(..3)
            .is_some_and(|head| head.eq_ignore_ascii_case(b"end"))
            && (OPEN.iter().any(|name| starts(&tail[3..], name))
                || conditions
                    .iter()
                    .any(|name| starts(&tail[3..], name.as_bytes())))
    }) {
        return Some(Kind::Close);
    }
    // With smart wire keys off, suffixLoopEmptyDirective is a no-op and,
    // due to the elseif chain, takes precedence over an early-exit match.
    if mentions().any(|tail| {
        tail.get(..5)
            .is_some_and(|part| part.eq_ignore_ascii_case(b"empty"))
            && !tail[take_while(tail, 5, |b| b.is_ascii_whitespace() || b == 11)..]
                .starts_with(b"(")
    }) {
        return None;
    }
    mentions()
        .any(|tail| {
            [b"continue".as_slice(), b"break"].into_iter().any(|name| {
                tail.starts_with(name) && !tail.get(name.len()).is_some_and(u8::is_ascii_alphabetic)
            })
        })
        .then_some(Kind::Exit)
}

// These are the source rewrites, not the emitted HTML bytes. They matter
// when a lazy match expands over a directive already processed to its right.
const OPEN_GUARD: &[u8] = br"<?php if(\Livewire\Mechanisms\ExtendBlade\ExtendBlade::isRenderingLivewireComponent()): ?><!--[if BLOCK]><![endif]--><?php endif; ?>";
const CLOSE_GUARD: &[u8] = br"<?php if(\Livewire\Mechanisms\ExtendBlade\ExtendBlade::isRenderingLivewireComponent()): ?><!--[if ENDBLOCK]><![endif]--><?php endif; ?>";

#[derive(Debug)]
pub(super) struct Match {
    pub(super) index: usize,
    pub(super) kind: Kind,
    pub(super) end: usize,
}

struct Rewrite {
    end: usize,
    bytes: Cow<'static, [u8]>,
}

/// Livewire visits the initial preg_match_all offsets in reverse. Never run
/// the regex again over earlier matches or over Blade echo sub-tokens.
pub(super) fn placements(
    text: &[u8],
    statements: &[Statement],
    outside: &[bool],
    table: &DirectiveTable,
) -> Vec<Match> {
    let mut rewritten = BTreeMap::<usize, Rewrite>::new();
    let mut output = Vec::new();
    let mut i = statements.len();
    while i != 0 {
        i -= 1;
        let index = i;
        let raw = &statements[i];
        if raw.escaped || !outside[i] {
            continue;
        }

        let mut statement = raw.clone();
        statement.balance(text);
        // Usually neither the regex match nor its expansion reaches a later
        // rewrite. Build a mutable-subject view only for the overlap case,
        // keeping a mapping back to authored source for the renderer.
        let mut overlapping = None;
        if rewritten
            .range(raw.head..)
            .next()
            .is_some_and(|(&at, _)| at < statement.end)
        {
            let suffix = rewritten_suffix(text, raw.head, &rewritten);
            let mut relative = Statement {
                head: 0,
                name_end: raw.name_end - raw.head,
                end: raw.end - raw.head,
                args: raw
                    .args
                    .as_ref()
                    .map(|args| args.start - raw.head..args.end - raw.head),
                escaped: false,
            };
            relative.balance(&suffix.bytes);
            overlapping = Some((suffix, relative));
        }

        let (subject, full, initial_end, name, args) =
            if let Some((suffix, relative)) = &overlapping {
                if suffix.bytes.get(..raw.end - raw.head) != Some(&text[raw.head..raw.end]) {
                    // Insertion points can affect the bytes the original regex
                    // captured. Livewire's anchored recheck then fails.
                    continue;
                }
                (
                    suffix.bytes.as_slice(),
                    0..relative.end,
                    raw.end - raw.head,
                    &text[raw.head + 1..raw.name_end],
                    relative.args.as_ref(),
                )
            } else {
                (
                    text,
                    statement.head..statement.end,
                    raw.end,
                    &text[raw.head + 1..raw.name_end],
                    statement.args.as_ref(),
                )
            };

        // For each raw ')' extension, Livewire may delete the preceding
        // regex match and step the reverse cursor back. It tests the whole
        // spelling against the current extension segment, not its offset.
        if initial_end < full.end {
            let mut start = initial_end;
            for end in (initial_end..full.end.min(subject.len())).filter(|&at| subject[at] == b')')
            {
                if i > 0 {
                    let previous = &statements[i - 1];
                    let needle = &text[previous.head..previous.end];
                    if subject[start..=end]
                        .windows(needle.len())
                        .any(|part| part == needle)
                    {
                        i -= 1;
                    }
                }
                start = end + 1;
            }
        }

        let Some(spelling) = subject.get(full.clone()) else {
            continue;
        };
        let Some(kind) = classify(spelling, table) else {
            continue;
        };
        let end = if kind == Kind::Close {
            // PHP's rtrim excludes form feed but includes NUL.
            let trimmed = &spelling[..spelling
                .iter()
                .rposition(|&byte| !php_trim(byte))
                .map_or(0, |at| at + 1)];
            let end = full.start + trimmed.len();
            // The closer pattern refuses an existing guard immediately
            // after the match. A neighboring exit may already have lowered
            // to exactly that guard during the backwards pass.
            let after = if overlapping.is_none() {
                rewritten
                    .get(&end)
                    .map_or(&subject[end..], |edit| edit.bytes.as_ref())
            } else {
                &subject[end..]
            };
            if after.first().copied().is_some_and(word) || after.starts_with(CLOSE_GUARD) {
                continue;
            }
            end
        } else {
            full.end
        };
        let end = if let Some((suffix, _)) = &overlapping {
            let Some(end) = suffix.original_end(end) else {
                continue;
            };
            end
        } else {
            end
        };
        let (start, replace_end, bytes) = match kind {
            Kind::Open => (raw.head, raw.head, Cow::Borrowed(OPEN_GUARD)),
            Kind::Close => (end, end, Cow::Borrowed(CLOSE_GUARD)),
            Kind::Exit => {
                let args = args.map(|range| &subject[range.clone()]);
                (raw.head, end, Cow::Owned(exit_replacement(name, args)))
            }
        };
        let bytes = if start == replace_end
            && let Some(later) = rewritten.get(&start)
            && later.end == start
        {
            // At a shared boundary the earlier rewrite is to the left.
            Cow::Owned([bytes.as_ref(), later.bytes.as_ref()].concat())
        } else {
            bytes
        };
        rewritten.insert(
            start,
            Rewrite {
                end: replace_end,
                bytes,
            },
        );
        output.push(Match { index, kind, end });
    }
    output.reverse();
    output
}

fn php_trim(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0 | 11)
}

fn exit_replacement(name: &[u8], args: Option<&[u8]>) -> Vec<u8> {
    static DEPTH: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?-u:\A\s*(-?\d+)\s*\z)").ok());
    let mut bytes = Vec::new();
    let depth = args.and_then(|args| {
        let digits = DEPTH.as_ref()?.captures(args)?.get(1)?.as_bytes();
        std::str::from_utf8(digits).ok()?.parse::<i64>().ok()
    });
    if let Some(args) = args.filter(|_| depth.is_none()) {
        bytes.extend_from_slice(b"<?php if(");
        bytes.extend_from_slice(args);
        bytes.extend_from_slice(b"): ?>");
    }
    bytes.extend_from_slice(CLOSE_GUARD);
    bytes.extend_from_slice(b"<?php ");
    bytes.extend_from_slice(name);
    if let Some(depth) = depth {
        bytes.push(b' ');
        bytes.extend_from_slice(depth.max(1).to_string().as_bytes());
    }
    bytes.extend_from_slice(b"; ?>");
    if args.is_some() && depth.is_none() {
        bytes.extend_from_slice(b"<?php endif; ?>");
    }
    bytes
}

struct Suffix {
    bytes: Vec<u8>,
    origins: Vec<Option<usize>>,
}

impl Suffix {
    fn original_end(&self, end: usize) -> Option<usize> {
        self.origins
            .get(end.checked_sub(1)?)
            .copied()
            .flatten()
            .map(|at| at + 1)
    }
}

fn rewritten_suffix(text: &[u8], from: usize, edits: &BTreeMap<usize, Rewrite>) -> Suffix {
    let mut bytes = Vec::new();
    let mut origins = Vec::new();
    let mut cursor = from;
    for (&at, edit) in edits.range(from..) {
        if at < cursor {
            continue;
        }
        bytes.extend_from_slice(&text[cursor..at]);
        origins.extend((cursor..at).map(Some));
        bytes.extend_from_slice(&edit.bytes);
        origins.extend(std::iter::repeat_n(None, edit.bytes.len()));
        cursor = edit.end;
    }
    bytes.extend_from_slice(&text[cursor..]);
    origins.extend((cursor..text.len()).map(Some));
    Suffix { bytes, origins }
}
