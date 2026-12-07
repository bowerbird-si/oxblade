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

/// A splice in application order. The match and splice have authored
/// anchors, but the input/output ranges belong to the subject immediately
/// before/after this edit. In an overlap they need not have the same end.
#[derive(Debug)]
pub(super) struct Edit {
    pub(super) index: usize,
    pub(super) kind: Kind,
    pub(super) matched: Range<usize>,
    pub(super) source: Range<usize>,
    pub(super) input: Range<usize>,
    pub(super) output: Range<usize>,
    pub(super) bytes: Cow<'static, [u8]>,
    pub(super) close_tag_after: bool,
}

#[derive(Default)]
pub(super) struct EditList {
    pub(super) applied: Vec<Edit>,
    // Indices of writes still present in the rewritten stream.
    surviving: Vec<usize>,
}

impl EditList {
    pub(super) fn sites(&self) -> impl Iterator<Item = &Edit> {
        self.surviving.iter().map(|&index| &self.applied[index])
    }
}

struct Rewrite {
    end: usize,
    bytes: Vec<u8>,
    writes: Vec<(usize, usize)>,
}

/// Livewire visits the initial preg_match_all offsets in reverse. Never run
/// the regex again over earlier matches or over Blade echo sub-tokens.
pub(super) fn edits(
    text: &[u8],
    statements: &[Statement],
    outside: &[bool],
    table: &DirectiveTable,
) -> EditList {
    let mut rewritten = BTreeMap::<usize, Rewrite>::new();
    let mut output = EditList::default();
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
        // Earlier positions are unchanged during the backwards pass. Build
        // a view of the mutated suffix only if this match can reach a splice.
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

        let (subject, full, initial_end, args) = if let Some((suffix, relative)) = &overlapping {
            if suffix.bytes.get(..raw.end - raw.head) != Some(&text[raw.head..raw.end]) {
                // Insertion points can affect the bytes the original regex
                // captured. Livewire's anchored recheck then fails.
                continue;
            }
            (
                suffix.bytes.as_slice(),
                0..relative.end,
                raw.end - raw.head,
                relative.args.as_ref(),
            )
        } else {
            (
                text,
                statement.head..statement.end,
                raw.end,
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
            let size = spelling
                .iter()
                .rposition(|&byte| !php_trim(byte))
                .map_or(0, |at| at + 1);
            let end = full.start + size;
            let after = if overlapping.is_none() {
                rewritten
                    .get(&end)
                    .map_or(&subject[end..], |edit| edit.bytes.as_slice())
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
        let anchor = overlapping.as_ref().map_or_else(
            || Boundary::authored(end),
            |(suffix, _)| suffix.boundaries[end],
        );
        let absolute_end = end + overlapping.as_ref().map_or(0, |_| raw.head);
        let (source, input, bytes) = match kind {
            Kind::Open => (
                raw.head..raw.head,
                raw.head..raw.head,
                Cow::Borrowed(OPEN_GUARD),
            ),
            Kind::Close => (
                anchor.at..anchor.at,
                absolute_end..absolute_end,
                Cow::Borrowed(CLOSE_GUARD),
            ),
            Kind::Exit => {
                let name = &text[raw.head + 1..raw.name_end];
                let args = args.map(|range| &subject[range.clone()]);
                (
                    raw.head..anchor.at,
                    raw.head..absolute_end,
                    Cow::Owned(exit_replacement(name, args)),
                )
            }
        };
        let edit = Edit {
            index,
            kind,
            matched: raw.head..anchor.at,
            output: input.start..input.start + bytes.len(),
            input,
            source,
            close_tag_after: bytes.ends_with(b"?>"),
            bytes,
        };
        apply(&mut rewritten, &edit, anchor, output.applied.len());
        output.applied.push(edit);
    }
    output.surviving = rewritten
        .into_values()
        .flat_map(|rewrite| rewrite.writes.into_iter().map(|(_, index)| index))
        .collect();
    output
}

// Sparse mutable subject. Two nested matches can share an authored anchor
// but have different boundaries inside the generated bytes there.
fn apply(rewritten: &mut BTreeMap<usize, Rewrite>, edit: &Edit, anchor: Boundary, index: usize) {
    debug_assert_eq!(edit.input.start, edit.output.start);
    debug_assert_eq!(edit.output.len(), edit.bytes.len());
    let start = edit.source.start;
    if edit.kind == Kind::Exit {
        let trailing = anchor.rewrite.and_then(|(key, offset)| {
            rewritten.remove(&key).map(|mut other| {
                other.bytes.drain(..offset);
                other.writes.retain_mut(|(at, _)| {
                    if *at < offset {
                        return false;
                    }
                    *at = (*at - offset) + edit.output.len();
                    true
                });
                other
            })
        });
        let keys: Vec<_> = rewritten
            .range(start..edit.source.end)
            .map(|(&at, _)| at)
            .collect();
        for key in keys {
            rewritten.remove(&key);
        }
        let mut bytes = edit.bytes.to_vec();
        let mut writes = vec![(0, index)];
        let mut end = edit.source.end;
        if let Some(trailing) = trailing {
            end = trailing.end;
            bytes.extend(trailing.bytes);
            writes.extend(trailing.writes);
        }
        rewritten.insert(start, Rewrite { end, bytes, writes });
    } else {
        let (at, offset) = if edit.kind == Kind::Close {
            anchor.rewrite.unwrap_or((start, 0))
        } else {
            (start, 0)
        };
        let rewrite = rewritten.entry(at).or_insert_with(|| Rewrite {
            end: at,
            bytes: Vec::new(),
            writes: Vec::new(),
        });
        rewrite
            .bytes
            .splice(offset..offset, edit.bytes.iter().copied());
        let next = rewrite.writes.partition_point(|&(at, _)| at < offset);
        for (at, _) in &mut rewrite.writes[next..] {
            *at += edit.output.len();
        }
        rewrite.writes.insert(next, (offset, index));
    }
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

#[derive(Clone, Copy)]
struct Boundary {
    at: usize,
    rewrite: Option<(usize, usize)>,
}

impl Boundary {
    fn authored(at: usize) -> Self {
        Self { at, rewrite: None }
    }
}

struct Suffix {
    bytes: Vec<u8>,
    boundaries: Vec<Boundary>,
}

fn rewritten_suffix(text: &[u8], from: usize, edits: &BTreeMap<usize, Rewrite>) -> Suffix {
    let mut bytes = Vec::new();
    let mut boundaries = vec![Boundary::authored(from)];
    let mut cursor = from;
    for (&at, edit) in edits.range(from..) {
        bytes.extend_from_slice(&text[cursor..at]);
        boundaries.extend((cursor + 1..=at).map(Boundary::authored));
        bytes.extend_from_slice(&edit.bytes);
        boundaries.extend((1..=edit.bytes.len()).map(|offset| Boundary {
            at: if offset == edit.bytes.len() {
                edit.end
            } else {
                at
            },
            rewrite: Some((at, offset)),
        }));
        cursor = edit.end;
    }
    bytes.extend_from_slice(&text[cursor..]);
    boundaries.extend((cursor + 1..=text.len()).map(Boundary::authored));
    Suffix { bytes, boundaries }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_suffixes_record_the_mutated_subject_boundary() {
        let text = b"@unknown(')@endif')|";
        let statements = discover(text);
        let edits = edits(text, &statements, &[true, true], &DirectiveTable::new());
        let [inner, outer] = edits.applied.as_slice() else {
            panic!("expected both the inner and outer suffix")
        };

        assert_eq!(inner.matched, 11..17);
        assert_eq!(inner.source, 17..17);
        assert_eq!(inner.output, 17..17 + CLOSE_GUARD.len());
        assert_eq!(outer.matched, 0..19);
        assert_eq!(outer.source, 19..19);
        let outer_at = 19 + CLOSE_GUARD.len();
        assert_eq!(outer.input, outer_at..outer_at);
        assert_eq!(outer.output, outer_at..outer_at + CLOSE_GUARD.len());
        assert!(edits.sites().all(|edit| edit.close_tag_after));
    }
}
