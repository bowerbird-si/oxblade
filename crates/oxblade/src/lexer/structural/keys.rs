//! Livewire 4.4.11 (MIT): SupportCompiledWireKeys discovery and AST projection.
use std::{collections::HashMap, sync::LazyLock};

use regex::bytes::Regex;

use super::{
    LoopMove, StructuralEligibility,
    precompiler::{EditList, Kind},
    projection::Projection,
    token_at,
};
use crate::{
    ast::{AttributePart, DirectiveName as D},
    compile::structural::KeyRecipe,
    extend::{AttributeQuote, KeyConfig},
    lexer::{Token, TokenKind},
    span::Span,
};

fn loop_kind(token: &TokenKind) -> Option<Kind> {
    match token {
        TokenKind::Directive(D::Foreach | D::Forelse | D::For | D::While, _) => Some(Kind::Open),
        TokenKind::Directive(D::Endforeach | D::Endfor | D::Endwhile, _) => Some(Kind::Close),
        TokenKind::Directive(D::Empty, None) => Some(Kind::Empty),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn project(
    input: &Projection<'_>,
    origin: usize,
    tokens: &[Token],
    offsets: &[usize],
    base: usize,
    edits: &EditList,
    config: &KeyConfig,
    echo: Option<&crate::parser::EchoMemo>,
    result: &mut StructuralEligibility,
) {
    let source = input.text.as_ref();
    let mut previous = HashMap::<(&[u8], Kind), std::collections::VecDeque<usize>>::new();
    let mut next = 0;
    for edit in edits.sites().filter(|edit| edit.loop_hook) {
        let start = edit.matched.start;
        let token = token_at(offsets, start);
        while next < token {
            let at = offsets[next];
            if let Some(kind) = loop_kind(&tokens[next].kind)
                && source
                    .get(at.wrapping_sub(1))
                    .copied()
                    .is_some_and(super::word)
            {
                let end = input.offset(tokens[next].span.end as usize - origin);
                let spelling = &source[at..end];
                let spelling = if kind == Kind::Open {
                    spelling
                } else {
                    spelling.trim_ascii_end()
                };
                previous
                    .entry((spelling, kind))
                    .or_default()
                    .push_back(next);
            }
            next += 1;
        }
        let Some(at) = input.original_byte(start).map(|at| origin + at) else {
            continue;
        };
        if at == tokens[token].span.start as usize
            && loop_kind(&tokens[token].kind) == Some(edit.kind)
        {
            result.loop_hooks[base + token] = true;
        } else if tokens[token].kind == TokenKind::Text
            && let Some(spelling) = source.get(edit.matched.clone())
            && let Some(prior) = previous
                .get_mut(&(spelling, edit.kind))
                .and_then(|sites| sites.pop_front())
            && let Some(end) = input
                .original_byte(edit.matched.end - 1)
                .map(|at| origin + at + 1)
            && end <= tokens[token].span.end as usize
        {
            // The new PHP prefix prevents Blade's replacement cursor from
            // claiming the identical, earlier word-adjacent spelling.
            let end = end
                + super::super::newline_len(source.get(edit.matched.end..).unwrap_or_default())
                    .min(tokens[token].span.end as usize - end);
            result.loop_moves.push(LoopMove {
                original: base + prior,
                text: base + token,
                destination: Span::new(tokens[token].span.file, at as u32, end as u32),
            });
        }
    }

    let Some(name) = config.selection.attribute.as_deref() else {
        return;
    };
    let prepared = input.after_loop_hooks(edits);
    let shifted_offsets: Vec<_> = tokens
        .iter()
        .map(|token| prepared.offset(token.span.start as usize - origin))
        .collect();
    recipes(
        &prepared,
        origin,
        tokens,
        &shifted_offsets,
        name,
        echo,
        result,
    );
}

static SELF_CLOSING_HOST_TAG: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?is-u:<livewire:[^>]+?/>)").ok());

fn selector_regex(name: &str) -> Option<Regex> {
    Regex::new(&format!(
        r#"(?-u:{}[ \x09-\x0d]*=[ \x09-\x0d]*(?:"([^"\\]*(?:\\.[^"\\]*)*)"|'([^'\\]*(?:\\.[^'\\]*)*)'))"#,
        regex::escape(name)
    )).ok()
}

static WIRE_KEY_SELECTOR: LazyLock<Option<Regex>> = LazyLock::new(|| selector_regex("wire:key"));

fn recipes(
    input: &Projection<'_>,
    origin: usize,
    tokens: &[Token],
    offsets: &[usize],
    name: &str,
    echo: Option<&crate::parser::EchoMemo>,
    result: &mut StructuralEligibility,
) {
    let text = &input.text;
    let custom;
    let regex = if name == "wire:key" {
        WIRE_KEY_SELECTOR.as_ref()
    } else {
        custom = selector_regex(name);
        custom.as_ref()
    };
    let Some(regex) = regex else { return };
    // preg_match_all runs on the subject with self-closing host elements
    // replaced, not on the original subject with their ranges filtered later.
    let cleaned = SELF_CLOSING_HOST_TAG.as_ref().map_or_else(
        || std::borrow::Cow::Borrowed(text.as_ref()),
        |regex| regex.replace_all(text, b"<__livewire-component-placeholder__>".as_slice()),
    );
    let mut spellings = HashMap::<&[u8], Vec<usize>>::new();
    let mut cursor = 0;
    let mut rank = 0;
    while let Some(cap) = regex.captures_at(&cleaned, cursor) {
        let Some(full) = cap.get(0) else { break };
        // PCRE's (?<=\s) rejects the start, not the whole quoted match.
        // Restart inside a rejected spelling so it cannot hide another key.
        let start = full.start();
        if start > 0 && super::projection::php_space(cleaned[start - 1]) {
            spellings.entry(full.as_bytes()).or_default().push(rank);
            rank += 1;
            cursor = full.end();
        } else {
            cursor = start + 1;
        }
    }
    if spellings.is_empty() {
        return;
    }
    // str_replace runs once per discovered spelling, in discovery order,
    // globally on the unmasked subject. Search every start, even inside a
    // differently quoted assignment. A prefix inserted inside an enclosing
    // spelling prevents later passes from matching that enclosing spelling.
    let mut candidates = Vec::new();
    cursor = 0;
    while let Some(cap) = regex.captures_at(text, cursor) {
        let Some(full) = cap.get(0) else { break };
        cursor = full.start() + 1;
        if let Some(ranks) = spellings.get(full.as_bytes()) {
            candidates.push((full, cap.get(1), ranks.as_slice(), 0));
        }
    }
    let mut inserted = std::collections::BTreeMap::new();
    for (full, _, ranks, repeats) in candidates.iter_mut().rev() {
        let blocked_at = inserted
            .range(full.start() + 1..full.end())
            .map(|(_, rank)| *rank)
            .min();
        *repeats = blocked_at.map_or(ranks.len(), |rank| ranks.partition_point(|&r| r < rank));
        if *repeats > 0 {
            inserted.insert(full.start(), ranks[0]);
        }
    }
    for (full, inner, _, repeats) in candidates {
        if repeats == 0 {
            continue;
        }
        let Some(start) = input.original_byte(full.start()).map(|at| origin + at) else {
            continue;
        };
        let Some(end) = input
            .original_byte(full.end() - 1)
            .map(|at| origin + at + 1)
        else {
            continue;
        };
        let token = &tokens[token_at(offsets, full.start())];
        if !matches!(token.kind, TokenKind::Text | TokenKind::Escaped { .. })
            || !(token.span.start as usize..token.span.end as usize).contains(&start)
        {
            continue;
        }
        let span = Span::new(token.span.file, start as u32, end as u32);
        let (quote, parts) = if let Some(inner) = inner {
            let Ok(value) = std::str::from_utf8(inner.as_bytes()) else {
                continue;
            };
            (
                AttributeQuote::Double,
                parts(input, origin, inner.start(), value, span, echo),
            )
        } else {
            (AttributeQuote::Single, Vec::new())
        };
        result
            .recipes
            .entry(token.span.end)
            .or_default()
            .push(KeyRecipe {
                span,
                quote,
                parts,
                repeats,
            });
    }
}

fn parts(
    input: &Projection<'_>,
    origin: usize,
    start: usize,
    value: &str,
    span: Span,
    echo: Option<&crate::parser::EchoMemo>,
) -> Vec<AttributePart> {
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut cursor = 0;
    let push = |parts: &mut Vec<AttributePart>, literal: &mut String| {
        if !literal.is_empty() {
            parts.push(AttributePart::Text(literal.replace(r"\\", r"\")));
            literal.clear();
        }
    };
    let source_offset = |at: usize| input.original_byte(at).map(|at| (origin + at) as u32);
    while cursor < value.len() {
        let position = start + cursor;
        if let Some((protected, end)) = input
            .verbatim_at(position)
            .filter(|(_, end)| *end <= start + value.len())
        {
            push(&mut parts, &mut literal);
            parts.push(AttributePart::Text(
                String::from_utf8_lossy(protected).into_owned(),
            ));
            cursor = end - start;
            continue;
        }
        let relative = &value[cursor..];
        let escaped = relative.starts_with('@');
        let offset = usize::from(escaped);
        if let Some((kind, open, close)) =
            crate::lexer::echo_delimiters(&relative.as_bytes()[offset..])
            && let Some(end) =
                crate::lexer::echo_end(relative.as_bytes(), offset + open, close, escaped)
        {
            if escaped {
                literal.push_str(&relative[1..end + close.len()]);
                cursor += end + close.len();
                continue;
            }
            let body = Span::new(span.file, (position + open) as u32, (position + end) as u32);
            let authored = source_offset(body.start as usize)
                .zip(source_offset(body.end as usize - 1))
                .map(|(start, end)| Span::new(span.file, start, end + 1));
            let recalled = (kind == crate::ast::EchoKind::Escaped)
                .then(|| echo.zip(authored))
                .flatten()
                .and_then(|(memo, span)| memo.borrow().get(&span).cloned());
            let expression = if let Some(expr) = recalled {
                Ok(expr)
            } else {
                crate::syntax::parse_mapped_expression(&relative[open..end], body, |mapped| {
                    let from = source_offset(mapped.start as usize).unwrap_or(span.start);
                    let to = if mapped.start == mapped.end {
                        from
                    } else {
                        source_offset(mapped.end as usize - 1).map_or(span.end, |at| at + 1)
                    };
                    Span::new(span.file, from, to.max(from))
                })
            };
            if let Ok(expr) = expression {
                push(&mut parts, &mut literal);
                parts.push(AttributePart::Echo(kind, expr));
                cursor += end + close.len();
                if value[cursor..].starts_with("\r\n") {
                    literal.push_str("\r\n");
                } else if value[cursor..].starts_with('\n') {
                    literal.push('\n');
                }
                continue;
            }
        }
        if let Some(ch) = relative.chars().next() {
            literal.push(ch);
            cursor += ch.len_utf8();
        }
    }
    push(&mut parts, &mut literal);
    parts
}

#[test]
#[ignore = "requires a JSONL batch recorded by the pinned Livewire oracle"]
fn native_key_batch() -> Result<(), Box<dyn std::error::Error>> {
    use crate::{
        engine::{__adapter_finalize_response, Environment, Limits, RenderBudget, RequestContext},
        extend::{
            MountSelection, ObservedAttribute, StructuralFrameState, StructuralInstrumentation,
            StructuralRender,
        },
        lexer::DirectiveTable,
        loader::MemoryLoader,
        region::Registration,
    };
    use std::{
        fs::File,
        io::{BufRead, BufReader},
        sync::{Arc, Mutex, PoisonError},
    };

    let path = std::env::var("OXBLADE_NATIVE_KEY_BATCH")?;
    let (
        mut rows,
        mut input_differences,
        mut key_differences,
        mut strip_differences,
        mut html_differences,
    ) = (0, 0, 0, 0, 0);
    for line in BufReader::new(File::open(path)?).lines() {
        let row: serde_json::Value = serde_json::from_str(&line?)?;
        let source = row["rust"].as_str().ok_or("Rust source")?;
        let php = row["php"].as_str().ok_or("PHP source")?;
        let input = Projection::new(php.as_bytes(), false, true, None);
        let statements = super::precompiler::discover(&input.text);
        let sites = super::statement_sites(&input.text, &statements);
        let edits = super::precompiler::edits_with_mode(
            &input.text,
            &statements,
            &sites,
            &DirectiveTable::new(),
            true,
        );
        let prepared = input.after_loop_hooks(&edits);
        if prepared.text.as_ref()
            != row["input"]
                .as_str()
                .ok_or("key precompiler input")?
                .as_bytes()
        {
            input_differences += 1;
            if input_differences <= 5 {
                println!(
                    "INPUT {}: expected {}, actual {:?}; {php:?}",
                    row["id"],
                    row["input"],
                    String::from_utf8_lossy(&prepared.text)
                );
            }
        }

        let keys = Arc::new(Mutex::new(Vec::new()));
        let install = |key_registration| -> crate::error::Result<_> {
            let keys = keys.clone();
            let builder = Environment::builder(MemoryLoader::new().view("page", source))
                .directive_fn("probe", move |_, _, cx| {
                    let Some(frames) = cx.structural_frames() else {
                        return Ok(());
                    };
                    let mut key = String::from("probe");
                    for frame in frames.root_to_current() {
                        if let Some(ObservedAttribute::Text { value, .. }) = frame.attribute() {
                            key.push('-');
                            key.push_str(value);
                        } else if let Some(index) = frame.iteration_index() {
                            key.push('-');
                            key.push_str(&index.to_string());
                        }
                        if let Some(count) = frame.nested_loop_ordinal() {
                            key.push('-');
                            key.push_str(&count.to_string());
                        }
                    }
                    keys.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(key);
                    Ok(())
                })?;
            let builder = if key_registration {
                builder.structural_instrumentation(
                    StructuralInstrumentation::new(Registration::new("batch.keys", "1"))
                        .markers(
                            "<!--[if BLOCK]><![endif]-->",
                            "<!--[if ENDBLOCK]><![endif]-->",
                        )
                        .smart_keys(
                            MountSelection::default()
                                .directive("probe")
                                .observe_attribute("wire:key"),
                        ),
                )?
            } else {
                builder
            };
            Ok(builder.build())
        };
        let env = install(true)?;
        let stock = install(false)?.render("page", Default::default())?;
        let render = |enabled, markers, strip| -> crate::error::Result<_> {
            let mut flags = StructuralRender::new()
                .markers(markers)
                .frames(enabled)
                .frame_state(StructuralFrameState::new());
            if strip {
                flags = flags.strip_for_conformance();
            }
            env.__adapter_prepare_response(
                "page",
                [],
                &RequestContext {
                    budget: Some(RenderBudget::new(Limits::default()).with_extension(flags)),
                    ..Default::default()
                },
                None,
            )
            .map(|prepared| __adapter_finalize_response(prepared).into_response_bytes())
        };
        let disabled = render(false, false, false)?;
        let stripped = render(false, true, true)?;
        if disabled != stock.as_bytes() || stripped != stock.as_bytes() {
            strip_differences += 1;
            if strip_differences <= 5 {
                println!("KEYS OFF/STRIP {}: {source:?}", row["id"]);
            }
        }
        let html = render(true, false, false)?;
        if html != row["html"].as_str().ok_or("native HTML")?.as_bytes() {
            html_differences += 1;
            if html_differences <= 5 {
                println!(
                    "HTML {}: expected {}, actual {:?}; {source:?}",
                    row["id"],
                    row["html"],
                    String::from_utf8_lossy(&html)
                );
            }
        }
        let actual = serde_json::to_value(&*keys.lock().unwrap_or_else(PoisonError::into_inner))?;
        if actual != row["keys"] {
            key_differences += 1;
            if key_differences <= 5 {
                println!(
                    "KEY {}: expected {}, actual {actual}; {source:?}",
                    row["id"], row["keys"]
                );
            }
        }
        rows += 1;
    }
    assert!(rows > 0);
    println!(
        "native_key_rows={rows} input_differences={input_differences} key_differences={key_differences} html_differences={html_differences} keys_off_or_strip_differences={strip_differences}"
    );
    assert_eq!(
        (
            input_differences,
            key_differences,
            html_differences,
            strip_differences
        ),
        (0, 0, 0, 0)
    );
    Ok(())
}
