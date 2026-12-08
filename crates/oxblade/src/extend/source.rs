use std::{borrow::Cow, ops::Range, sync::Arc};

use crate::{
    ast::DirectiveName,
    compile::{MAX_GENERATED_SOURCE_BYTES, Program},
    engine::RenderBudget,
    error::{Error, ErrorKind, LimitDiagnostic, Result},
    lexer::{self, DirectiveTable, Lexed, Mode, Token, TokenKind},
    loader::{Loader, Source, charge_source_bytes},
    parser::EchoOptions,
    region::{hash_field, source_revision},
    span::{FileId, SourceMap, Span},
    syntax::parse_arguments,
};

use super::Extensions;

pub(crate) fn compile(
    loader: &impl Loader,
    source: &Source,
    sources: &mut SourceMap,
    table: &DirectiveTable,
    extensions: &Extensions,
    budget: Option<&RenderBudget>,
    plan_structural: bool,
) -> Result<Arc<Program>> {
    let structural = table.compile_config.has_structural();
    let track_origins = table.has_bodies();
    let track_revision = track_origins || structural;
    // Structural registration affects cache identity, not diagnostic locations.
    // Do not cache an unplanned checker program under the rendering config.
    let mut uninstrumented;
    let table = if structural && !plan_structural {
        uninstrumented = table.clone();
        uninstrumented.compile_config.clear_structural();
        &uninstrumented
    } else {
        table
    };
    let mut text = Cow::Borrowed(source.text.as_ref());
    for prepare in &extensions.prepare {
        let prepared = prepare(&text);
        meter_prepared(budget, prepared.len())?;
        text = Cow::Owned(prepared);
    }
    if !extensions.precompilers.is_empty() {
        text = Cow::Owned(precompile(&text, table, extensions, budget)?);
    }
    let echo = EchoOptions {
        memo: None,
        callbacks: &extensions.echo_sources,
        budget,
    };
    if table.compile_config.templates().is_empty() {
        return compile_plain(loader, source, sources, &text, table, echo, track_revision);
    }
    let file = sources.next_file_id().ok_or_else(source_limit)?;
    let tokens = match checked_lex(file, &text, table) {
        Ok(tokens) => tokens,
        Err(error) => {
            add_source(sources, source, text.as_ref())?;
            return Err(error);
        }
    };
    if !tokens.iter().any(|token| {
        matches!(&token.kind, TokenKind::Directive(DirectiveName::Custom(name), _)
            if table.compile_config.templates().contains_key(name))
    }) {
        return compile_plain(loader, source, sources, &text, table, echo, track_revision);
    }
    let authored_end = authored_end(source, &text);
    let mut expansion = Expansion {
        table,
        text: text.into_owned(),
        mapping: Vec::new(),
        budget,
    };
    let tokens = match expansion.tokens(tokens, 0) {
        Ok(tokens) => tokens,
        Err(error) => {
            let file = add_source(sources, source, expansion.text)?;
            if track_origins {
                sources.map_generated(file, expansion.mapping);
            }
            return Err(error);
        }
    };
    let prepared = Source::new(&source.name, expansion.text);
    let input = compile_input(source, &prepared.text, Some((&tokens, &expansion.mapping)));
    let file = add_source(sources, source, prepared.text.as_ref())?;
    if track_origins {
        sources.map_generated(file, expansion.mapping);
    }
    let program = compile_prepared(
        loader,
        &prepared,
        file,
        table,
        Some(input),
        Some(&tokens),
        |table| Program::compile_tokens(file, &prepared.text, table, &tokens, echo),
    )?;
    sources.set_edit_source(file, authored_end, program.echo_spans.clone());
    Ok(program)
}

fn compile_plain(
    loader: &impl Loader,
    source: &Source,
    sources: &mut SourceMap,
    text: &str,
    table: &DirectiveTable,
    echo: EchoOptions<'_>,
    track_revision: bool,
) -> Result<Arc<Program>> {
    let input = track_revision.then(|| compile_input(source, text, None));
    let file = add_source(sources, source, text)?;
    let transformed;
    let prepared = if text == source.text.as_ref() {
        source
    } else {
        transformed = Source::new(&source.name, text);
        &transformed
    };
    let program = compile_prepared(loader, prepared, file, table, input, None, |table| {
        Program::compile_with_echo_sources(file, text, table, echo)
    })?;
    sources.set_edit_source(file, authored_end(source, text), program.echo_spans.clone());
    Ok(program)
}

fn authored_end(source: &Source, prepared: &str) -> Option<u32> {
    if source.text.as_ref() == prepared {
        u32::try_from(prepared.len()).ok()
    } else {
        None
    }
}

pub(crate) fn compile_program(
    loader: &impl Loader,
    source: &Source,
    file: FileId,
    table: &DirectiveTable,
    echo: EchoOptions<'_>,
) -> Result<Arc<Program>> {
    let input = (table.has_bodies() || table.compile_config.has_structural())
        .then(|| compile_input(source, &source.text, None));
    compile_prepared(loader, source, file, table, input, None, |table| {
        Program::compile_with_echo_sources(file, &source.text, table, echo)
    })
}

type DiagnosticMapping<'a> = (&'a [Token], &'a [(Range<u32>, u32)]);

#[derive(Clone, Copy)]
struct CompileInput {
    raw: [u8; 32],
    revision: [u8; 32],
    transformed: bool,
}

fn compile_input(
    original: &Source,
    text: &str,
    mapping: Option<DiagnosticMapping<'_>>,
) -> CompileInput {
    let raw = source_revision(original);
    let mut digest = blake3::Hasher::new();
    hash_field(&mut digest, &raw);
    hash_field(&mut digest, text.as_bytes());
    if let Some((tokens, origins)) = mapping {
        // Equal prepared bytes can map to different authored call sites, or have
        // their generated tokens delivered to the parser in a different order.
        digest.update(&[1]);
        digest.update(&(tokens.len() as u64).to_le_bytes());
        for token in tokens {
            digest.update(&token.span.start.to_le_bytes());
            digest.update(&token.span.end.to_le_bytes());
            digest.update(&[u8::from(token.consumes_newline)]);
        }
        for (range, origin) in origins {
            digest.update(&range.start.to_le_bytes());
            digest.update(&range.end.to_le_bytes());
            digest.update(&origin.to_le_bytes());
        }
    } else {
        digest.update(&[0]);
    }
    CompileInput {
        raw,
        revision: *digest.finalize().as_bytes(),
        transformed: mapping.is_some() || text != original.text.as_ref(),
    }
}

fn compile_prepared(
    loader: &impl Loader,
    prepared: &Source,
    file: FileId,
    table: &DirectiveTable,
    input: Option<CompileInput>,
    tokens: Option<&[Token]>,
    mut compile: impl FnMut(&DirectiveTable) -> Result<Program>,
) -> Result<Arc<Program>> {
    let config = &table.compile_config;
    let Some(input) = input else {
        return loader.compile_with_config(prepared, file, config, &mut || compile(table));
    };
    let mut resolved;
    let table = if config.has_structural() {
        let resolve = |text| lexer::resolved_marker_views(text, config, loader);
        let views = if let Some(tokens) = tokens {
            // Generated chunks were lexed independently, just as in the
            // marker planner. Raw blocks cannot cross those boundaries.
            tokens
                .chunk_by(|a, b| a.span.end == b.span.start)
                .flat_map(|chunk| {
                    let start = chunk[0].span.start as usize;
                    let end = chunk[chunk.len() - 1].span.end as usize;
                    resolve(&prepared.text[start..end])
                })
                .collect()
        } else {
            resolve(&prepared.text)
        };
        if views.is_empty() {
            table
        } else {
            resolved = table.clone();
            resolved.compile_config = config.with_marker_views(views);
            &resolved
        }
    } else {
        table
    };
    let config = &table.compile_config;
    let transformed;
    let config = if input.transformed {
        transformed = config.with_input_revision(input.revision);
        &transformed
    } else {
        config
    };
    loader.compile_with_config(prepared, file, config, &mut || {
        let mut program = compile(table)?;
        if table.has_bodies() {
            program.set_revision((input.raw, input.revision));
        }
        Ok(program)
    })
}

fn add_source(sources: &mut SourceMap, source: &Source, text: impl Into<String>) -> Result<FileId> {
    sources.add(&source.name, text).ok_or_else(source_limit)
}

fn source_limit() -> Error {
    LimitDiagnostic::ViewSourceSize.error(None)
}

fn checked_lex(file: FileId, text: &str, table: &DirectiveTable) -> Result<Vec<Token>> {
    let Lexed { tokens, errors } = lexer::lex(file, text, table, Mode::Template);
    if let Some(error) = errors.into_iter().next() {
        return Err(error);
    }
    Ok(tokens)
}

fn meter_prepared(budget: Option<&RenderBudget>, len: usize) -> Result<()> {
    budget.map_or(Ok(()), |budget| charge_source_bytes(budget, len))
}

fn append_prepared(out: &mut String, text: &str, budget: Option<&RenderBudget>) -> Result<()> {
    if budget.is_some() && u32::try_from(out.len().saturating_add(text.len())).is_err() {
        return Err(source_limit());
    }
    meter_prepared(budget, text.len())?;
    out.push_str(text);
    Ok(())
}

fn precompiler_marker(text: &str, budget: Option<&RenderBudget>) -> Result<String> {
    const PREFIX: &str = "\0oxblade:";
    meter_prepared(budget, text.len())?;
    // These runs cannot overlap: the prefix starts with NUL and the run contains only colons.
    let extra_colons = text
        .match_indices(PREFIX)
        .map(|(start, _)| {
            text.as_bytes()[start + PREFIX.len()..]
                .iter()
                .take_while(|byte| **byte == b':')
                .count()
                + 1
        })
        .max()
        .unwrap_or_default();
    meter_prepared(budget, PREFIX.len() + extra_colons)?;
    let mut marker = String::with_capacity(PREFIX.len() + extra_colons);
    marker.push_str(PREFIX);
    marker.extend(std::iter::repeat_n(':', extra_colons));
    Ok(marker)
}

fn precompile(
    text: &str,
    table: &DirectiveTable,
    extensions: &Extensions,
    budget: Option<&RenderBudget>,
) -> Result<String> {
    let marker = precompiler_marker(text, budget)?;
    let lexed = lexer::lex(FileId::default(), text, table, Mode::Template);
    let mut masked = String::new();
    let mut regions = Vec::new();
    for token in lexed.tokens {
        let part = token.span.slice(text).ok_or_else(source_limit)?;
        if matches!(
            token.kind,
            TokenKind::Verbatim(_)
                | TokenKind::Code(_)
                | TokenKind::Php(_)
                | TokenKind::Comment
                | TokenKind::Directive(DirectiveName::Php | DirectiveName::Code, _)
        ) {
            append_prepared(&mut masked, &marker, budget)?;
            append_prepared(&mut masked, &format!("{}\0", regions.len()), budget)?;
            regions.push(part);
        } else {
            append_prepared(&mut masked, part, budget)?;
        }
    }
    if let Some(error) = lexed
        .errors
        .into_iter()
        .find(|error| error.kind == ErrorKind::Limit)
    {
        return Err(error);
    }
    let context = super::PrecompilerContext::new(table.compile_config.tag_namespaces());
    for hook in &extensions.precompilers {
        let prepared = hook(&masked, context);
        meter_prepared(budget, prepared.len())?;
        masked = prepared;
    }
    let mut restored = String::new();
    let mut remainder = masked.as_str();
    while let Some((head, tail)) = remainder.split_once(&marker) {
        append_prepared(&mut restored, head, budget)?;
        let (index, tail) = tail.split_once('\0').ok_or_else(invalid_marker)?;
        let region = index
            .parse::<usize>()
            .ok()
            .and_then(|index| regions.get(index))
            .ok_or_else(invalid_marker)?;
        append_prepared(&mut restored, region, budget)?;
        remainder = tail;
    }
    append_prepared(&mut restored, remainder, budget)?;
    Ok(restored)
}

fn invalid_marker() -> Error {
    Error::new(
        ErrorKind::Compile,
        "precompiler changed a protected source marker",
        None,
    )
}

struct Expansion<'a> {
    table: &'a DirectiveTable,
    text: String,
    mapping: Vec<(Range<u32>, u32)>,
    budget: Option<&'a RenderBudget>,
}

impl Expansion<'_> {
    fn tokens(&mut self, tokens: Vec<Token>, depth: usize) -> Result<Vec<Token>> {
        let mut output = Vec::new();
        for token in tokens {
            let TokenKind::Directive(DirectiveName::Custom(name), raw_args) = &token.kind else {
                output.push(token);
                continue;
            };
            let Some(template) = self.table.compile_config.templates().get(name) else {
                output.push(token);
                continue;
            };
            if depth >= 32 {
                return Err(LimitDiagnostic::DirectiveDepth.error(token.span));
            }
            let available =
                MAX_GENERATED_SOURCE_BYTES.saturating_sub(self.text.len().saturating_add(1));
            let expanded = substitute(
                template,
                *raw_args,
                token.span,
                &self.text,
                self.budget.map(|budget| (budget, available)),
            )?;
            let offset = u32::try_from(self.text.len().checked_add(1).ok_or_else(source_limit)?)
                .map_err(|_| source_limit())?;
            if self
                .text
                .len()
                .saturating_add(1)
                .saturating_add(expanded.len())
                > MAX_GENERATED_SOURCE_BYTES
            {
                return Err(LimitDiagnostic::DirectiveSize.error(token.span));
            }
            meter_prepared(self.budget, 1)?;
            self.text.push('\n');
            self.text.push_str(&expanded);
            let end = u32::try_from(self.text.len()).map_err(|_| source_limit())?;
            self.mapping.push((offset..end, token.span.start));
            let tokens =
                checked_lex(token.span.file, &expanded, self.table).map_err(|mut error| {
                    error.span = Some(token.span);
                    error
                })?;
            let tokens = tokens
                .into_iter()
                .map(|token| shifted(token, offset))
                .collect();
            let mut expansion = self.tokens(tokens, depth + 1)?;
            if token.consumes_newline {
                // A zero-width text token marks the end of the generated PHP tag.
                expansion.push(Token {
                    span: Span::new(token.span.file, token.span.end, token.span.end),
                    consumes_newline: true,
                    kind: TokenKind::Text,
                });
            }
            output.extend(expansion);
        }
        Ok(output)
    }
}

fn shifted(mut token: Token, offset: u32) -> Token {
    fn shift(span: &mut Span, offset: u32) {
        span.start += offset;
        span.end += offset;
    }
    shift(&mut token.span, offset);
    match &mut token.kind {
        TokenKind::Directive(_, Some(span))
        | TokenKind::Echo(_, span)
        | TokenKind::Verbatim(span)
        | TokenKind::Code(span)
        | TokenKind::Php(span)
        | TokenKind::RawPhp(span) => shift(span, offset),
        TokenKind::Escaped { head, arguments } => {
            shift(head, offset);
            if let Some(arguments) = arguments {
                shift(arguments, offset);
            }
        }
        TokenKind::Tag(tag) => shift(&mut tag.attributes, offset),
        _ => {}
    }
    token
}

fn substitute(
    template: &str,
    raw_args: Option<Span>,
    call: Span,
    text: &str,
    limit: Option<(&RenderBudget, usize)>,
) -> Result<String> {
    let raw = raw_args
        .and_then(|span| span.slice(text))
        .unwrap_or_default();
    let args = match raw_args {
        Some(span) => parse_arguments(text, span)?,
        None => Vec::new(),
    };
    let mut expanded = String::new();
    let mut append = |text: &str| {
        if let Some((budget, available)) = limit {
            if expanded.len().saturating_add(text.len()) > available {
                return Err(LimitDiagnostic::DirectiveSize.error(call));
            }
            append_prepared(&mut expanded, text, Some(budget))
        } else {
            expanded.push_str(text);
            Ok(())
        }
    };
    let mut rest = template;
    while let Some((head, tail)) = rest.split_once('{') {
        append(head)?;
        if let Some((key, after)) = tail.split_once('}') {
            if key == "args" {
                append(raw)?;
                rest = after;
                continue;
            }
            if !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_digit()) {
                let arg = key
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| args.get(index))
                    .and_then(|arg| arg.span.slice(text))
                    .ok_or_else(|| {
                        Error::new(
                            ErrorKind::Compile,
                            format!("directive argument {{{key}}} is missing"),
                            call,
                        )
                    })?;
                append(arg)?;
                rest = after;
                continue;
            }
        }
        append("{")?;
        rest = tail;
    }
    append(rest)?;
    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::unwrap_used)]
    fn bounds_marker_collision_search_and_preserves_rendering() {
        let text = format!(
            "<p>\0oxblade:{}\0oxblade::</p>@verbatim{{{{ frozen }}}}@endverbatim",
            ":".repeat(1024)
        );
        let budget = RenderBudget::new(Default::default()).with_work_limit(text.len() - 1);
        let error = precompiler_marker(&text, Some(&budget)).unwrap_err();
        assert_eq!(error.limit_kind(), Some(crate::error::LimitKind::Work));
        let marker = precompiler_marker(&text, None).unwrap();
        assert_eq!(marker, format!("\0oxblade:{}", ":".repeat(1025)));
        let loader = crate::loader::MemoryLoader::new().view("page", text.clone());
        let env = crate::engine::Environment::builder(loader)
            .precompiler(str::to_owned)
            .build();
        assert_eq!(
            env.render("page", Default::default()).unwrap(),
            text.replace("@verbatim", "").replace("@endverbatim", ""),
        );
    }
}
