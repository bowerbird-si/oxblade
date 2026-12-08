use std::collections::{HashMap, HashSet};

use super::{DirectiveTable, Token, TokenKind, echo_delimiters, skip_horizontal, take_while, word};
use crate::{
    ast::DirectiveName,
    compile::structural::{CloseTail, LiteralMarker, MarkerKind, closer, opens},
    span::Span,
};

#[cfg(test)]
pub(crate) mod component_fixtures;
mod keys;
mod precompiler;
mod projection;
use precompiler::{Kind, Statement};
use projection::{GeneratedTag, Projection};
pub(crate) use projection::{class_identity, component_parameter};

pub(crate) fn may_project_component_tags(source: &str) -> bool {
    source.contains('<')
        && (source
            .as_bytes()
            .windows(2)
            .any(|s| matches!(s, b"x-" | b"x:"))
            || source.contains("{{--"))
}

pub(crate) fn resolved_marker_views(
    source: &str,
    config: &crate::loader::CompileConfig,
    loader: &impl crate::loader::Loader,
) -> crate::loader::MarkerComponents {
    let Some((components, namespaces)) = config
        .structural_components()
        .filter(|_| config.component_tags_enabled() && may_project_component_tags(source))
    else {
        return Default::default();
    };
    Projection::resolve_components(source, true, components, |tag| {
        projection::marker_anonymous_view(tag, namespaces, loader)
    })
}

pub(crate) struct LoopMove {
    pub(crate) original: usize,
    pub(crate) text: usize,
    pub(crate) destination: Span,
}

pub(crate) struct StructuralEligibility {
    pub(crate) loop_hooks: Vec<bool>,
    pub(crate) loop_moves: Vec<LoopMove>,
    pub(crate) recipes: HashMap<u32, Vec<crate::compile::structural::KeyRecipe>>,
    pub(crate) directives: Vec<bool>,
    pub(crate) prefixes: Vec<bool>,
    pub(crate) suffixes: Vec<bool>,
    pub(crate) close_tails: Vec<(Span, CloseTail)>,
    pub(crate) literal_markers: Vec<(u32, LiteralMarker)>,
    pub(crate) removals: Vec<Span>,
}

/// Project native precompiler matches onto the stock AST. Unlike the native
/// Blade compiler, instrumentation must not change executable occurrences.
pub(crate) fn structural_eligibility(
    source: &str,
    tokens: &[Token],
    table: &DirectiveTable,
    echo: Option<&crate::parser::EchoMemo>,
) -> StructuralEligibility {
    let mut result = StructuralEligibility {
        loop_hooks: vec![false; tokens.len()],
        loop_moves: Vec::new(),
        recipes: HashMap::new(),
        directives: vec![false; tokens.len()],
        prefixes: vec![false; tokens.len()],
        suffixes: vec![false; tokens.len()],
        close_tails: Vec::new(),
        literal_markers: Vec::new(),
        removals: Vec::new(),
    };
    let preserved_slot_tokens = table
        .compile_config
        .has_preserve_slots()
        .then(|| preserved_slot_end_tokens(source, tokens, &table.compile_config));
    let mut preserved_cursor = 0;
    let mut first = 0;
    for end in 1..=tokens.len() {
        if tokens
            .get(end)
            .is_none_or(|next| next.span.start != tokens[end - 1].span.end)
        {
            // Generated chunks were lexed independently.
            let is_final_segment = tokens[end..]
                .iter()
                .all(|token| matches!(token.kind, TokenKind::Comment));
            let origin = tokens[first].span.start as usize;
            let mut segment_preserved = HashSet::new();
            if let Some(indices) = &preserved_slot_tokens {
                while let Some(&index) = indices.get(preserved_cursor) {
                    if index >= end {
                        break;
                    }
                    segment_preserved
                        .insert((tokens[index].span.start as usize).saturating_sub(origin));
                    preserved_cursor += 1;
                }
            }
            project_segment(
                source,
                &tokens[first..end],
                table,
                first,
                echo,
                is_final_segment,
                (!segment_preserved.is_empty()).then_some(&segment_preserved),
                &mut result,
            );
            first = end;
        }
    }
    result
}

fn preserved_slot_end_tokens(
    source: &str,
    tokens: &[Token],
    config: &crate::loader::CompileConfig,
) -> Vec<usize> {
    #[derive(Clone, PartialEq, Eq, Hash)]
    enum CloseKey {
        Tag(String),
        NamespaceTag(String),
    }

    let mut preserved = Vec::new();
    let mut stack: Vec<(CloseKey, bool)> = Vec::new();
    let mut counts: HashMap<CloseKey, usize> = HashMap::new();
    for (index, token) in tokens.iter().enumerate() {
        let TokenKind::Tag(tag) = &token.kind else {
            continue;
        };
        if tag.is_slot() {
            if tag.closing && stack.last().is_some_and(|(_, keep)| *keep) {
                preserved.push(index);
            }
            continue;
        }
        let key = tag.source_namespace_name(source, token.span).map_or_else(
            || CloseKey::Tag(tag.name.clone()),
            |name| CloseKey::NamespaceTag(name.into_owned()),
        );
        if !tag.closing && !tag.self_closing {
            *counts.entry(key.clone()).or_insert(0) += 1;
            stack.push((key, config.preserves_slots(&tag.name)));
        } else if tag.closing && counts.get(&key).copied().unwrap_or(0) > 0 {
            while let Some((popped, _)) = stack.pop() {
                if let Some(count) = counts.get_mut(&popped) {
                    *count -= 1;
                    if *count == 0 {
                        counts.remove(&popped);
                    }
                }
                if popped == key {
                    break;
                }
            }
        }
    }
    preserved
}

#[allow(clippy::too_many_arguments)]
fn project_segment(
    source: &str,
    tokens: &[Token],
    table: &DirectiveTable,
    base: usize,
    echo: Option<&crate::parser::EchoMemo>,
    is_final_segment: bool,
    preserved_slot_ends: Option<&HashSet<usize>>,
    result: &mut StructuralEligibility,
) {
    let origin = tokens[0].span.start as usize;
    let segment_end = tokens[tokens.len() - 1].span.end as usize;
    let projection = Projection::new_with_config(
        &source.as_bytes()[origin..segment_end],
        true,
        table.compile_config.component_tags_enabled(),
        table
            .compile_config
            .structural_components()
            .map(|(components, _)| components),
        preserved_slot_ends,
    );
    let text = projection.text.as_ref();
    let offsets: Vec<_> = tokens
        .iter()
        .map(|token| projection.offset(token.span.start as usize - origin))
        .collect();
    let source_byte = |at| {
        let start = (origin + projection.original_byte(at)?) as u32;
        Some(Span::new(tokens[0].span.file, start, start + 1))
    };
    let statements = precompiler::discover(text);
    let mut tag_text = text.to_vec();
    for token in tokens {
        if let TokenKind::Echo(_, body) | TokenKind::Directive(_, Some(body)) = token.kind
            && let Some(expression) = tag_text.get_mut(
                projection.offset(body.start as usize - origin)
                    ..projection.offset(body.end as usize - origin),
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
            if source_byte(at).is_some_and(|byte| byte.start == tokens[next].span.start)
                && text.get(at.wrapping_sub(1)).copied().is_some_and(word)
                && let TokenKind::Directive(name, args) = &tokens[next].kind
                && let Some(kind) = ast_kind(name, args.is_some())
            {
                let end = offsets.get(next + 1).copied().unwrap_or(text.len());
                let end = if kind == Kind::Open && args.is_none() {
                    skip_horizontal(text, end)
                } else {
                    end
                };
                if let Some(spelling) = text.get(at..end) {
                    *pending.entry((spelling, kind)).or_default() += 1;
                }
            }
            next += 1;
        }
        let authored = source_byte(statement.head).is_some();
        let literal_argument = authored
            && !statement.escaped
            && statement.args.is_some()
            && tokens[token].kind == TokenKind::Text
            && std::str::from_utf8(&text[statement.head + 1..statement.name_end])
                .is_ok_and(|name| table.resolve(name).is_none());
        in_literal_argument.push(statement.head < literal_argument_end);
        if literal_argument
            || (authored
                && !statement.escaped
                && !pending.is_empty()
                && tokens[token].kind == TokenKind::Text)
        {
            statement.balance(text);
        }
        if literal_argument {
            literal_argument_end = literal_argument_end.max(statement.end.min(text.len()));
        }
        let mut moved = false;
        if authored
            && !statement.escaped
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
    if let Some(config) = table.compile_config.keys() {
        let edits = precompiler::edits_with_mode(text, &statements, &sites, table, true);
        keys::project(
            &projection,
            origin,
            tokens,
            &offsets,
            base,
            &edits,
            config,
            echo,
            result,
        );
    }
    if table.compile_config.markers().is_none() {
        return;
    }
    let edits = precompiler::edits(text, &statements, &sites, table);
    let mut last_close = None;
    for edit in edits.sites() {
        let kind = edit.kind;
        let end = edit.matched.end;
        let close_tail = if kind == Kind::Close && edit.close_tag_after {
            // A region body has an explicit rendering boundary of its own.
            // At either boundary a consumed CR can still take a caller LF.
            let (tail, next) = if text.get(end) == Some(&b'\r') {
                (CloseTail::Lf, end + 1)
            } else {
                (CloseTail::Newline, end)
            };
            ((next == text.len() && is_final_segment && segment_end == source.len())
                || source_byte(next).is_some_and(|byte| {
                    let token = &tokens[token_at(&offsets, next)];
                    byte.start == token.span.start
                        && matches!(
                            token.kind,
                            TokenKind::Directive(DirectiveName::RegionClose(_), _)
                        )
                }))
            .then_some(tail)
        } else {
            None
        };
        let statement = &statements[edit.index];
        let head = edit.matched.start;
        let Some(from) = source_byte(head) else {
            if kind == Kind::Open
                && let Some((
                    at,
                    generated @ (GeneratedTag::ComponentOpen | GeneratedTag::SlotOpen),
                )) = projection.generated_tag(head)
                && let Ok(token) =
                    tokens.binary_search_by_key(&(origin + at), |token| token.span.start as usize)
                && let TokenKind::Tag(tag) = &tokens[token].kind
                && !tag.closing
                && tag.is_slot() == (generated == GeneratedTag::SlotOpen)
            {
                result.prefixes[base + token] = true;
            }
            // A close inserted after a generated opening executes inside its
            // component/slot capture. The generated end has no arguments
            // that can trigger a morph write.
            continue;
        };
        let token = token_at(&offsets, head);
        if from.start == tokens[token].span.start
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
                if let Some(tail) = close_tail {
                    result.close_tails.push((tokens[token].span, tail));
                }
                if edit.close_tag_after && !tokens[token].consumes_newline {
                    let len = super::newline_len(&text[end..]);
                    result
                        .removals
                        .extend((end..end + len).filter_map(source_byte));
                }
            }
            continue;
        }

        let marker_kind = match kind {
            Kind::Open => MarkerKind::Open,
            Kind::Close => MarkerKind::Close,
            Kind::Empty | Kind::Exit => continue, // An exit is only replayed on an executable AST exit.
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

        let Some(to) = source_byte(end - 1) else {
            continue;
        };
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
                close_tail,
            },
        ));
        if kind == Kind::Close && edit.close_tag_after {
            last_close = Some(end);
            let len = super::newline_len(&text[end..]);
            result
                .removals
                .extend((end..end + len).filter_map(source_byte));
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
    offsets
        .partition_point(|&offset| offset <= at)
        .saturating_sub(1)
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

#[test]
fn projects_comments_without_touching_protected_blocks() {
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
            Projection::new(source.as_bytes(), true, true, None)
                .text
                .as_ref(),
            expected.as_bytes(),
            "{source}"
        );
    }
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
    let targets = crate::loader::MarkerComponents::from([(
        "wp66-class".to_owned(),
        crate::loader::MarkerComponent::Class {
            name: class_identity("wp66-class"),
            parameters: ["title".to_owned(), "fooBar".to_owned()].into(),
        },
    )]);
    let mut loader = component_fixtures::ComponentFixtures::new();
    loader.memory.insert("components.ab", "");
    loader.memory.insert("components.card", "");
    loader.memory.insert("components.wp66-panel", "");
    let namespaces = component_fixtures::ComponentFixtures::namespaces();
    let mut input_exclusions = 0;
    let mut total = 0;
    let mut differences = 0;
    let mut input_rows = 0;
    let mut input_differences = 0;
    let mut native_precompiler_errors = 0;
    for line in BufReader::new(File::open(path)?).lines() {
        let row: serde_json::Value = serde_json::from_str(&line?)?;
        let source = row["prepared"].as_str().ok_or("prepared source")?;
        let authored = row["authored"].as_str().ok_or("authored source")?;
        let project = |input: &str, rust_code| {
            let mut effective_targets = targets.clone();
            if may_project_component_tags(input) {
                effective_targets.extend(Projection::resolve_components(
                    input,
                    rust_code,
                    &targets,
                    |tag| projection::marker_anonymous_view(tag, &namespaces, &loader),
                ));
            }
            Projection::new(input.as_bytes(), rust_code, true, Some(&effective_targets))
                .text
                .into_owned()
        };
        let projected = project(authored, false);
        if let Some(rule) = row["input_deviation"].as_str() {
            assert_eq!(rule, "php-halt-compiler-inline-html");
            const INPUT: &str = r#"<main>@if(true) A @endif|<x-ab title="<?php __halt_compiler();it's data" /></main>"#;
            assert_eq!(authored, INPUT);
            let blade = r"__halt_compiler();it\'s data";
            let oxblade = "__halt_compiler();it's data";
            assert_eq!(source.matches(blade).count(), 2);
            assert_eq!(
                String::from_utf8_lossy(&projected),
                source.replace(blade, oxblade)
            );
            input_exclusions += 1;
        } else {
            assert!(row["input_deviation"].is_null());
            input_rows += 1;
        }
        if row["input_deviation"].is_null() && projected != source.as_bytes() {
            input_differences += 1;
            if input_differences <= 20 {
                let at = projected
                    .iter()
                    .zip(source.bytes())
                    .position(|(a, b)| *a != b)
                    .unwrap_or_else(|| projected.len().min(source.len()));
                let snippet = |text: &[u8]| {
                    String::from_utf8_lossy(
                        &text[at.saturating_sub(60)..text.len().min(at.saturating_add(100))],
                    )
                    .into_owned()
                };
                println!(
                    "INPUT row {input_rows}, byte {at}: Blade {:?}, Oxblade {:?}",
                    snippet(source.as_bytes()),
                    snippet(&projected)
                );
            }
        }
        if let Some(rust) = row["rust_equivalent"].as_str() {
            assert_eq!(project(rust, true), source.as_bytes(), "{rust:?}");
        }
        if row["native_precompiler_error"].is_string() {
            native_precompiler_errors += 1;
            continue;
        }
        let Some(expected) = row["edits"].as_array() else {
            continue;
        };
        let text = projected.as_slice();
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
                    Kind::Empty => unreachable!("bare empty only has key hooks"),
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
    assert!(input_rows > 0);
    println!(
        "precompiler_input_rows={input_rows} differences={input_differences} named_input_exclusions={input_exclusions}"
    );
    println!(
        "edit_ledger_rows={total} differences={differences} native_precompiler_errors={native_precompiler_errors}"
    );
    assert_eq!(input_differences, 0);
    assert_eq!(differences, 0);
    Ok(())
}
