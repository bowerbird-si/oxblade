use std::{borrow::Cow, collections::HashMap, io::Write as _};

use super::{
    DirectiveTable, Token, TokenKind, echo_delimiters, find_ascii, skip_horizontal, take_while,
    word,
};
use crate::{
    ast::DirectiveName,
    compile::structural::{LiteralMarker, MarkerKind, closer, opens},
    span::Span,
};

mod precompiler;
use precompiler::{Kind, Statement};

pub(crate) struct StructuralEligibility {
    pub(crate) directives: Vec<bool>,
    pub(crate) prefixes: Vec<bool>,
    pub(crate) suffixes: Vec<bool>,
    pub(crate) literal_markers: Vec<(u32, LiteralMarker)>,
    pub(crate) removals: Vec<Span>,
}

/// Project native precompiler matches onto the stock AST. Unlike the native
/// Blade compiler, instrumentation must not change executable occurrences.
pub(crate) fn structural_eligibility(
    source: &str,
    tokens: &[Token],
    table: &DirectiveTable,
) -> StructuralEligibility {
    let mut result = StructuralEligibility {
        directives: vec![false; tokens.len()],
        prefixes: vec![false; tokens.len()],
        suffixes: vec![false; tokens.len()],
        literal_markers: Vec::new(),
        removals: Vec::new(),
    };
    let mut first = 0;
    for end in 1..=tokens.len() {
        if tokens
            .get(end)
            .is_none_or(|next| next.span.start != tokens[end - 1].span.end)
        {
            // Generated chunks were lexed independently.
            project_segment(source, &tokens[first..end], table, first, &mut result);
            first = end;
        }
    }
    result
}

// A deletion has one boundary in the projected text and two in the input.
struct RemovedComment {
    start: usize,
    end: usize,
    removed_through_end: usize,
}

struct CommentProjection(Vec<RemovedComment>);

impl CommentProjection {
    fn strip(text: &mut Vec<u8>) -> Self {
        let mut comments = Vec::new();
        let mut read = 0;
        let mut write = 0;
        while let Some(start) = find_ascii(text, read, b"{{--", false)
            && let Some(close) = find_ascii(text, start + 4, b"--}}", false)
        {
            text.copy_within(read..start, write);
            write += start - read;
            read = close + 4;
            comments.push(RemovedComment {
                start,
                end: read,
                removed_through_end: read - write,
            });
        }
        if read != 0 {
            text.copy_within(read.., write);
            text.truncate(write + text.len() - read);
        }
        Self(comments)
    }

    fn offset(&self, original: usize) -> usize {
        let count = self.0.partition_point(|comment| comment.start <= original);
        count.checked_sub(1).map_or(original, |last| {
            let comment = &self.0[last];
            original.max(comment.end) - comment.removed_through_end
        })
    }

    fn original_byte(&self, projected: usize) -> usize {
        let count = self
            .0
            .partition_point(|comment| comment.end - comment.removed_through_end <= projected);
        projected
            + count
                .checked_sub(1)
                .map_or(0, |last| self.0[last].removed_through_end)
    }
}

fn project_text(source: &str, tokens: &[Token]) -> (Vec<u8>, Vec<usize>) {
    let mut text = Vec::new();
    let mut offsets = Vec::with_capacity(tokens.len());
    // Blade stores verbatim blocks first, then PHP blocks, before
    // removing comments. Keep their placeholder spellings: a space would
    // let the statement regex consume arguments on the far side of a block.
    let mut verbatim = 0;
    let mut php = tokens
        .iter()
        .filter(|token| matches!(token.kind, TokenKind::Verbatim(_)))
        .count();
    for token in tokens {
        offsets.push(text.len());
        let Some(bytes) = token.span.slice(source).map(str::as_bytes) else {
            continue;
        };
        let index = match &token.kind {
            TokenKind::Verbatim(body) => {
                if let Some(body) = body.slice(source) {
                    let body = body.as_bytes();
                    text.extend_from_slice(
                        &body[..take_while(body, 0, |byte| {
                            byte.is_ascii_whitespace() || byte == 11
                        })],
                    );
                }
                let index = verbatim;
                verbatim += 1;
                index
            }
            TokenKind::Php(_) | TokenKind::Code(_) => {
                let index = php;
                php += 1;
                index
            }
            _ => {
                // Echo delimiters stay visible to the precompiler.
                text.extend_from_slice(bytes);
                continue;
            }
        };
        let _ = write!(text, "@__raw_block_{index}__@");
    }
    (text, offsets)
}

fn project_segment(
    source: &str,
    tokens: &[Token],
    table: &DirectiveTable,
    base: usize,
    result: &mut StructuralEligibility,
) {
    let (mut text, original_offsets) = project_text(source, tokens);
    // Blade removes comments from the raw-block projection before calling
    // precompilers. A directive or echo can have swallowed a Comment token,
    // so work on the whole segment, retaining the authored byte coordinates.
    let comments = CommentProjection::strip(&mut text);
    let offsets = if comments.0.is_empty() {
        Cow::Borrowed(original_offsets.as_slice())
    } else {
        Cow::Owned(
            original_offsets
                .iter()
                .map(|&at| comments.offset(at))
                .collect(),
        )
    };
    let source_byte = |at| {
        let token = token_at(&offsets, at);
        source_byte(
            &tokens[token],
            comments.original_byte(at) - original_offsets[token],
        )
    };
    let statements = precompiler::discover(&text);
    if statements.is_empty() {
        return;
    }
    let mut tag_text = text.clone();
    for (token, &start) in tokens.iter().zip(&original_offsets) {
        if let TokenKind::Echo(_, body) | TokenKind::Directive(_, Some(body)) = token.kind
            && let Some(expression) = tag_text.get_mut(
                comments.offset(start + (body.start - token.span.start) as usize)
                    ..comments.offset(start + (body.end - token.span.start) as usize),
            )
        {
            mask_rust_comparisons(expression);
        }
    }

    let mut pending = HashMap::<(&[u8], Kind), usize>::new();
    let mut next = 0;
    let mut relocated = Vec::with_capacity(statements.len());
    let mut in_literal_argument = Vec::with_capacity(statements.len());
    let mut literal_argument_end = 0;
    for raw in &statements {
        let mut statement = raw.clone();
        // Blade's replacement cursor can use an earlier spelling which was
        // not picked up by \B. Record that relationship for AST projection,
        // not for precompiler discovery, whose positions never relocate.
        let token = token_at(&offsets, statement.head);
        while next <= token {
            let at = offsets[next];
            if text.get(at.wrapping_sub(1)).copied().is_some_and(word)
                && let TokenKind::Directive(name, args) = &tokens[next].kind
                && let Some(kind) = ast_kind(name, args.is_some())
            {
                let end = offsets.get(next + 1).copied().unwrap_or(text.len());
                let end = if kind == Kind::Open && args.is_none() {
                    skip_horizontal(&text, end)
                } else {
                    end
                };
                if let Some(spelling) = text.get(at..end) {
                    *pending.entry((spelling, kind)).or_default() += 1;
                }
            }
            next += 1;
        }
        let literal_argument = !statement.escaped
            && statement.args.is_some()
            && tokens[token].kind == TokenKind::Text
            && std::str::from_utf8(&text[statement.head + 1..statement.name_end])
                .is_ok_and(|name| table.resolve(name).is_none());
        in_literal_argument.push(statement.head < literal_argument_end);
        if literal_argument
            || (!statement.escaped && !pending.is_empty() && tokens[token].kind == TokenKind::Text)
        {
            statement.balance(&text);
        }
        if literal_argument {
            literal_argument_end = literal_argument_end.max(statement.end.min(text.len()));
        }
        let mut moved = false;
        if !statement.escaped
            && !pending.is_empty()
            && tokens[token].kind == TokenKind::Text
            && let Some(spelling) = text.get(statement.head..statement.end)
            && let Some(kind) = precompiler::classify(spelling, table)
        {
            let spelling = if kind == Kind::Close {
                spelling.trim_ascii_end()
            } else {
                spelling
            };
            if let Some(count) = pending.get_mut(&(spelling, kind)).filter(|n| **n > 0) {
                *count -= 1;
                moved = true;
                if let Some(body) = &statement.args {
                    mask_rust_comparisons(&mut tag_text[body.clone()]);
                }
            }
        }
        relocated.push(moved);
    }

    let sites = statement_sites(&tag_text, &statements);
    let edits = precompiler::edits(&text, &statements, &sites, table);
    let mut last_close = None;
    for edit in edits.sites() {
        let kind = edit.kind;
        let end = edit.matched.end;
        let statement = &statements[edit.index];
        let head = edit.matched.start;
        let token = token_at(&offsets, head);
        if head == offsets[token]
            && let TokenKind::Directive(name, args) = &tokens[token].kind
        {
            // Livewire searches the entire statement. An argument can
            // trigger a write before or after even a non-structural directive.
            let canonical = ast_kind(name, args.is_some());
            result.directives[base + token] = canonical == Some(kind);
            result.prefixes[base + token] = kind == Kind::Open && canonical != Some(kind);
            if kind == Kind::Close {
                result.suffixes[base + token] = true;
                last_close = Some(end);
                if edit.close_tag_after && !tokens[token].consumes_newline {
                    let len = super::newline_len(&text[end..]);
                    result.removals.extend((end..end + len).map(source_byte));
                }
            }
            continue;
        }

        let marker_kind = match kind {
            Kind::Open => MarkerKind::Open,
            Kind::Close => MarkerKind::Close,
            Kind::Exit => continue, // An exit is only replayed on an executable AST exit.
        };
        let name = std::str::from_utf8(&text[head + 1..statement.name_end]).ok();
        let unknown = name.is_some_and(|name| table.resolve(name).is_none());
        let adjacent_escape = kind == Kind::Close
            && last_close == head.checked_sub(1)
            && text.get(head.wrapping_sub(1)) == Some(&b'@');
        let literal = tokens[token].kind == TokenKind::Text
            && (relocated[edit.index] || unknown || in_literal_argument[edit.index]);
        if !literal
            && !(adjacent_escape
                && matches!(
                    tokens[token].kind,
                    TokenKind::Text | TokenKind::Escaped { .. }
                ))
        {
            continue;
        }

        let from = source_byte(head);
        let to = source_byte(end - 1);
        let span = Span::new(from.file, from.start, to.end);
        let at = if kind == Kind::Open && !relocated[edit.index] {
            span.start
        } else {
            span.end
        };
        result.literal_markers.push((
            at,
            LiteralMarker {
                span,
                kind: marker_kind,
            },
        ));
        if kind == Kind::Close && edit.close_tag_after {
            last_close = Some(end);
            let len = super::newline_len(&text[end..]);
            result.removals.extend((end..end + len).map(source_byte));
        }
    }
}

fn ast_kind(name: &DirectiveName, has_args: bool) -> Option<Kind> {
    if opens(name, has_args) {
        Some(Kind::Open)
    } else if closer(name) {
        Some(Kind::Close)
    } else if matches!(name, DirectiveName::Break | DirectiveName::Continue) {
        Some(Kind::Exit)
    } else {
        None
    }
}

fn token_at(offsets: &[usize], at: usize) -> usize {
    offsets.partition_point(|&offset| offset <= at) - 1
}

fn source_byte(token: &Token, relative: usize) -> Span {
    let source = match token.kind {
        // Only the leading verbatim whitespace survives into the projected
        // stream. Its bytes start in the block body, not at the directive.
        TokenKind::Verbatim(body) => body,
        _ => token.span,
    };
    let at = source.start + relative as u32;
    Span::new(source.file, at, at + 1)
}

fn statement_sites(text: &[u8], statements: &[Statement]) -> Vec<precompiler::Site> {
    let ignored = ignored_ranges(text);
    let mut ranges = ignored.iter().peekable();
    let mut tag = TagInterior::default();
    let mut cursor = 0;
    statements
        .iter()
        .map(|statement| {
            while ranges.peek().is_some_and(|(_, end)| *end <= statement.head) {
                ranges.next();
            }
            for at in cursor..statement.head {
                tag.scan(text, at);
            }
            cursor = statement.head;
            if ranges
                .peek()
                .is_some_and(|(start, _)| *start <= statement.head)
            {
                precompiler::Site::Ignored
            } else if tag.open {
                precompiler::Site::Attribute
            } else {
                precompiler::Site::Outside
            }
        })
        .collect()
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

#[cfg(test)]
fn projected_template(source: &str, table: &DirectiveTable) -> Vec<u8> {
    let lexed = super::lex(crate::span::FileId(0), source, table, super::Mode::Template);
    let (mut text, _) = project_text(source, &lexed.tokens);
    CommentProjection::strip(&mut text);
    text
}

#[test]
fn projects_comments_without_touching_protected_blocks() {
    let table = DirectiveTable::new();
    for (source, expected) in [
        ("@json{{-- T --}}('x')", "@json('x')"),
        ("@yield('x', {{-- T --}}'y')", "@yield('x', 'y')"),
        ("@php{{-- T --}}('x')", "@php('x')"),
        ("@php /* {{-- T --}} */ @endphp", "@__raw_block_0__@"),
        ("{!! 'a{{-- T --}}b' !!}", "{!! 'ab' !!}"),
        ("{{-- T --}}{{-- T --}}X", "X"),
        ("{{-- T --}}{{-- open", "{{-- open"),
    ] {
        assert_eq!(
            projected_template(source, &table),
            expected.as_bytes(),
            "{source}"
        );
    }
}

#[test]
fn projected_comment_offsets_preserve_both_sides_of_adjacent_deletions() {
    let source = b"x{{-- first --}}{{-- second --}}y";
    let mut text = source.to_vec();
    let comments = CommentProjection::strip(&mut text);
    assert_eq!(text, b"xy");
    assert_eq!(comments.offset(1), 1);
    assert_eq!(comments.offset(source.len() - 1), 1);
    assert_eq!(comments.original_byte(0), 0);
    assert_eq!(comments.original_byte(1), source.len() - 1);
}

#[cfg(test)]
#[test]
#[ignore = "requires a site batch recorded from Livewire 4.4.11"]
fn native_precompiler_sites_batch() -> Result<(), Box<dyn std::error::Error>> {
    use std::{
        env,
        fs::File,
        io::{BufRead, BufReader},
    };

    let path = env::var("OXBLADE_NATIVE_MARKER_SITES")?;
    let mut table = DirectiveTable::new();
    table.register_condition("disk");
    let mut total = 0;
    let mut differences = 0;
    let mut native_precompiler_errors = 0;
    for line in BufReader::new(File::open(path)?).lines() {
        let row: serde_json::Value = serde_json::from_str(&line?)?;
        if row["native_precompiler_error"].is_string() {
            native_precompiler_errors += 1;
            continue;
        }
        let source = row[0].as_str().ok_or("prepared source")?;
        let expected = row[1].as_array().ok_or("edit ledger")?;
        if let Some(authored) = row[2].as_str() {
            assert_eq!(
                projected_template(authored, &table),
                source.as_bytes(),
                "{authored:?}"
            );
        }
        let text = source.as_bytes();
        let statements = precompiler::discover(text);
        let sites = statement_sites(text, &statements);
        let edits = precompiler::edits(text, &statements, &sites, &table);
        let actual: Vec<_> = edits
            .applied
            .iter()
            .map(|edit| {
                let name = match edit.kind {
                    Kind::Open => "open",
                    Kind::Close => "close",
                    Kind::Exit => "exit",
                };
                let pair = |range: &std::ops::Range<usize>| [range.start, range.end];
                serde_json::json!({
                    "match_source": pair(&edit.matched),
                    "source": pair(&edit.source),
                    "input": pair(&edit.input),
                    "output": pair(&edit.output),
                    "kind": name,
                    "bytes": String::from_utf8_lossy(&edit.bytes),
                    "close_tag_after": edit.close_tag_after,
                })
            })
            .collect();
        if &actual != expected {
            differences += 1;
            if differences <= 20 {
                println!("{source:?}: expected {expected:?}, found {actual:?}");
            }
        }
        total += 1;
    }
    assert!(total > 0);
    println!(
        "edit_ledger_rows={total} differences={differences} native_precompiler_errors={native_precompiler_errors}"
    );
    assert_eq!(differences, 0);
    Ok(())
}
