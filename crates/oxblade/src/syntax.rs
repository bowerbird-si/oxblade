//! Rust Blade expressions, patterns, and code statements.

use crate::{
    ast::*,
    error::{Error, ErrorKind, Result},
    lexer::{comment_end, quoted_end},
    span::{EchoSpans, Span},
};
use std::borrow::Cow;

/// Parses an entire expression at an absolute source range.
pub fn parse_expression(source: &str, span: Span) -> Result<Expr> {
    parse_with(source, span, |parser| parser.expr(0))
}

pub(crate) fn parse_expression_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Expr, usize), crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        let expr = parser.expr(0)?;
        Ok((expr, parser.last_height))
    })
}

pub(crate) fn parse_echo_expression_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Expr, usize), crate::restricted::diag::RestrictedFailure> {
    let source_text = span.slice(source).ok_or_else(|| {
        meter.fail_syntax(
            ErrorKind::Syntax,
            "restricted.syntax-error",
            span.start,
            Some(span),
        )
    })?;
    meter.charge_work(1usize.saturating_add(source_text.len()), Some(span.start))?;
    let (text, removed) = match without_comments(source_text) {
        Some((compact, mut removed)) => {
            let alloc = compact
                .len()
                .saturating_add(removed.len().saturating_mul(size_of::<(u32, u32)>()));
            meter.charge_owned(alloc, compact.len().max(1), Some(span.start))?;
            for (position, _) in &mut removed {
                *position += span.start;
            }
            (Cow::Owned(compact), removed)
        }
        None => (Cow::Borrowed(source_text), Vec::new()),
    };
    let trimmed_start = text.trim_start_matches(echo_whitespace);
    let lead = text.len() - trimmed_start.len();
    let trimmed = trimmed_start.trim_end_matches(echo_whitespace);
    let trimmed_end = span.start + (lead + trimmed.len()) as u32;
    let end = if removed.is_empty() {
        trimmed_end
    } else {
        account_for_comments(&removed, trimmed_end, false)
    };
    let trimmed_span = Span::new(span.file, span.start + lead as u32, end);
    let mut tokens = tokenize_restricted(trimmed, trimmed_span, meter)?;
    if !removed.is_empty() {
        remap_comment_tokens(&mut tokens, &removed);
    }
    let mut parser = Parser {
        source: trimmed,
        tokens,
        at: 0,
        depth: 0,
        last_height: 0,
        errors: None,
        echo_spans: None,
        restricted: Some(meter),
    };
    let result = (|| {
        let expression = parser.expr(0)?;
        let height = parser.last_height;
        parser.expect("")?;
        Ok((expression, height))
    })();
    drop(parser);
    finish_restricted_parse(result, meter)
}

pub(crate) fn parse_arguments_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Vec<Expr>, usize), crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        let mut max_h = 0usize;
        let items = parser.sequence("", |p| {
            let expr = p.expr(0)?;
            max_h = max_h.max(p.last_height);
            Ok(expr)
        })?;
        Ok((items, max_h))
    })
}

pub(crate) fn parse_iteration_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Pattern, Expr, usize), crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        let pattern = parser.binding_pattern()?;
        let pat_h = parser.last_height;
        parser.expect("in")?;
        let iterable = parser.expr(0)?;
        let iter_h = parser.last_height;
        Ok((pattern, iterable, pat_h.max(iter_h)))
    })
}

pub(crate) fn parse_binding_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Stmt, usize), crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        let start = parser.current().span;
        let kind = parser.let_kind()?;
        let height = parser.last_height.saturating_add(1);
        parser.check_node_build(height, start, size_of::<Stmt>())?;
        Ok((
            Stmt {
                span: start.cover(parser.previous()),
                kind,
            },
            height,
        ))
    })
}

pub(crate) fn parse_statement_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Stmt, usize), crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        let start = parser.current().span;
        let kind = match parser.statement_kind()? {
            Some(kind) => kind,
            None => {
                let expr = parser.expr(0)?;
                parser.assignment(expr)?
            }
        };
        let height = parser.last_height.saturating_add(1);
        parser.check_node_build(height, start, size_of::<Stmt>())?;
        parser.eat(";");
        Ok((
            Stmt {
                span: start.cover(parser.previous()),
                kind,
            },
            height,
        ))
    })
}

pub(crate) fn parse_code_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Vec<Stmt>, usize), crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        let Block {
            mut statements,
            tail,
        } = parser.statements("")?;
        let height = parser.last_height;
        if let Some(expr) = tail {
            statements.push(Stmt {
                span: expr.span,
                kind: StmtKind::Expr(*expr),
            });
        }
        Ok((statements, height))
    })
}

pub(crate) fn parse_fields_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Vec<FieldDecl>, usize), crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        let mut max_h = 1usize;
        let fields = parser.sequence("", |p| {
            let field = p.field()?;
            max_h = max_h.max(p.last_height);
            Ok(field)
        })?;
        Ok((fields, max_h))
    })
}

pub(crate) fn parse_injection_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(FieldDecl, usize), crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        let field = parser.field()?;
        let height = parser.last_height.max(1);
        if field.ty.is_some() && field.default.is_none() {
            Ok((field, height))
        } else {
            Err(Error::new(
                ErrorKind::Syntax,
                "expected an injected name and service type",
                field.span,
            ))
        }
    })
}

pub(crate) fn parse_import_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<String, crate::restricted::diag::RestrictedFailure> {
    parse_with_restricted(source, span, meter, |parser| {
        parser.import_tree()?;
        Ok(parser.source.trim().to_owned())
    })
}

fn finish_restricted_parse<T>(
    result: Result<T>,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<T, crate::restricted::diag::RestrictedFailure> {
    if let Some(failure) = meter.failure {
        return Err(failure);
    }
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            let offset = error.span.map(|s| s.start).unwrap_or(0);
            Err(meter.fail_syntax(error.kind, "restricted.syntax-error", offset, error.span))
        }
    }
}

fn parse_with_restricted<T>(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
    parse: impl for<'a> FnOnce(&mut Parser<'a, '_, '_>) -> Result<T>,
) -> std::result::Result<T, crate::restricted::diag::RestrictedFailure> {
    let source = span.slice(source).ok_or_else(|| {
        meter.fail_syntax(
            ErrorKind::Syntax,
            "restricted.syntax-error",
            span.start,
            Some(span),
        )
    })?;
    meter.charge_work(1usize.saturating_add(source.len()), Some(span.start))?;
    if let Some((compact, mut removed)) = without_comments(source) {
        let alloc = compact
            .len()
            .saturating_add(removed.len().saturating_mul(size_of::<(u32, u32)>()));
        meter.charge_owned(alloc, compact.len().max(1), Some(span.start))?;
        for (position, _) in &mut removed {
            *position += span.start;
        }
        let mut tokens = tokenize_restricted(&compact, span, meter)?;
        remap_comment_tokens(&mut tokens, &removed);
        let mut parser = Parser {
            source: &compact,
            tokens,
            at: 0,
            depth: 0,
            last_height: 0,
            errors: None,
            echo_spans: None,
            restricted: Some(meter),
        };
        let result = (|| {
            let value = parse(&mut parser)?;
            parser.expect("")?;
            Ok(value)
        })();
        drop(parser);
        return finish_restricted_parse(result, meter);
    }
    let tokens = tokenize_restricted(source, span, meter)?;
    let mut parser = Parser {
        source,
        tokens,
        at: 0,
        depth: 0,
        last_height: 0,
        errors: None,
        echo_spans: None,
        restricted: Some(meter),
    };
    let result = (|| {
        let value = parse(&mut parser)?;
        parser.expect("")?;
        Ok(value)
    })();
    drop(parser);
    finish_restricted_parse(result, meter)
}

/// Parse a Blade echo after removing the comments that Blade compiles away first and trimming
/// Laravel's echo whitespace (including invisible Unicode characters such as U+200B and U+FEFF).
pub(crate) fn parse_echo_expression(source: &str, span: Span) -> Result<Expr> {
    let source_text = echo_text(source, span)?;
    let (text, removed) = match without_comments(source_text) {
        Some((compact, mut removed)) => {
            for (position, _) in &mut removed {
                *position += span.start;
            }
            (Cow::Owned(compact), removed)
        }
        None => (Cow::Borrowed(source_text), Vec::new()),
    };
    let trimmed_start = text.trim_start_matches(echo_whitespace);
    let lead = text.len() - trimmed_start.len();
    let trimmed = trimmed_start.trim_end_matches(echo_whitespace);
    let trimmed_end = span.start + (lead + trimmed.len()) as u32;
    let end = if removed.is_empty() {
        trimmed_end
    } else {
        account_for_comments(&removed, trimmed_end, false)
    };
    let trimmed_span = Span::new(span.file, span.start + lead as u32, end);
    let mut parser = Parser::new(trimmed, trimmed_span, None);
    if !removed.is_empty() {
        remap_comment_tokens(&mut parser.tokens, &removed);
    }
    let expression = parser.expr(0)?;
    parser.expect("")?;
    Ok(expression)
}

fn echo_whitespace(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\0' | '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2060}'..='\u{2065}'
                | '\u{206a}'..='\u{206f}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{1d159}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0020}'
        )
}

fn account_for_comments(removed: &[(u32, u32)], offset: u32, inclusive: bool) -> u32 {
    let index = removed
        .partition_point(|&(position, _)| position < offset || (inclusive && position == offset));
    offset + index.checked_sub(1).map_or(0, |index| removed[index].1)
}

fn remap_comment_tokens(tokens: &mut [Token<'_>], removed: &[(u32, u32)]) {
    for token in tokens {
        if token.kind != Kind::End {
            token.span.start = account_for_comments(removed, token.span.start, true);
            token.span.end = account_for_comments(removed, token.span.end, false);
        }
    }
}

/// The source of an echo as its expression sees it: the Blade comments compiled away first are left out.
pub(crate) fn echo_source_text(source: &str, span: Span) -> Result<Cow<'_, str>> {
    let text = echo_text(source, span)?;
    Ok(without_comments(text).map_or(Cow::Borrowed(text), |(compact, _)| Cow::Owned(compact)))
}

/// Parses the source an echo transform returned. Every position it reports lies inside the echo.
pub(crate) fn parse_echo_source(
    text: &str,
    source: &str,
    span: Span,
    echo_spans: &mut EchoSpans,
) -> Result<Expr> {
    let original = echo_text(source, span)?;
    let relative = Span::new(span.file, 0, span.end - span.start);
    let mut parser = Parser::new(text, relative, None);
    parser.echo_spans = Some(echo_spans);
    let map_offset = |offset: u32| {
        let clamped = (offset as usize).min(original.len());
        span.start + original.floor_char_boundary(clamped) as u32
    };
    for token in &mut parser.tokens {
        token.span.start = map_offset(token.span.start);
        token.span.end = map_offset(token.span.end);
    }
    let expression = parser.expr(0)?;
    parser.expect("")?;
    Ok(expression)
}

fn echo_text(source: &str, span: Span) -> Result<&str> {
    span.slice(source)
        .ok_or_else(|| Error::new(ErrorKind::Syntax, "invalid expression range", span))
}

/// Removes the Blade comments from an echo. Each entry of the second value is where a comment
/// started in the compact text and how many bytes it took.
fn without_comments(text: &str) -> Option<(String, Vec<(u32, u32)>)> {
    let mut comment = text.find("{{--")?;
    let mut compact = String::new();
    let mut removed = Vec::new();
    let mut copied = 0;
    while let Some(close) = text[comment + 4..].find("--}}") {
        let end = comment + 4 + close + 4;
        compact.push_str(&text[copied..comment]);
        removed.push((compact.len() as u32, (end - compact.len()) as u32));
        copied = end;
        let Some(next) = text[copied..].find("{{--") else {
            break;
        };
        comment = copied + next;
    }
    compact.push_str(&text[copied..]);
    Some((compact, removed))
}

// Parse logical text assembled from prepared tokens while keeping diagnostic
// spans in prepared coordinates, even across a deleted comment or expansion.
#[cfg(feature = "structural")]
pub(crate) fn parse_mapped_expression(
    source: &str,
    span: Span,
    map: impl Fn(Span) -> Span,
) -> Result<Expr> {
    let trimmed_start = source.trim_start_matches(echo_whitespace);
    let lead = source.len() - trimmed_start.len();
    let trimmed = trimmed_start.trim_end_matches(echo_whitespace);
    let trimmed_span = Span::new(
        span.file,
        span.start + lead as u32,
        span.start + (lead + trimmed.len()) as u32,
    );
    let mut parser = Parser::new(trimmed, trimmed_span, None);
    for token in &mut parser.tokens {
        token.span = map(token.span);
    }
    let expression = parser.expr(0)?;
    parser.expect("")?;
    Ok(expression)
}

/// Parses a comma-separated directive operand list.
pub fn parse_arguments(source: &str, span: Span) -> Result<Vec<Expr>> {
    parse_with(source, span, |parser| parser.sequence("", |p| p.expr(0)))
}

/// Parses arguments for a registered directive, allowing a label on each expression.
pub(crate) fn parse_labeled_arguments(source: &str, span: Span) -> Result<Vec<Expr>> {
    parse_with(source, span, |parser| parser.sequence("", Parser::argument))
}

/// Parses a single binding or destructuring pattern.
pub fn parse_pattern(source: &str, span: Span) -> Result<Pattern> {
    parse_with(source, span, |parser| parser.binding_pattern())
}

/// Parses one loop header, including the `in` keyword.
pub fn parse_iteration(source: &str, span: Span) -> Result<(Pattern, Expr)> {
    parse_with(source, span, |parser| {
        let pattern = parser.binding_pattern()?;
        parser.expect("in")?;
        Ok((pattern, parser.expr(0)?))
    })
}

/// Parses an `@let` binding without the leading `let` keyword.
pub fn parse_binding(source: &str, span: Span) -> Result<Stmt> {
    parse_with(source, span, |parser| {
        let start = parser.current().span;
        let kind = parser.let_kind()?;
        Ok(Stmt {
            span: start.cover(parser.previous()),
            kind,
        })
    })
}

/// Parses the semicolon-delimited body of an `@code` block.
pub fn parse_statements(source: &str, span: Span) -> Result<Vec<Stmt>> {
    let (statements, errors) = parse_code(source, span);
    match errors.into_iter().next() {
        Some(error) => Err(error),
        None => Ok(statements),
    }
}

/// Parses an `@code` block, recovering at statement boundaries.
pub fn parse_code(source: &str, span: Span) -> (Vec<Stmt>, Vec<Error>) {
    let Some(source) = span.slice(source) else {
        return (
            Vec::new(),
            vec![Error::new(
                ErrorKind::Syntax,
                "invalid expression range",
                span,
            )],
        );
    };
    let mut errors = Vec::new();
    let mut parser = Parser::new(source, span, Some(&mut errors));
    let statements = match parser.statements("") {
        Ok(Block {
            mut statements,
            tail,
        }) => {
            if let Some(expr) = tail {
                statements.push(Stmt {
                    span: expr.span,
                    kind: StmtKind::Expr(*expr),
                });
            }
            statements
        }
        Err(error) => {
            errors.push(error);
            Vec::new()
        }
    };
    (statements, errors)
}

/// Parses the parenthesized one-statement form of `@code`.
pub fn parse_statement(source: &str, span: Span) -> Result<Stmt> {
    parse_with(source, span, |parser| {
        let start = parser.current().span;
        let kind = match parser.statement_kind()? {
            Some(kind) => kind,
            None => {
                let expr = parser.expr(0)?;
                parser.assignment(expr)?
            }
        };
        parser.eat(";");
        Ok(Stmt {
            span: start.cover(parser.previous()),
            kind,
        })
    })
}

/// Parses the declarations in `@props` or `@aware`.
pub fn parse_fields(source: &str, span: Span) -> Result<Vec<FieldDecl>> {
    parse_with(source, span, |parser| parser.sequence("", Parser::field))
}

/// Parses the service binding in `@inject`.
pub fn parse_injection(source: &str, span: Span) -> Result<FieldDecl> {
    parse_with(source, span, |parser| {
        let field = parser.field()?;
        if field.ty.is_some() && field.default.is_none() {
            Ok(field)
        } else {
            Err(Error::new(
                ErrorKind::Syntax,
                "expected an injected name and service type",
                field.span,
            ))
        }
    })
}

/// Validates an `@use` import tree and preserves its spelling.
pub fn parse_import(source: &str, span: Span) -> Result<String> {
    parse_with(source, span, |parser| {
        parser.import_tree()?;
        Ok(parser.source.trim().to_owned())
    })
}

fn parse_with<T>(
    source: &str,
    span: Span,
    parse: impl for<'a> FnOnce(&mut Parser<'a, '_, '_>) -> Result<T>,
) -> Result<T> {
    let source = span
        .slice(source)
        .ok_or_else(|| Error::new(ErrorKind::Syntax, "invalid expression range", span))?;
    if let Some((compact, mut removed)) = without_comments(source) {
        for (position, _) in &mut removed {
            *position += span.start;
        }
        let mut parser = Parser::new(&compact, span, None);
        remap_comment_tokens(&mut parser.tokens, &removed);
        let value = parse(&mut parser)?;
        parser.expect("")?;
        return Ok(value);
    }
    let mut parser = Parser::new(source, span, None);
    let value = parse(&mut parser)?;
    parser.expect("")?;
    Ok(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Identifier,
    Number,
    String,
    Symbol,
    Invalid,
    End,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    span: Span,
    offset: usize,
}

fn tokenize_restricted<'a>(
    source: &'a str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<Vec<Token<'a>>, crate::restricted::diag::RestrictedFailure> {
    let mut tokens = Vec::new();
    let mut at = 0;
    let tok_bytes = size_of::<Token<'_>>();
    while let Some(first) = source[at..].chars().next() {
        let start = at;
        let kind = if first.is_whitespace() {
            at += first.len_utf8();
            meter.charge_work(1, Some(span.start + start as u32))?;
            continue;
        } else if let Some(end) = comment_end(source.as_bytes(), at, false) {
            meter.charge_work(
                1usize.saturating_add(end - at),
                Some(span.start + start as u32),
            )?;
            if source[at..].starts_with("/*") && !source[at + 2..end].ends_with("*/") {
                at = end;
                Kind::Invalid
            } else {
                at = end;
                continue;
            }
        } else if matches!(first, '\'' | '"') {
            if let Some(end) = quoted_end(source.as_bytes(), at, true) {
                at = end + 1;
                meter.charge_work(at - start, Some(span.start + start as u32))?;
                Kind::String
            } else {
                meter.charge_work(source.len() - start, Some(span.start + start as u32))?;
                at = source.len();
                Kind::Invalid
            }
        } else if first.is_ascii_digit() {
            at = number_end(source.as_bytes(), at);
            meter.charge_work(at - start, Some(span.start + start as u32))?;
            Kind::Number
        } else if identifier_start(first) {
            if source[at..].starts_with("r#")
                && source[at + 2..]
                    .chars()
                    .next()
                    .is_some_and(identifier_start)
            {
                at += 2;
            }
            at += source[at..]
                .chars()
                .take_while(|ch| *ch == '_' || ch.is_alphanumeric())
                .map(char::len_utf8)
                .sum::<usize>();
            meter.charge_work(at - start, Some(span.start + start as u32))?;
            Kind::Identifier
        } else {
            let symbol = [
                "..=", "??", "?.", "::", "&&", "||", "==", "!=", "<=", ">=", "=>", "+=", "-=",
                "*=", "/=", "%=", "^=", "..",
            ]
            .into_iter()
            .find(|symbol| source[at..].starts_with(symbol));
            at += symbol.map_or(first.len_utf8(), str::len);
            meter.charge_work(1, Some(span.start + start as u32))?;
            if symbol.is_some() || "()[]{}.,:;=!?+-*/%<>^|".contains(first) {
                Kind::Symbol
            } else {
                Kind::Invalid
            }
        };
        let tok_span = Span::new(span.file, span.start + start as u32, span.start + at as u32);
        meter.charge_syntax_token(tok_span.start, tok_bytes)?;
        tokens.push(Token {
            kind,
            text: &source[start..at],
            offset: start,
            span: tok_span,
        });
    }
    meter.charge_syntax_token(span.end, tok_bytes)?;
    tokens.push(Token {
        kind: Kind::End,
        text: "",
        offset: source.len(),
        span: Span::new(span.file, span.end, span.end),
    });
    Ok(tokens)
}

fn tokenize(source: &str, span: Span) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(first) = source[at..].chars().next() {
        let start = at;
        let kind = if first.is_whitespace() {
            at += first.len_utf8();
            continue;
        } else if let Some(end) = comment_end(source.as_bytes(), at, false) {
            if source[at..].starts_with("/*") && !source[at + 2..end].ends_with("*/") {
                at = end;
                Kind::Invalid
            } else {
                at = end;
                continue;
            }
        } else if matches!(first, '\'' | '"') {
            if let Some(end) = quoted_end(source.as_bytes(), at, true) {
                at = end + 1;
                Kind::String
            } else {
                at = source.len();
                Kind::Invalid
            }
        } else if first.is_ascii_digit() {
            at = number_end(source.as_bytes(), at);
            Kind::Number
        } else if identifier_start(first) {
            if source[at..].starts_with("r#")
                && source[at + 2..]
                    .chars()
                    .next()
                    .is_some_and(identifier_start)
            {
                at += 2;
            }
            at += source[at..]
                .chars()
                .take_while(|ch| *ch == '_' || ch.is_alphanumeric())
                .map(char::len_utf8)
                .sum::<usize>();
            Kind::Identifier
        } else {
            let symbol = [
                "..=", "??", "?.", "::", "&&", "||", "==", "!=", "<=", ">=", "=>", "+=", "-=",
                "*=", "/=", "%=", "^=", "..",
            ]
            .into_iter()
            .find(|symbol| source[at..].starts_with(symbol));
            at += symbol.map_or(first.len_utf8(), str::len);
            if symbol.is_some() || "()[]{}.,:;=!?+-*/%<>^|".contains(first) {
                Kind::Symbol
            } else {
                Kind::Invalid
            }
        };
        tokens.push(Token {
            kind,
            text: &source[start..at],
            offset: start,
            span: Span::new(span.file, span.start + start as u32, span.start + at as u32),
        });
    }
    tokens.push(Token {
        kind: Kind::End,
        text: "",
        offset: source.len(),
        span: Span::new(span.file, span.end, span.end),
    });
    tokens
}

fn identifier_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn number_end(bytes: &[u8], mut at: usize) -> usize {
    if bytes[at] == b'0' && matches!(bytes.get(at + 1), Some(b'x' | b'o' | b'b')) {
        at += 2;
        while bytes
            .get(at)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            at += 1;
        }
        return at;
    }
    let digits = |mut at: usize| {
        while bytes
            .get(at)
            .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'_')
        {
            at += 1;
        }
        at
    };
    at = digits(at);
    if bytes.get(at) == Some(&b'.') && bytes.get(at + 1).is_some_and(u8::is_ascii_digit) {
        at = digits(at + 1);
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        at = digits(at);
    }
    at
}

struct Parser<'a, 'e, 'r> {
    source: &'a str,
    tokens: Vec<Token<'a>>,
    at: usize,
    depth: usize,
    last_height: usize,
    errors: Option<&'e mut Vec<Error>>,
    echo_spans: Option<&'e mut EchoSpans>,
    restricted: Option<&'r mut crate::restricted::budget::CompileMeter>,
}

const MAX_DEPTH: usize = 96;

impl<'a, 'e, 'r> Parser<'a, 'e, 'r> {
    fn new(source: &'a str, span: Span, errors: Option<&'e mut Vec<Error>>) -> Self {
        Self {
            source,
            tokens: tokenize(source, span),
            at: 0,
            depth: 0,
            last_height: 0,
            errors,
            echo_spans: None,
            restricted: None,
        }
    }

    #[inline]
    fn check_node_build(&mut self, height: usize, span: Span, bytes: usize) -> Result<usize> {
        if let Some(meter) = self.restricted.as_deref_mut() {
            if let Err(failure) = meter.check_height(height, span.start) {
                return Err(Error::new(ErrorKind::Syntax, failure.code, span));
            }
            if let Err(failure) = meter.charge_ast_node(span.start, bytes) {
                return Err(Error::new(ErrorKind::Syntax, failure.code, span));
            }
        }
        self.last_height = height;
        Ok(height)
    }

    fn current(&self) -> Token<'a> {
        self.tokens[self.at]
    }

    fn previous(&self) -> Span {
        self.tokens[self.at.saturating_sub(1)].span
    }

    fn bump(&mut self) -> Token<'a> {
        let token = self.current();
        if token.kind != Kind::End {
            self.at += 1;
        }
        token
    }

    fn is(&self, text: &str) -> bool {
        self.current().text == text
    }

    fn eat(&mut self, text: &str) -> bool {
        if self.is(text) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, text: &str) -> Result<Token<'a>> {
        if self.is(text) {
            Ok(self.bump())
        } else if text.is_empty() {
            Err(self.error(format!("unexpected token `{}`", self.current().text)))
        } else {
            Err(self.error(format!("expected `{text}`")))
        }
    }

    fn error(&self, message: impl Into<String>) -> Error {
        Error::new(ErrorKind::Syntax, message, self.current().span)
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let offset = self.current().span.start;
        if let Some(meter) = self.restricted.as_deref_mut() {
            if let Err(failure) = meter.enter_syntax_depth(offset) {
                return Err(Error::new(
                    ErrorKind::Syntax,
                    failure.code,
                    self.current().span,
                ));
            }
            let result = parse(self);
            if let Some(meter) = self.restricted.as_deref_mut() {
                meter.leave_syntax_depth();
            }
            return result;
        }
        if self.depth >= MAX_DEPTH {
            return Err(self.error("syntax nesting limit exceeded"));
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn name(&mut self) -> Result<String> {
        if self.current().kind != Kind::Identifier {
            return Err(self.error("expected a name"));
        }
        Ok(name(self.bump().text))
    }

    fn sequence<T>(
        &mut self,
        end: &str,
        mut parse: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut items = Vec::new();
        while !self.is(end) {
            items.push(parse(self)?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect(end)?;
        Ok(items)
    }

    fn expr(&mut self, min: u8) -> Result<Expr> {
        self.nested(|parser| parser.pratt(min))
    }

    fn pratt(&mut self, min: u8) -> Result<Expr> {
        let mut left = self.primary()?;
        let mut left_h = self.last_height;
        let mut comparison = false;
        let mut range = matches!(left.kind, ExprKind::Range { .. });
        let loop_cap = self
            .restricted
            .as_ref()
            .map_or(MAX_DEPTH, |m| m.limits.max_depth.saturating_add(1));
        for _ in 0..loop_cap {
            let start = left.span;
            if min <= 13 && matches!(self.current().text, "." | "?." | "[" | "(" | "::" | "?") {
                left = self.postfix(left, left_h)?;
                left_h = self.last_height;
                continue;
            }
            if min <= 11 && self.eat("as") {
                let ty = self.cast_type()?;
                let next_h = self.check_node_build(
                    left_h.saturating_add(1),
                    start,
                    size_of::<Expr>() + ty.len(),
                )?;
                left = self.expression(
                    start,
                    ExprKind::Cast {
                        value: Box::new(left),
                        ty,
                    },
                );
                left_h = next_h;
                continue;
            }
            if min <= 1 && matches!(self.current().text, ".." | "..=") {
                if range {
                    return Err(self.error("range operators cannot be chained"));
                }
                left = self.range(start, Some((left, left_h)))?;
                left_h = self.last_height;
                range = true;
                continue;
            }
            let Some((op, precedence, right_associative)) = infix(self.current().text) else {
                self.last_height = left_h;
                return Ok(left);
            };
            if precedence < min {
                self.last_height = left_h;
                return Ok(left);
            }
            if precedence == 5 && comparison {
                return Err(self.error("comparison operators cannot be chained"));
            }
            comparison |= precedence == 5;
            self.bump();
            let right = self.expr(precedence + u8::from(!right_associative))?;
            let right_h = self.last_height;
            let next_h = self.check_node_build(
                left_h.max(right_h).saturating_add(1),
                start,
                size_of::<Expr>(),
            )?;
            left = self.expression(
                start,
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            );
            left_h = next_h;
        }
        Err(self.error("expression operator limit exceeded"))
    }

    fn expression(&self, start: Span, kind: ExprKind) -> Expr {
        Expr {
            kind,
            span: start.cover(self.previous()),
        }
    }

    fn primary(&mut self) -> Result<Expr> {
        let start = self.current().span;
        match self.current().text {
            "(" => self.parenthesized(),
            "!" | "-" => self.primary_unary(start),
            "[" => self.primary_list(start),
            "{" => self.primary_map(start),
            "if" => self.primary_if(start),
            "match" => self.primary_match(start),
            "|" | "||" => self.primary_closure(start),
            ".." | "..=" => self.range(start, None),
            _ => self.primary_leaf(start),
        }
    }

    #[inline(never)]
    fn primary_unary(&mut self, start: Span) -> Result<Expr> {
        let operator = self.bump();
        if operator.text == "-"
            && self.current().kind == Kind::Number
            && integer_magnitude(self.current().text) == Some(i64::MAX as u64 + 1)
            && !matches!(
                self.tokens.get(self.at + 1).map(|token| token.text),
                Some("." | "?." | "[" | "(" | "?")
            )
        {
            self.bump();
            self.check_node_build(1, start, size_of::<Expr>())?;
            return Ok(self.expression(start, ExprKind::Literal(Literal::Int(i64::MIN))));
        }
        let op = if operator.text == "!" {
            UnaryOp::Not
        } else {
            UnaryOp::Negate
        };
        let val = self.expr(12)?;
        let h = self.last_height.saturating_add(1);
        self.check_node_build(h, start, size_of::<Expr>())?;
        Ok(self.expression(
            start,
            ExprKind::Unary {
                op,
                value: Box::new(val),
            },
        ))
    }

    #[inline(never)]
    fn primary_list(&mut self, start: Span) -> Result<Expr> {
        self.bump();
        let mut child_h = 0usize;
        let items = self.sequence("]", |p| {
            let item = p.list_item()?;
            child_h = child_h.max(p.last_height);
            Ok(item)
        })?;
        let bytes = items.len().saturating_mul(size_of::<Expr>());
        self.check_node_build(
            child_h.saturating_add(1),
            start,
            size_of::<Expr>().saturating_add(bytes),
        )?;
        Ok(self.expression(start, ExprKind::List(items)))
    }

    #[inline(never)]
    fn primary_map(&mut self, start: Span) -> Result<Expr> {
        let (kind, height, extra) = self.map()?;
        self.check_node_build(height, start, size_of::<Expr>().saturating_add(extra))?;
        Ok(self.expression(start, kind))
    }

    #[inline(never)]
    fn primary_if(&mut self, start: Span) -> Result<Expr> {
        self.bump();
        let (kind, height) = self.if_kind()?;
        self.last_height = height;
        Ok(self.expression(start, kind))
    }

    #[inline(never)]
    fn primary_match(&mut self, start: Span) -> Result<Expr> {
        self.bump();
        let (kind, height) = self.match_kind()?;
        self.last_height = height;
        Ok(self.expression(start, kind))
    }

    #[inline(never)]
    fn primary_closure(&mut self, start: Span) -> Result<Expr> {
        let (kind, height) = self.closure()?;
        self.last_height = height;
        Ok(self.expression(start, kind))
    }

    #[inline(never)]
    fn primary_leaf(&mut self, start: Span) -> Result<Expr> {
        let (kind, extra) = match self.current().text {
            "None" | "true" | "false" => (ExprKind::Literal(literal(self.bump())?), 0),
            _ => match self.current().kind {
                Kind::String | Kind::Number => {
                    let lit = literal(self.bump())?;
                    let extra = match &lit {
                        Literal::String(s) => s.len(),
                        _ => 0,
                    };
                    (ExprKind::Literal(lit), extra)
                }
                Kind::Identifier => {
                    let path = self.path()?;
                    let extra: usize = path.iter().map(String::len).sum();
                    (ExprKind::Path(path), extra)
                }
                _ => return Err(self.error("expected an expression")),
            },
        };
        self.check_node_build(1, start, size_of::<Expr>().saturating_add(extra))?;
        Ok(self.expression(start, kind))
    }

    fn path(&mut self) -> Result<Vec<String>> {
        let mut names = vec![self.name()?];
        while self.is("::")
            && self
                .tokens
                .get(self.at + 1)
                .is_some_and(|token| token.kind == Kind::Identifier)
        {
            self.bump();
            names.push(self.name()?);
        }
        Ok(names)
    }

    fn parenthesized(&mut self) -> Result<Expr> {
        let start = self.expect("(")?.span;
        if self.eat(")") {
            self.check_node_build(1, start, size_of::<Expr>())?;
            return Ok(self.expression(start, ExprKind::Tuple(Vec::new())));
        }
        let mut first = self.expr(0)?;
        let mut max_h = self.last_height;
        if self.eat(",") {
            let mut items = vec![first];
            let rest = self.sequence(")", |parser| {
                let expr = parser.expr(0)?;
                max_h = max_h.max(parser.last_height);
                Ok(expr)
            })?;
            items.extend(rest);
            let bytes = items.len().saturating_mul(size_of::<Expr>());
            self.check_node_build(max_h.saturating_add(1), start, size_of::<Expr>() + bytes)?;
            Ok(self.expression(start, ExprKind::Tuple(items)))
        } else {
            let grouped = start.cover(self.expect(")")?.span);
            if let ExprKind::Field { receiver, .. } = &first.kind
                && let Some(echo_spans) = &mut self.echo_spans
            {
                echo_spans.widen_field(first.span, grouped, receiver.span);
            }
            first.span = grouped;
            self.last_height = max_h;
            Ok(first)
        }
    }

    fn list_item(&mut self) -> Result<Expr> {
        let value = self.expr(0)?;
        let val_h = self.last_height;
        if !self.eat("=>") {
            self.last_height = val_h;
            return Ok(value);
        }
        let start = value.span;
        let cond = self.expr(0)?;
        let cond_h = self.last_height;
        self.check_node_build(
            val_h.max(cond_h).saturating_add(1),
            start,
            size_of::<Expr>(),
        )?;
        Ok(self.expression(
            start,
            ExprKind::ConditionalEntry {
                value: Box::new(value),
                condition: Box::new(cond),
            },
        ))
    }

    fn map(&mut self) -> Result<(ExprKind, usize, usize)> {
        self.expect("{")?;
        let mut max_h = 0usize;
        let mut extra = 0usize;
        let entries = self.sequence("}", |parser| {
            let token = parser.current();
            if parser.eat("[") {
                let key = parser.expr(0)?;
                max_h = max_h.max(parser.last_height);
                parser.expect("]")?;
                parser.expect(":")?;
                let val = parser.expr(0)?;
                max_h = max_h.max(parser.last_height);
                return Ok((MapKey::Computed(key), val));
            }
            let key = match token.kind {
                Kind::Identifier => parser.name()?,
                Kind::String => decode(parser.bump())?,
                _ => return Err(parser.error("expected a map key")),
            };
            extra = extra.saturating_add(key.len());
            let value = if parser.eat(":") {
                let val = parser.expr(0)?;
                max_h = max_h.max(parser.last_height);
                val
            } else if token.kind == Kind::Identifier {
                parser.check_node_build(1, token.span, size_of::<Expr>() + key.len())?;
                max_h = max_h.max(1);
                Expr {
                    kind: ExprKind::Path(vec![key.clone()]),
                    span: token.span,
                }
            } else {
                return Err(parser.error("expected `:` after map key"));
            };
            Ok((MapKey::Static(key), value))
        })?;
        extra = extra.saturating_add(entries.len().saturating_mul(size_of::<(MapKey, Expr)>()));
        Ok((ExprKind::Map(entries), max_h.saturating_add(1), extra))
    }

    fn range(&mut self, start: Span, lower: Option<(Expr, usize)>) -> Result<Expr> {
        let inclusive = self.bump().text == "..=";
        let mut child_h = lower.as_ref().map_or(0, |(_, h)| *h);
        let end = if matches!(
            self.current().text,
            "" | "," | ";" | ")" | "]" | "}" | "{" | "=>"
        ) {
            if inclusive {
                return Err(self.error("inclusive range requires an upper endpoint"));
            }
            None
        } else {
            let expr = self.expr(2)?;
            child_h = child_h.max(self.last_height);
            Some(expr)
        };
        self.check_node_build(child_h.saturating_add(1), start, size_of::<Expr>())?;
        Ok(self.expression(
            start,
            ExprKind::Range {
                start: lower.map(|(expr, _)| Box::new(expr)),
                end: end.map(Box::new),
                inclusive,
            },
        ))
    }

    fn postfix(&mut self, receiver: Expr, receiver_h: usize) -> Result<Expr> {
        let start = receiver.span;
        match self.current().text {
            "?" => {
                self.bump();
                self.check_node_build(receiver_h.saturating_add(1), start, size_of::<Expr>())?;
                Ok(self.expression(start, ExprKind::Try(Box::new(receiver))))
            }
            "[" => self.index(start, receiver, receiver_h, false),
            "." | "?." => {
                let optional = self.bump().text == "?.";
                if optional && self.is("[") {
                    self.index(start, receiver, receiver_h, true)
                } else {
                    let name = if self.current().kind == Kind::Number
                        && self
                            .current()
                            .text
                            .bytes()
                            .all(|byte| byte.is_ascii_digit())
                    {
                        self.bump().text.to_owned()
                    } else {
                        self.name()?
                    };
                    if matches!(self.current().text, "(" | "::") {
                        let (args, args_h) = self.call_args()?;
                        let h = receiver_h.max(args_h).saturating_add(1);
                        self.check_node_build(h, start, size_of::<Expr>() + name.len())?;
                        Ok(self.expression(
                            start,
                            ExprKind::Method {
                                receiver: Box::new(receiver),
                                name,
                                optional,
                                args,
                            },
                        ))
                    } else {
                        let name_span = self.previous();
                        if let Some(echo_spans) = &mut self.echo_spans {
                            echo_spans.record_field(start.cover(name_span), start, name_span);
                        }
                        self.check_node_build(
                            receiver_h.saturating_add(1),
                            start,
                            size_of::<Expr>() + name.len(),
                        )?;
                        Ok(self.expression(
                            start,
                            ExprKind::Field {
                                receiver: Box::new(receiver),
                                name,
                                optional,
                            },
                        ))
                    }
                }
            }
            "(" | "::" => {
                let (args, args_h) = self.call_args()?;
                let h = receiver_h.max(args_h).saturating_add(1);
                self.check_node_build(h, start, size_of::<Expr>())?;
                Ok(self.expression(
                    start,
                    ExprKind::Call {
                        callee: Box::new(receiver),
                        args,
                    },
                ))
            }
            _ => Err(self.error("expected a postfix operator")),
        }
    }

    fn index(
        &mut self,
        start: Span,
        receiver: Expr,
        receiver_h: usize,
        optional: bool,
    ) -> Result<Expr> {
        self.expect("[")?;
        let index = self.expr(0)?;
        let idx_h = self.last_height;
        self.expect("]")?;
        self.check_node_build(
            receiver_h.max(idx_h).saturating_add(1),
            start,
            size_of::<Expr>(),
        )?;
        Ok(self.expression(
            start,
            ExprKind::Index {
                receiver: Box::new(receiver),
                index: Box::new(index),
                optional,
            },
        ))
    }

    fn call_args(&mut self) -> Result<(CallArgs, usize)> {
        let types = if self.eat("::") {
            self.expect("<")?;
            self.sequence(">", Self::type_spelling)?
        } else {
            Vec::new()
        };
        self.expect("(")?;
        let mut max_h = 0usize;
        let values = self.sequence(")", |p| {
            let arg = p.argument()?;
            max_h = max_h.max(p.last_height);
            Ok(arg)
        })?;
        Ok((CallArgs { types, values }, max_h))
    }

    fn argument(&mut self) -> Result<Expr> {
        if self.current().kind == Kind::Identifier
            && self.tokens.get(self.at + 1).is_some_and(|t| t.text == ":")
        {
            let start = self.current().span;
            let name = self.name()?;
            self.expect(":")?;
            let value = self.expr(0)?;
            let h = self.last_height.saturating_add(1);
            self.check_node_build(h, start, size_of::<Expr>() + name.len())?;
            Ok(self.expression(
                start,
                ExprKind::NamedArgument {
                    name,
                    value: Box::new(value),
                },
            ))
        } else {
            self.expr(0)
        }
    }

    fn source_between(&self, start: usize) -> String {
        let start = self.tokens[start].offset;
        let end = self.tokens[self.at.saturating_sub(1)];
        self.source[start..end.offset + end.text.len()].to_owned()
    }

    fn cast_type(&mut self) -> Result<String> {
        let start = self.at;
        self.path()?;
        Ok(self.source_between(start))
    }

    fn type_spelling(&mut self) -> Result<String> {
        let start = self.at;
        self.nested(|parser| {
            if parser.eat("(") {
                parser.sequence(")", Self::type_spelling)?;
            } else if parser.eat("[") {
                parser.type_spelling()?;
                parser.expect("]")?;
            } else {
                parser.path()?;
                if parser.eat("<") {
                    parser.sequence(">", Self::type_spelling)?;
                }
            }
            Ok(parser.source_between(start))
        })
    }

    fn field(&mut self) -> Result<FieldDecl> {
        let start = self.current().span;
        let name = self.name()?;
        let ty = self.eat(":").then(|| self.type_spelling()).transpose()?;
        let default = self.eat("=").then(|| self.expr(0)).transpose()?;
        Ok(FieldDecl {
            name,
            ty,
            default,
            span: start.cover(self.previous()),
        })
    }

    fn import_tree(&mut self) -> Result<()> {
        self.nested(|parser| {
            parser.eat("::");
            if parser.eat("{") {
                parser.sequence("}", Self::import_tree)?;
            } else if !parser.eat("*") {
                parser.name()?;
                if parser.eat("::") {
                    parser.import_tree()?;
                } else if parser.eat("as") {
                    parser.name()?;
                }
            }
            Ok(())
        })
    }

    fn closure(&mut self) -> Result<(ExprKind, usize)> {
        let mut child_h = 0usize;
        let params = if self.eat("||") {
            Vec::new()
        } else {
            self.expect("|")?;
            self.sequence("|", |p| {
                let pat = p.binding_pattern()?;
                child_h = child_h.max(p.last_height);
                Ok(pat)
            })?
        };
        let body = if self.is("{") {
            let start = self.current().span;
            let block = self.block()?;
            let bh = self.last_height.saturating_add(1);
            self.check_node_build(bh, start, size_of::<Expr>())?;
            self.expression(start, ExprKind::Block(block))
        } else {
            self.expr(0)?
        };
        child_h = child_h.max(self.last_height);
        let h = child_h.saturating_add(1);
        self.check_node_build(h, body.span, size_of::<Expr>())?;
        Ok((
            ExprKind::Closure {
                params,
                body: Box::new(body),
            },
            h,
        ))
    }

    fn if_kind(&mut self) -> Result<(ExprKind, usize)> {
        let test_expr = self.expr(0)?;
        let mut child_h = self.last_height;
        let then = self.block()?;
        child_h = child_h.max(self.last_height);
        let otherwise = if self.eat("else") {
            let start = self.current().span;
            let (kind, oh) = if self.eat("if") {
                self.nested(Self::if_kind)?
            } else {
                let block = self.block()?;
                (ExprKind::Block(block), self.last_height.saturating_add(1))
            };
            self.check_node_build(oh, start, size_of::<Expr>())?;
            child_h = child_h.max(oh);
            Some(Box::new(self.expression(start, kind)))
        } else {
            None
        };
        let h = child_h.saturating_add(1);
        self.check_node_build(h, test_expr.span, size_of::<Expr>())?;
        Ok((
            ExprKind::If {
                test: Box::new(test_expr),
                then,
                otherwise,
            },
            h,
        ))
    }

    fn match_kind(&mut self) -> Result<(ExprKind, usize)> {
        let scrutinee = self.expr(0)?;
        let mut child_h = self.last_height;
        self.expect("{")?;
        let mut arms = Vec::new();
        while !self.eat("}") {
            let pattern = self.match_pattern()?;
            let mut arm_h = self.last_height;
            let guard = if self.eat("if") {
                let g = self.expr(0)?;
                arm_h = arm_h.max(self.last_height);
                Some(g)
            } else {
                None
            };
            self.expect("=>")?;
            let block = self.is("{");
            let value = if block {
                let start = self.current().span;
                let body = self.block()?;
                let bh = self.last_height.saturating_add(1);
                self.check_node_build(bh, start, size_of::<Expr>())?;
                self.expression(start, ExprKind::Block(body))
            } else {
                self.expr(0)?
            };
            arm_h = arm_h.max(self.last_height);
            child_h = child_h.max(arm_h.saturating_add(1));
            let can_omit_comma =
                block || matches!(value.kind, ExprKind::If { .. } | ExprKind::Match { .. });
            arms.push(MatchArm {
                pattern,
                guard,
                value,
            });
            if !self.eat(",") && !can_omit_comma {
                self.expect("}")?;
                break;
            }
        }
        let h = child_h.saturating_add(1);
        self.check_node_build(h, scrutinee.span, size_of::<Expr>())?;
        Ok((
            ExprKind::Match {
                value: Box::new(scrutinee),
                arms,
            },
            h,
        ))
    }

    fn binding_pattern(&mut self) -> Result<Pattern> {
        self.pattern(false)
    }

    fn match_pattern(&mut self) -> Result<Pattern> {
        self.eat("|");
        let first = self.pattern(true)?;
        let mut max_h = self.last_height;
        if !self.eat("|") {
            self.last_height = max_h;
            return Ok(first);
        }
        let start = first.span;
        let mut alternatives = vec![first];
        loop {
            alternatives.push(self.pattern(true)?);
            max_h = max_h.max(self.last_height);
            if !self.eat("|") {
                break;
            }
        }
        self.check_node_build(
            max_h.saturating_add(1),
            start,
            size_of::<Pattern>() + alternatives.len().saturating_mul(size_of::<Pattern>()),
        )?;
        Ok(Pattern {
            span: start.cover(self.previous()),
            kind: PatternKind::Or(alternatives),
        })
    }

    fn pattern(&mut self, matching: bool) -> Result<Pattern> {
        self.nested(|parser| {
            let token = parser.current();
            let (kind, height) = match token.text {
                "_" => {
                    parser.bump();
                    (PatternKind::Wildcard, 1)
                }
                "(" | "[" => {
                    let tuple = parser.bump().text == "(";
                    let end = if tuple { ")" } else { "]" };
                    let mut child_h = 0usize;
                    let values = parser.sequence(end, |p| {
                        let pat = if matching {
                            p.match_pattern()?
                        } else {
                            p.binding_pattern()?
                        };
                        child_h = child_h.max(p.last_height);
                        Ok(pat)
                    })?;
                    let kind = if tuple {
                        PatternKind::Tuple(values)
                    } else {
                        PatternKind::List(values)
                    };
                    (kind, child_h.saturating_add(1))
                }
                "None" | "true" | "false" if matching => {
                    (PatternKind::Literal(literal(parser.bump())?), 1)
                }
                "-" if matching => {
                    parser.bump();
                    let number = parser.bump();
                    if number.kind != Kind::Number {
                        return Err(Error::new(
                            ErrorKind::Syntax,
                            "expected a number after `-`",
                            number.span,
                        ));
                    }
                    (PatternKind::Literal(negative_number(number)?), 1)
                }
                _ if matching && matches!(token.kind, Kind::Number | Kind::String) => {
                    (PatternKind::Literal(literal(parser.bump())?), 1)
                }
                _ if matching => {
                    let path = parser.path()?;
                    let kind = match path.as_slice() {
                        [name] => PatternKind::Binding(name.clone()),
                        _ => PatternKind::Path(path),
                    };
                    (kind, 1)
                }
                _ => (PatternKind::Binding(parser.name()?), 1),
            };
            parser.check_node_build(height, token.span, size_of::<Pattern>())?;
            Ok(Pattern {
                span: token.span.cover(parser.previous()),
                kind,
            })
        })
    }

    fn block(&mut self) -> Result<Block> {
        self.expect("{")?;
        self.nested(|parser| parser.statements("}"))
    }

    fn statements(&mut self, end: &str) -> Result<Block> {
        let mut statements = Vec::new();
        let mut tail = None;
        let mut max_h = 1usize;
        while !self.is(end) && !self.is("") {
            let at = self.at;
            let start = self.current().span;
            match self.block_item(end) {
                Ok((kind, false)) => {
                    let h = self.last_height.saturating_add(1);
                    self.check_node_build(h, start, size_of::<Stmt>())?;
                    max_h = max_h.max(h);
                    statements.push(Stmt {
                        span: start.cover(self.previous()),
                        kind,
                    });
                }
                Ok((StmtKind::Expr(expr), true)) => {
                    let h = self.last_height.saturating_add(1);
                    self.check_node_build(h, start, size_of::<Stmt>())?;
                    max_h = max_h.max(h);
                    tail = Some(Box::new(expr));
                    break;
                }
                Ok((kind, true)) => {
                    let h = self.last_height.saturating_add(1);
                    self.check_node_build(h, start, size_of::<Stmt>())?;
                    max_h = max_h.max(h);
                    statements.push(Stmt {
                        span: start.cover(self.previous()),
                        kind,
                    });
                }
                Err(error) => {
                    match self.errors.as_deref_mut() {
                        Some(errors) => errors.push(error),
                        None => return Err(error),
                    }
                    self.recover_statement(at, end);
                }
            }
        }
        self.expect(end)?;
        self.last_height = max_h;
        Ok(Block { statements, tail })
    }

    fn block_item(&mut self, end: &str) -> Result<(StmtKind, bool)> {
        if let Some(kind) = self.statement_kind()? {
            if matches!(kind, StmtKind::For { .. } | StmtKind::While { .. }) {
                self.eat(";");
            } else {
                self.expect(";")?;
            }
            return Ok((kind, false));
        }

        let expr = self.expr(0)?;
        let block_expr = matches!(expr.kind, ExprKind::If { .. } | ExprKind::Match { .. });
        let kind = self.assignment(expr)?;
        if self.eat(";") {
            return Ok((kind, false));
        }
        if matches!(kind, StmtKind::Expr(_)) && (block_expr || self.is(end)) {
            return Ok((kind, self.is(end)));
        }
        Err(self.error("expected `;` after statement"))
    }

    fn recover_statement(&mut self, start: usize, end: &str) {
        let mut at = start;
        let mut braces = 0usize;
        while self.tokens[at].kind != Kind::End {
            match self.tokens[at].text {
                "{" => braces += 1,
                "}" if braces > 0 => braces -= 1,
                marker if marker == end => break,
                ";" if braces == 0 => {
                    at += 1;
                    break;
                }
                "let" | "for" | "while" | "break" | "continue"
                    if braces == 0 && at > start && at >= self.at =>
                {
                    break;
                }
                _ => {}
            }
            at += 1;
        }
        self.at = at;
    }

    fn statement_kind(&mut self) -> Result<Option<StmtKind>> {
        let kind = match self.current().text {
            "let" => {
                self.bump();
                self.let_kind()?
            }
            "for" => {
                self.bump();
                let pattern = self.binding_pattern()?;
                let pat_h = self.last_height;
                self.expect("in")?;
                let iterable = self.expr(0)?;
                let iter_h = self.last_height;
                let body = self.block()?;
                self.last_height = pat_h.max(iter_h).max(self.last_height);
                StmtKind::For {
                    pattern,
                    iterable,
                    body,
                }
            }
            "while" => {
                self.bump();
                let test = self.expr(0)?;
                let test_h = self.last_height;
                let body = self.block()?;
                self.last_height = test_h.max(self.last_height);
                StmtKind::While { test, body }
            }
            "break" => {
                self.bump();
                self.last_height = 0;
                StmtKind::Break
            }
            "continue" => {
                self.bump();
                self.last_height = 0;
                StmtKind::Continue
            }
            _ => return Ok(None),
        };
        Ok(Some(kind))
    }

    fn let_kind(&mut self) -> Result<StmtKind> {
        let mutable = self.eat("mut");
        let pattern = self.binding_pattern()?;
        let pat_h = self.last_height;
        let ty = self.eat(":").then(|| self.type_spelling()).transpose()?;
        self.expect("=")?;
        let value = self.expr(0)?;
        self.last_height = pat_h.max(self.last_height);
        Ok(StmtKind::Let {
            pattern,
            mutable,
            ty,
            value,
        })
    }

    fn assignment(&mut self, target: Expr) -> Result<StmtKind> {
        let target_h = self.last_height;
        let op = match self.current().text {
            "=" => AssignOp::Set,
            "+=" => AssignOp::Add,
            "-=" => AssignOp::Sub,
            "*=" => AssignOp::Mul,
            "/=" => AssignOp::Div,
            "%=" => AssignOp::Rem,
            "^=" => AssignOp::Xor,
            _ => {
                self.last_height = target_h;
                return Ok(StmtKind::Expr(target));
            }
        };
        if !assignable(&target) {
            return Err(Error::new(
                ErrorKind::Syntax,
                "invalid assignment target",
                target.span,
            ));
        }
        self.bump();
        let value = self.expr(0)?;
        self.last_height = target_h.max(self.last_height);
        Ok(StmtKind::Assign { target, op, value })
    }
}

fn assignable(target: &Expr) -> bool {
    match &target.kind {
        ExprKind::Path(path) => path.len() == 1,
        ExprKind::Index {
            receiver,
            optional: false,
            ..
        }
        | ExprKind::Field {
            receiver,
            optional: false,
            ..
        } => assignable(receiver),
        _ => false,
    }
}

fn infix(symbol: &str) -> Option<(BinaryOp, u8, bool)> {
    use BinaryOp::*;
    let (op, precedence) = match symbol {
        "??" => (Coalesce, 2),
        "||" => (Or, 3),
        "&&" => (And, 4),
        "==" => (Eq, 5),
        "!=" => (Ne, 5),
        "<" => (Lt, 5),
        "<=" => (Le, 5),
        ">" => (Gt, 5),
        ">=" => (Ge, 5),
        "^" => (Xor, 6),
        "+" => (Add, 7),
        "-" => (Sub, 7),
        "*" => (Mul, 8),
        "/" => (Div, 8),
        "%" => (Rem, 8),
        _ => return None,
    };
    Some((op, precedence, symbol == "??"))
}

fn name(spelling: &str) -> String {
    spelling.strip_prefix("r#").unwrap_or(spelling).to_owned()
}

fn integer_magnitude(text: &str) -> Option<u64> {
    let text = text.replace('_', "");
    let (digits, radix) = match text.as_bytes() {
        [b'0', b'x', ..] => (&text[2..], 16),
        [b'0', b'o', ..] => (&text[2..], 8),
        [b'0', b'b', ..] => (&text[2..], 2),
        _ => (text.as_str(), 10),
    };
    u64::from_str_radix(digits, radix).ok()
}

fn literal(token: Token<'_>) -> Result<Literal> {
    let value = match token.kind {
        Kind::String => return Ok(Literal::String(decode(token)?)),
        Kind::Identifier if token.text == "None" => Some(Literal::Null),
        Kind::Identifier => token.text.parse().ok().map(Literal::Bool),
        Kind::Number
            if !["0x", "0o", "0b"]
                .iter()
                .any(|prefix| token.text.starts_with(prefix))
                && token.text.contains(['.', 'e', 'E']) =>
        {
            token
                .text
                .replace('_', "")
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(Literal::Float)
        }
        Kind::Number => integer_magnitude(token.text)
            .and_then(|n| i64::try_from(n).ok())
            .map(Literal::Int),
        _ => None,
    };
    value.ok_or_else(|| {
        Error::new(
            ErrorKind::Syntax,
            "invalid or out-of-range literal",
            token.span,
        )
    })
}

fn negative_number(token: Token<'_>) -> Result<Literal> {
    if integer_magnitude(token.text) == Some(i64::MAX as u64 + 1) {
        return Ok(Literal::Int(i64::MIN));
    }
    match literal(token)? {
        Literal::Int(value) => Ok(Literal::Int(-value)),
        Literal::Float(value) => Ok(Literal::Float(-value)),
        _ => Err(Error::new(
            ErrorKind::Syntax,
            "expected a number",
            token.span,
        )),
    }
}

fn decode(token: Token<'_>) -> Result<String> {
    let invalid = || Error::new(ErrorKind::Syntax, "invalid string escape", token.span);
    let mut chars = token.text[1..token.text.len() - 1].chars();
    let mut decoded = String::new();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            decoded.push(ch);
            continue;
        }
        decoded.push(match chars.next().ok_or_else(invalid)? {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '0' => '\0',
            ch @ ('\\' | '\'' | '"') => ch,
            'x' => {
                let high = chars
                    .next()
                    .and_then(|ch| ch.to_digit(16))
                    .ok_or_else(invalid)?;
                let low = chars
                    .next()
                    .and_then(|ch| ch.to_digit(16))
                    .ok_or_else(invalid)?;
                char::from_u32(high * 16 + low)
                    .filter(char::is_ascii)
                    .ok_or_else(invalid)?
            }
            'u' if chars.next() == Some('{') => {
                let mut digits = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(ch) if ch.is_ascii_hexdigit() && digits.len() < 6 => digits.push(ch),
                        Some('_') if !digits.is_empty() => {}
                        _ => return Err(invalid()),
                    }
                }
                u32::from_str_radix(&digits, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or_else(invalid)?
            }
            _ => return Err(invalid()),
        });
    }
    Ok(decoded)
}
