//! Recovering parser for Blade template structure.

use crate::{
    ast::*,
    compile::MAX_GENERATED_SOURCE_BYTES,
    engine::RenderBudget,
    error::{Error, ErrorKind, LimitDiagnostic, Result, echo_source_limit},
    extend::EchoSource,
    lexer::{self, DirectiveTable, Mode, Tag, Token, TokenKind},
    span::{EchoSpans, FileId, Span},
    syntax,
};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// A partial syntax tree and all diagnostics encountered while parsing it.
#[derive(Debug)]
pub struct Parsed {
    /// Successfully parsed portions of the template.
    pub template: Template,
    /// Diagnostics in source order.
    pub errors: Vec<Error>,
}

/// Lexes and parses a Rust Blade source.
pub fn parse(file: FileId, source: &str, directives: &DirectiveTable) -> Parsed {
    parse_with_echo_sources(file, source, directives, EchoOptions::default()).0
}

/// Parses template-mode lexer tokens for the given source, keeping lexer diagnostics.
pub fn parse_tokens(file: FileId, source: &str, tokens: &[Token], errors: Vec<Error>) -> Parsed {
    parse_tokens_with_echo_sources(file, source, tokens, errors, EchoOptions::default()).0
}

#[derive(Clone, Copy, Default)]
pub(crate) struct EchoOptions<'a> {
    pub(crate) memo: Option<&'a EchoMemo>,
    pub(crate) callbacks: &'a [EchoSource],
    pub(crate) budget: Option<&'a RenderBudget>,
}

pub(crate) type EchoMemo = RefCell<HashMap<Span, Expr>>;

pub(crate) fn parse_with_echo_sources(
    file: FileId,
    source: &str,
    directives: &DirectiveTable,
    echo: EchoOptions<'_>,
) -> (Parsed, Option<Arc<EchoSpans>>) {
    let lexed = lexer::lex(file, source, directives, Mode::Template);
    let prepared = parse_prepared(
        file,
        source,
        &lexed.tokens,
        lexed.errors,
        echo,
        false,
        Some(&directives.compile_config),
    );
    (prepared.parsed, prepared.echo_spans)
}

pub(crate) fn parse_tokens_with_echo_sources(
    file: FileId,
    source: &str,
    tokens: &[Token],
    errors: Vec<Error>,
    echo: EchoOptions<'_>,
) -> (Parsed, Option<Arc<EchoSpans>>) {
    let prepared = parse_prepared(file, source, tokens, errors, echo, false, None);
    (prepared.parsed, prepared.echo_spans)
}

pub(crate) type StructuralSites = std::collections::HashMap<Span, Boundaries>;
pub(crate) type ComponentSourceNames = std::collections::HashMap<Span, Box<str>>;

pub(crate) struct PreparedParse {
    pub parsed: Parsed,
    pub echo_spans: Option<Arc<EchoSpans>>,
    pub sites: StructuralSites,
    pub component_source_names: ComponentSourceNames,
}

#[derive(Debug)]
pub(crate) struct Boundaries {
    pub opener: usize,
    pub closer: Option<usize>,
    pub transition: Option<usize>,
    pub end_token: usize,
}

pub(crate) fn parse_prepared(
    file: FileId,
    source: &str,
    tokens: &[Token],
    errors: Vec<Error>,
    echo: EchoOptions<'_>,
    structural: bool,
    compile_config: Option<&crate::loader::CompileConfig>,
) -> PreparedParse {
    let eof = u32::try_from(source.len()).unwrap_or(u32::MAX);
    let span = Span::new(file, 0, eof);
    let lex_error_offsets = errors
        .iter()
        .filter(|error| error.kind == ErrorKind::Lex)
        .filter_map(|error| error.span)
        .map(|span| (span.file, span.start))
        .collect();
    let mut parser = Parser {
        source,
        tokens,
        at: 0,
        prev_non_comment: None,
        curr_non_comment: None,
        stops: Vec::new(),
        errors,
        lex_error_offsets,
        echo_sources: EchoTransforms {
            options: echo,
            ..Default::default()
        },
        eof: Span::new(file, eof, eof),
        structural,
        compile_config,
        preserve_slots: false,
        boundaries: None,
        sites: StructuralSites::new(),
        component_source_names: ComponentSourceNames::new(),
        restricted: None,
        last_height: 0,
    };
    let nodes = parser.nodes_with_prefix_inner(Vec::new(), None, None);
    parser
        .errors
        .sort_by_key(|error| error.span.map(|span| span.start));
    PreparedParse {
        parsed: Parsed {
            template: Template { span, nodes },
            errors: parser.errors,
        },
        echo_spans: parser.echo_sources.spans.shared(),
        sites: parser.sites,
        component_source_names: parser.component_source_names,
    }
}

pub(crate) fn parse_restricted(
    file: FileId,
    source: &str,
    tokens: &[Token],
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<Template, crate::restricted::diag::RestrictedFailure> {
    let eof = u32::try_from(source.len()).unwrap_or(u32::MAX);
    let span = Span::new(file, 0, eof);
    let mut parser = Parser {
        source,
        tokens,
        at: 0,
        prev_non_comment: None,
        curr_non_comment: None,
        stops: Vec::new(),
        errors: Vec::new(),
        lex_error_offsets: HashSet::new(),
        echo_sources: EchoTransforms::default(),
        eof: Span::new(file, eof, eof),
        structural: false,
        compile_config: None,
        preserve_slots: false,
        boundaries: None,
        sites: StructuralSites::new(),
        component_source_names: ComponentSourceNames::new(),
        restricted: Some(meter),
        last_height: 0,
    };
    let nodes = parser.nodes_with_prefix_inner(Vec::new(), None, None);
    drop(parser);
    if let Some(failure) = meter.failure {
        return Err(failure);
    }
    Ok(Template { span, nodes })
}

#[derive(Clone)]
enum Stop {
    Directive(DirectiveName),
    EmptyBranch,
    Tag(String),
    NamespaceTag(String),
}

impl From<DirectiveName> for Stop {
    fn from(name: DirectiveName) -> Self {
        Self::Directive(name)
    }
}

impl Stop {
    fn matches(&self, token: &Token, source: &str) -> bool {
        match (self, &token.kind) {
            (Self::EmptyBranch, TokenKind::Directive(D::Empty, None)) => true,
            (Self::Directive(expected), TokenKind::Directive(actual, _)) => expected == actual,
            (Self::Tag(expected), TokenKind::Tag(tag)) => {
                tag.closing
                    && tag.source_namespace_name(source, token.span).is_none()
                    && (tag.name == *expected
                        || (tag.name == "slot" && expected.starts_with("slot:")))
            }
            (Self::NamespaceTag(expected), TokenKind::Tag(tag)) => {
                tag.closing
                    && tag.source_namespace_name(source, token.span).as_deref()
                        == Some(expected.as_str())
            }
            _ => false,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Directive(name) => format!("@{}", name.spelling()),
            Self::EmptyBranch => "@empty".into(),
            Self::Tag(name) => format!("</x-{name}>"),
            Self::NamespaceTag(name) => format!("</{name}>"),
        }
    }
}

use DirectiveName as D;

struct Parser<'a, 'r> {
    source: &'a str,
    tokens: &'a [Token],
    at: usize,
    prev_non_comment: Option<(bool, bool)>,
    curr_non_comment: Option<(bool, bool)>,
    stops: Vec<Vec<Stop>>,
    errors: Vec<Error>,
    lex_error_offsets: HashSet<(FileId, u32)>,
    echo_sources: EchoTransforms<'a>,
    eof: Span,
    structural: bool,
    compile_config: Option<&'a crate::loader::CompileConfig>,
    preserve_slots: bool,
    boundaries: Option<Boundaries>,
    sites: StructuralSites,
    component_source_names: ComponentSourceNames,
    restricted: Option<&'r mut crate::restricted::budget::CompileMeter>,
    last_height: usize,
}

const MAX_TEMPLATE_DEPTH: usize = 96;

fn accepts_stop_args(name: &D) -> bool {
    matches!(
        name,
        D::Elseif
            | D::Case
            | D::ElsePushIf
            | D::ElsePush
            | D::Elseauth
            | D::Elseguest
            | D::Elsecan
            | D::Elsecannot
            | D::Elsecanany
            | D::ElseCondition(_)
    )
}

impl<'a> Parser<'a, '_> {
    #[inline]
    fn restricted_failed(&self) -> bool {
        self.restricted
            .as_deref()
            .is_some_and(|meter| meter.failed())
    }

    fn current(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn previous(&self) -> Span {
        self.at
            .checked_sub(1)
            .and_then(|at| self.tokens.get(at))
            .map_or(self.eof, |token| token.span)
    }

    fn advance(&mut self) -> Option<Token> {
        let token = self.current()?.clone();
        self.prev_non_comment = self.curr_non_comment;
        if !matches!(token.kind, TokenKind::Comment) {
            let is_closing_slot =
                matches!(&token.kind, TokenKind::Tag(tag) if tag.closing && tag.is_slot());
            self.curr_non_comment = Some((token.consumes_newline, is_closing_slot));
        }
        self.at += 1;
        Some(token)
    }

    fn text(&self, span: Span) -> &'a str {
        span.slice(self.source).unwrap_or_default()
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.fail_syntax(
                ErrorKind::Parse,
                "restricted.parse-error",
                span.start,
                Some(span),
            );
            return;
        }
        self.errors
            .push(Error::new(ErrorKind::Parse, message, span));
    }

    fn restricted_parse_fail(&mut self, code: &'static str, span: Span) {
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.fail_syntax(ErrorKind::Parse, code, span.start, Some(span));
        }
    }

    fn record<T>(&mut self, value: Result<T>) -> Option<T> {
        match value {
            Ok(value) => Some(value),
            Err(error) => {
                if let Some(meter) = self.restricted.as_deref_mut() {
                    let offset = error.span.map(|s| s.start).unwrap_or(0);
                    meter.fail_syntax(error.kind, "restricted.syntax-error", offset, error.span);
                    return None;
                }
                self.errors.push(error);
                None
            }
        }
    }

    #[inline(never)]
    fn enter_restricted_block(&mut self, offset: u32) -> bool {
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.enter_template_depth(offset).is_ok()
        } else {
            true
        }
    }

    #[inline(never)]
    fn leave_restricted_block(&mut self) {
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.leave_template_depth();
        }
    }

    #[inline(never)]
    fn charge_restricted_step(&mut self, offset: u32) -> bool {
        let depth = self.stops.len().max(1);
        if let Some(meter) = self.restricted.as_deref_mut() {
            !meter.failed() && meter.charge_work(depth, Some(offset)).is_ok()
        } else {
            true
        }
    }

    #[inline(never)]
    fn charge_restricted_space(&mut self, offset: u32) -> bool {
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.check_height(1, offset).is_ok()
                && meter.charge_ast_node(offset, size_of::<Node>() + 1).is_ok()
        } else {
            true
        }
    }

    fn nodes(&mut self, stops: Vec<Stop>, opening: Span) -> Vec<Node> {
        self.nodes_with_prefix_inner(stops, None, Some(opening.start))
    }

    fn nodes_with_prefix_inner(
        &mut self,
        stops: Vec<Stop>,
        prefix: Option<Node>,
        nested_offset: Option<u32>,
    ) -> Vec<Node> {
        if let Some(offset) = nested_offset
            && self.restricted.is_some()
            && !self.enter_restricted_block(offset)
        {
            self.last_height = 0;
            return Vec::new();
        }
        let mut nodes: Vec<_> = prefix.into_iter().collect();
        let mut max_height = usize::from(!nodes.is_empty());
        self.stops.push(stops);
        while let Some(token_start) = self.current().map(|token| token.span.start) {
            if self.restricted.is_some() && !self.charge_restricted_step(token_start) {
                break;
            }
            if let Some(token) = self.current()
                && self.at_stop(token)
            {
                break;
            }
            let Some(token) = self.advance() else { break };
            if self.restricted.is_none()
                && self.stops.len() >= MAX_TEMPLATE_DEPTH
                && opens_block(&token.kind)
            {
                self.error(token.span, "template nesting limit exceeded");
                continue;
            }

            let pad_slot = !self.preserve_slots
                && matches!(&token.kind, TokenKind::Tag(tag) if !tag.closing && tag.is_slot());
            if pad_slot {
                if self.restricted.is_some() && !self.charge_restricted_space(token.span.start) {
                    break;
                }
                max_height = max_height.max(1);
                nodes.push(space(token.span.file, token.span.start));
            }
            let previous = self.boundaries.take();
            if self.structural && matches!(token.kind, TokenKind::Directive(..) | TokenKind::Tag(_))
            {
                self.boundaries = Some(Boundaries {
                    opener: self.at - 1,
                    closer: None,
                    transition: None,
                    end_token: self.at - 1,
                });
            }
            self.last_height = 0;
            if let Some(node) = self.node(token) {
                let node_height = self.last_height.max(1);
                if let Some(boundaries) = self.boundaries.take() {
                    let prior = self.sites.insert(node.span, boundaries);
                    debug_assert!(prior.is_none(), "duplicate prepared structural site");
                }
                let trailing_pos = (!self.preserve_slots
                    && matches!(
                        &node.kind,
                        NodeKind::Slot(Slot {
                            self_closing: true,
                            ..
                        })
                    ))
                .then_some((node.span.file, node.span.end));
                max_height = max_height.max(node_height);
                nodes.push(node);
                if let Some((file, end)) = trailing_pos {
                    if self.restricted.is_some() && !self.charge_restricted_space(end) {
                        self.boundaries = previous;
                        break;
                    }
                    nodes.push(space(file, end));
                }
            }
            self.boundaries = previous;
            if self.restricted_failed() {
                break;
            }
        }
        self.stops.pop();
        if nested_offset.is_some() && self.restricted.is_some() {
            self.leave_restricted_block();
        }
        self.last_height = max_height;
        nodes
    }

    fn at_stop(&self, token: &Token) -> bool {
        self.stops
            .iter()
            .rev()
            .flatten()
            .any(|stop| stop.matches(token, self.source))
    }

    fn matches(&self, stop: &Stop) -> bool {
        self.current()
            .is_some_and(|token| stop.matches(token, self.source))
    }

    fn end(&mut self, stops: &[Stop], opening: Span) -> Option<Token> {
        if self.restricted_failed() {
            return None;
        }
        let offset = self.current().map_or(self.eof.start, |t| t.span.start);
        if let Some(meter) = self.restricted.as_deref_mut()
            && meter.charge_work(stops.len().max(1), Some(offset)).is_err()
        {
            return None;
        }
        if stops.iter().any(|stop| self.matches(stop)) {
            let at = self.at;
            let token = self.advance();
            if let Some(Token {
                kind: TokenKind::Directive(ref name, Some(arg_span)),
                ..
            }) = token
                && self.restricted.is_some()
                && !accepts_stop_args(name)
            {
                self.restricted_parse_fail("restricted.unexpected-directive-args", arg_span);
                return None;
            }
            // The final consumed directive is a terminator even when it
            // normally emits no marker. Livewire can classify its arguments.
            if let Some(site) = &mut self.boundaries {
                site.end_token = at;
                if matches!(
                    token.as_ref().map(|token| &token.kind),
                    Some(TokenKind::Directive(..))
                ) {
                    site.closer = Some(at);
                }
            }
            return token;
        }
        let span = self.current().map_or(self.eof, |token| token.span);
        if self.restricted.is_some() {
            self.restricted_parse_fail("restricted.unclosed-block", span);
            return None;
        }
        let expected = stops
            .iter()
            .map(Stop::label)
            .collect::<Vec<_>>()
            .join(" or ");
        self.errors.push(
            Error::new(ErrorKind::Parse, format!("expected {expected}"), span)
                .with_help(format!("unclosed block starts at byte {}", opening.start)),
        );
        None
    }

    fn node(&mut self, token: Token) -> Option<Node> {
        let mut span = token.span;
        let after_token = self.at;
        let mut component_source_name = None;
        let kind = match token.kind {
            TokenKind::Directive(name, args) => self.directive(span, name, args)?,
            TokenKind::Tag(tag) if !tag.closing => {
                if self.restricted.is_none()
                    && !tag.is_slot()
                    && let Some(source_name) = tag.source_name(self.source, span)
                    && source_name.strip_prefix("x-") != Some(tag.name.as_str())
                {
                    component_source_name = Some(source_name.into_owned().into_boxed_str());
                }
                self.tag(span, tag)?
            }
            other => return self.node_leaf(span, other),
        };
        if self.restricted_failed() {
            return None;
        }
        if self.at != after_token {
            span = span.cover(self.previous());
        }
        let height = self.last_height;
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.check_height(height, span.start).ok()?;
            meter.charge_ast_node(span.start, size_of::<Node>()).ok()?;
        }
        if let Some(source_name) = component_source_name
            && matches!(kind, NodeKind::Component(_))
        {
            self.component_source_names.insert(span, source_name);
        }
        Some(Node { span, kind })
    }

    #[inline(never)]
    fn node_leaf(&mut self, mut span: Span, token_kind: TokenKind) -> Option<Node> {
        let kind = match token_kind {
            TokenKind::Text => {
                if self
                    .prev_non_comment
                    .is_some_and(|(consumes_newline, is_closing_slot)| {
                        consumes_newline && !(self.preserve_slots && is_closing_slot)
                    })
                {
                    span.start += lexer::newline_len(self.text(span).as_bytes()) as u32;
                }
                if span.start == span.end {
                    return None;
                }
                let text = self.text(span);
                let len = text.len();
                if let Some(meter) = self.restricted.as_deref_mut() {
                    meter.check_height(1, span.start).ok()?;
                    meter
                        .charge_ast_node(span.start, size_of::<Node>().saturating_add(len))
                        .ok()?;
                }
                self.last_height = 1;
                return Some(Node {
                    span,
                    kind: NodeKind::Text(text.to_owned()),
                });
            }
            TokenKind::Comment => {
                self.last_height = 1;
                NodeKind::Comment
            }
            TokenKind::Escaped { head, arguments } => {
                let head_text = self.text(head);
                let arg_text = arguments.map(|a| self.text(a)).unwrap_or("");
                let total = head_text.len().saturating_add(arg_text.len());
                if let Some(meter) = self.restricted.as_deref_mut() {
                    meter.check_height(1, span.start).ok()?;
                    meter
                        .charge_ast_node(span.start, size_of::<Node>().saturating_add(total))
                        .ok()?;
                }
                let mut text = String::with_capacity(total);
                text.push_str(head_text);
                text.push_str(arg_text);
                self.last_height = 1;
                return Some(Node {
                    span,
                    kind: NodeKind::Text(text),
                });
            }
            TokenKind::Verbatim(body) => {
                let body_text = self.text(body);
                let len = body_text.len();
                if let Some(meter) = self.restricted.as_deref_mut() {
                    meter.check_height(1, span.start).ok()?;
                    meter
                        .charge_ast_node(span.start, size_of::<Node>().saturating_add(len))
                        .ok()?;
                }
                self.last_height = 1;
                return Some(Node {
                    span,
                    kind: NodeKind::Text(body_text.to_owned()),
                });
            }
            TokenKind::Code(body) => {
                if let Some(meter) = self.restricted.as_deref_mut() {
                    let (statements, body_h) =
                        syntax::parse_code_restricted(self.source, body, meter).ok()?;
                    self.last_height = 1 + body_h;
                    NodeKind::Code(statements)
                } else {
                    let (statements, errors) = syntax::parse_code(self.source, body);
                    self.errors.extend(errors);
                    self.last_height = 1;
                    NodeKind::Code(statements)
                }
            }
            TokenKind::Php(_) | TokenKind::RawPhp(_) => {
                self.php_error(span);
                return None;
            }
            TokenKind::Echo(kind, body) => {
                if let Some(meter) = self.restricted.as_deref_mut() {
                    let (expression, expr_h) =
                        syntax::parse_echo_expression_restricted(self.source, body, meter).ok()?;
                    self.last_height = 1 + expr_h;
                    NodeKind::Echo(kind, expression)
                } else {
                    let expression = self.echo_sources.expression(self.source, kind, body);
                    self.last_height = 1;
                    NodeKind::Echo(kind, self.record(expression)?)
                }
            }
            TokenKind::Tag(tag) => {
                if self.restricted.is_some() {
                    self.restricted_parse_fail("restricted.unexpected-closing-tag", span);
                    return None;
                }
                let name = tag
                    .source_namespace_name(self.source, span)
                    .map_or_else(|| format!("x-{}", tag.name), std::borrow::Cow::into_owned);
                self.error(span, format!("unexpected closing tag </{name}>"));
                return None;
            }
            TokenKind::Directive(..) => unreachable!(),
        };
        if self.restricted_failed() {
            return None;
        }
        let height = self.last_height;
        if let Some(meter) = self.restricted.as_deref_mut() {
            meter.check_height(height, span.start).ok()?;
            meter.charge_ast_node(span.start, size_of::<Node>()).ok()?;
        }
        Some(Node { span, kind })
    }

    fn php_error(&mut self, span: Span) {
        if self.restricted.is_some() {
            self.restricted_parse_fail("restricted.php-unsupported", span);
            return;
        }
        self.errors.push(
            Error::new(ErrorKind::Parse, "PHP is not supported in Rust Blade", span)
                .with_help("use @code for Rust statements or migrate the PHP Blade source"),
        );
    }

    fn arguments(&mut self, args: Option<Span>) -> Option<Vec<Expr>> {
        match args {
            None => {
                self.last_height = 0;
                Some(Vec::new())
            }
            Some(span) => {
                if let Some(meter) = self.restricted.as_deref_mut() {
                    let (exprs, h) =
                        syntax::parse_arguments_restricted(self.source, span, meter).ok()?;
                    self.last_height = h;
                    Some(exprs)
                } else {
                    self.last_height = 1;
                    self.record(syntax::parse_arguments(self.source, span))
                }
            }
        }
    }

    fn labeled_arguments(&mut self, args: Option<Span>) -> Vec<Expr> {
        args.and_then(|span| self.record(syntax::parse_labeled_arguments(self.source, span)))
            .unwrap_or_default()
    }

    fn required(&mut self, args: Option<Span>, opening: Span) -> Option<Span> {
        if args.is_none() {
            let at = Span::new(opening.file, opening.end, opening.end);
            if self.restricted.is_some() {
                self.restricted_parse_fail("restricted.missing-directive-args", at);
                return None;
            }
            let mut end = opening.end;
            loop {
                let rest = self.source.as_bytes().get(end as usize..).unwrap_or(&[]);
                if rest
                    .first()
                    .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
                {
                    end += 1;
                } else if rest.starts_with(b"{{--")
                    && let Some(close) = self.source[end as usize + 4..].find("--}}")
                {
                    end += (close + 8) as u32;
                } else {
                    break;
                }
            }
            let lex_error = self.source.as_bytes().get(end as usize) == Some(&b'(')
                && self.lex_error_offsets.contains(&(at.file, end));
            if !lex_error {
                self.error(at, "expected directive arguments");
            }
        }
        args
    }

    fn directive(&mut self, span: Span, name: D, raw: Option<Span>) -> Option<NodeKind> {
        if let Some((test, branch, end, bounds)) = condition(&name, raw.is_some()) {
            return self.conditional(span, raw, test, branch, end, bounds);
        }
        if let Some((kind, end, bounds)) = block(&name, raw.map(|span| self.text(span))) {
            return self.block(span, raw, kind, end, bounds);
        }
        match name {
            D::Foreach | D::Forelse | D::For => self.iteration(span, raw, name),
            D::Section => self.section(span, raw),
            D::Switch => self.switch(span, raw),
            D::PushIf => self.push_if(span, raw),
            other => self.directive_other(span, other, raw),
        }
    }

    #[inline(never)]
    fn directive_other(&mut self, span: Span, name: D, raw: Option<Span>) -> Option<NodeKind> {
        if let Some((kind, bounds)) = inline(&name) {
            let (args, arg_h) = if matches!(kind, InlineKind::Custom(_)) {
                (self.labeled_arguments(raw), 1)
            } else if bounds == (0, 0) {
                (Vec::new(), 0)
            } else {
                let args = self.operands(span, raw, bounds);
                (args, self.last_height)
            };
            if self.restricted_failed() {
                return None;
            }
            self.last_height = 1 + arg_h;
            return Some(NodeKind::Inline {
                kind,
                args,
                raw_args: raw,
            });
        }

        match name {
            D::CustomBlock(name, end) => {
                let args = self.labeled_arguments(raw);
                let stops = vec![D::EndCustomBlock(end).into()];
                let body = self.nodes(stops.clone(), span);
                let body_h = self.last_height;
                if let Some(Token {
                    kind: TokenKind::Directive(_, Some(args)),
                    ..
                }) = self.end(&stops, span)
                {
                    self.error(args, "block closing directive does not accept arguments");
                }
                self.last_height = 1 + body_h;
                Some(NodeKind::Block {
                    kind: BlockKind::Custom(name),
                    args,
                    body,
                })
            }
            D::RegionOpen(kind, close) => {
                let args = self.labeled_arguments(raw);
                let stops = vec![D::RegionClose(close).into()];
                let body = self.nodes(stops.clone(), span);
                let body_h = self.last_height;
                let end = self.end(&stops, span)?;
                if let TokenKind::Directive(_, Some(args)) = end.kind {
                    self.error(args, "region closer does not accept arguments");
                }
                self.last_height = 1 + body_h;
                Some(NodeKind::Region(RegionNode {
                    kind,
                    opener: span,
                    closer: end.span,
                    args: args.into(),
                    body: body.into(),
                }))
            }
            D::ClosureOpen(kind, close) => {
                let stops = vec![D::ClosureClose(close).into()];
                let body = self.nodes(stops.clone(), span);
                let body_h = self.last_height;
                let end = self.end(&stops, span)?;
                self.last_height = 1 + body_h;
                Some(NodeKind::Region(RegionNode {
                    kind,
                    opener: span,
                    closer: end.span,
                    args: Default::default(),
                    body: body.into(),
                }))
            }
            D::Switch => self.switch(span, raw),
            D::Foreach | D::Forelse | D::For => self.iteration(span, raw, name),
            D::While => {
                let test = self.expression(span, raw);
                let test_h = self.last_height;
                let body = self.body(span, D::Endwhile);
                let body_h = self.last_height;
                self.last_height = 1 + test_h.max(body_h);
                Some(NodeKind::While { test: test?, body })
            }
            D::Let | D::Code => {
                let args = self.required(raw, span)?;
                if let Some(meter) = self.restricted.as_deref_mut() {
                    let (stmt, stmt_h) = if name == D::Let {
                        syntax::parse_binding_restricted(self.source, args, meter).ok()?
                    } else {
                        syntax::parse_statement_restricted(self.source, args, meter).ok()?
                    };
                    self.last_height = 1 + stmt_h;
                    return Some(NodeKind::Code(vec![stmt]));
                }
                let parse = if name == D::Let {
                    syntax::parse_binding
                } else {
                    syntax::parse_statement
                };
                self.last_height = 1;
                Some(NodeKind::Code(vec![self.record(parse(self.source, args))?]))
            }
            D::Props | D::Aware => {
                let args = self.required(raw, span)?;
                let (fields, field_h) = if let Some(meter) = self.restricted.as_deref_mut() {
                    syntax::parse_fields_restricted(self.source, args, meter).ok()?
                } else {
                    (self.record(syntax::parse_fields(self.source, args))?, 1)
                };
                self.last_height = 1 + field_h;
                Some(if name == D::Props {
                    NodeKind::Props(fields)
                } else {
                    NodeKind::Aware(fields)
                })
            }
            D::Inject => {
                let args = self.required(raw, span)?;
                let (field, field_h) = if let Some(meter) = self.restricted.as_deref_mut() {
                    syntax::parse_injection_restricted(self.source, args, meter).ok()?
                } else {
                    (self.record(syntax::parse_injection(self.source, args))?, 1)
                };
                self.last_height = 1 + field_h;
                Some(NodeKind::Inject(field))
            }
            D::Use => {
                let args = self.required(raw, span)?;
                let import = if let Some(meter) = self.restricted.as_deref_mut() {
                    syntax::parse_import_restricted(self.source, args, meter).ok()?
                } else {
                    self.record(syntax::parse_import(self.source, args))?
                };
                self.last_height = 1;
                Some(NodeKind::Use(import))
            }
            D::Section => self.section(span, raw),
            D::PushIf => self.push_if(span, raw),
            D::Php => {
                self.php_error(span);
                None
            }
            D::Verbatim => {
                if self.restricted.is_some() {
                    self.restricted_parse_fail("restricted.unclosed-verbatim", span);
                } else {
                    self.error(span, "unclosed @verbatim block");
                }
                None
            }
            _ => {
                if self.restricted.is_some() {
                    self.restricted_parse_fail("restricted.unexpected-directive", span);
                } else {
                    self.error(span, format!("unexpected directive @{}", name.spelling()));
                }
                None
            }
        }
    }

    fn operands(&mut self, opening: Span, raw: Option<Span>, bounds: Bounds) -> Vec<Expr> {
        let (minimum, maximum) = bounds;
        if maximum == 0 || (minimum > 0 && self.required(raw, opening).is_none()) {
            self.last_height = 0;
            return Vec::new();
        }
        let Some(args) = self.arguments(raw) else {
            self.last_height = 0;
            return Vec::new();
        };
        if !(minimum..=maximum).contains(&args.len()) {
            let err_span = raw.unwrap_or(opening);
            if self.restricted.is_some() {
                self.restricted_parse_fail("restricted.directive-arity", err_span);
                self.last_height = 0;
                return Vec::new();
            }
            let count = if minimum == maximum {
                minimum.to_string()
            } else if maximum == usize::MAX {
                format!("at least {minimum}")
            } else {
                format!("{minimum} to {maximum}")
            };
            self.error(err_span, format!("expected {count} directive arguments"));
        }
        args
    }

    fn expression(&mut self, opening: Span, raw: Option<Span>) -> Option<Expr> {
        let raw = self.required(raw, opening)?;
        if let Some(meter) = self.restricted.as_deref_mut() {
            let (expr, h) = syntax::parse_expression_restricted(self.source, raw, meter).ok()?;
            self.last_height = h;
            Some(expr)
        } else {
            self.last_height = 1;
            self.record(syntax::parse_expression(self.source, raw))
        }
    }

    fn body(&mut self, opening: Span, end: D) -> Vec<Node> {
        let stops = vec![end.into()];
        let body = self.nodes(stops.clone(), opening);
        let h = self.last_height;
        self.end(&stops, opening);
        self.last_height = h;
        body
    }

    fn conditional(
        &mut self,
        opening: Span,
        raw: Option<Span>,
        kind: ConditionKind,
        branch: Option<D>,
        end: D,
        bounds: Bounds,
    ) -> Option<NodeKind> {
        let close = Stop::from(end);
        let mut stops = vec![close.clone(), D::Else.into(), D::Elseif.into()];
        if let Some(branch) = &branch
            && *branch != D::Elseif
        {
            stops.push(branch.clone().into());
        }
        let args = self.operands(opening, raw, bounds);
        let mut max_h = self.last_height;
        if self.restricted_failed() {
            return None;
        }
        let mut test = Some(Condition {
            args,
            kind: kind.clone(),
        });
        let mut span = opening;
        let mut branches = Vec::new();
        loop {
            let body = self.nodes(stops.clone(), span);
            max_h = max_h.max(self.last_height);
            let final_else = test.is_none();
            if let Some(meter) = self.restricted.as_deref_mut()
                && meter
                    .charge_owned(size_of::<Branch>(), 2, Some(span.start))
                    .is_err()
            {
                return None;
            }
            branches.push(Branch { test, body, span });
            if self.restricted_failed() {
                return None;
            }
            if final_else {
                self.end(&[close], opening);
                break;
            }
            let Some(marker) = self.end(&stops, opening) else {
                break;
            };
            if close.matches(&marker, self.source) {
                break;
            }
            let TokenKind::Directive(name, raw) = marker.kind else {
                break;
            };
            span = marker.span;
            test = if name == D::Else {
                stops = vec![close.clone()];
                None
            } else if name == D::Elseif {
                let args = self.operands(span, raw, (1, 1));
                max_h = max_h.max(self.last_height);
                Some(Condition {
                    kind: ConditionKind::If,
                    args,
                })
            } else if branch.as_ref() == Some(&name) {
                let branch_kind = match &kind {
                    ConditionKind::Custom { name, .. } => ConditionKind::Custom {
                        name: name.clone(),
                        negated: false,
                    },
                    _ => kind.clone(),
                };
                let args = self.operands(span, raw, bounds);
                max_h = max_h.max(self.last_height);
                Some(Condition {
                    kind: branch_kind,
                    args,
                })
            } else {
                break;
            };
            if self.restricted_failed() {
                return None;
            }
        }
        self.last_height = 1 + max_h;
        Some(NodeKind::Conditional(branches))
    }

    fn iteration(&mut self, span: Span, args: Option<Span>, name: D) -> Option<NodeKind> {
        let mut iter_h = 0usize;
        let iteration = self.required(args, span).and_then(|raw| {
            if let Some(meter) = self.restricted.as_deref_mut() {
                let (pattern, iterable, h) =
                    syntax::parse_iteration_restricted(self.source, raw, meter).ok()?;
                iter_h = h;
                Some((pattern, iterable))
            } else {
                iter_h = 1;
                self.record(syntax::parse_iteration(self.source, raw))
            }
        });
        if self.restricted_failed() {
            return None;
        }
        let (kind, end) = match name {
            D::For => (LoopKind::For, D::Endfor),
            D::Foreach => (LoopKind::Foreach, D::Endforeach),
            _ => (LoopKind::Forelse, D::Endforelse),
        };
        let close = Stop::from(end);
        let mut stops = vec![close.clone()];
        if name == D::Forelse {
            stops.push(Stop::EmptyBranch);
        }
        let body = self.nodes(stops.clone(), span);
        let mut max_h = self.last_height;
        let empty = match self.end(&stops, span) {
            Some(Token {
                kind: TokenKind::Directive(D::Empty, None),
                span: empty_span,
                ..
            }) => {
                if let Some(site) = &mut self.boundaries {
                    site.transition = Some(self.at - 1);
                }
                let empty = self.nodes(vec![close.clone()], empty_span);
                max_h = max_h.max(self.last_height);
                self.end(&[close], span);
                Some(empty)
            }
            _ => None,
        };
        if self.restricted_failed() {
            return None;
        }
        let (pattern, iterable) = iteration?;
        self.last_height = 1 + max_h.max(iter_h);
        Some(NodeKind::Loop {
            kind,
            pattern,
            iterable,
            body,
            empty,
        })
    }

    fn switch(&mut self, span: Span, args: Option<Span>) -> Option<NodeKind> {
        let value = self.expression(span, args);
        let val_h = self.last_height;
        if self.restricted_failed() {
            return None;
        }
        let stops = vec![D::Case.into(), D::Default.into(), D::Endswitch.into()];
        while let Some(token) = self.current() {
            if self.at_stop(token)
                || stops
                    .iter()
                    .any(|stop: &Stop| stop.matches(token, self.source))
            {
                break;
            }
            if token.kind == TokenKind::Text {
                let tok_span = token.span;
                let text = self.text(tok_span);
                if let Some(meter) = self.restricted.as_deref_mut()
                    && meter
                        .charge_work(1 + text.len(), Some(tok_span.start))
                        .is_err()
                {
                    return None;
                }
                if let Some(space) = switch_prefix_whitespace(text) {
                    let start = tok_span.start + space.start as u32;
                    let end = tok_span.start + space.end as u32;
                    self.error(
                        Span::new(tok_span.file, start, end),
                        "non-ASCII whitespace before the first switch arm",
                    );
                    if self.restricted_failed() {
                        return None;
                    }
                }
            } else {
                let tok_start = token.span.start;
                if !self.charge_restricted_step(tok_start) {
                    return None;
                }
            }
            self.advance();
        }
        let mut arms = Vec::new();
        let mut default_seen = false;
        let mut max_h = 0usize;
        while let Some(marker) = self.end(&stops, span) {
            let (test, test_h) = match marker.kind {
                TokenKind::Directive(D::Case, raw) => {
                    let expr = self.expression(marker.span, raw);
                    (expr, self.last_height)
                }
                TokenKind::Directive(D::Default, _) => {
                    if default_seen {
                        self.error(marker.span, "duplicate @default in switch");
                    }
                    default_seen = true;
                    (None, 0)
                }
                _ => break,
            };
            if self.restricted_failed() {
                return None;
            }
            let body = self.nodes(stops.clone(), marker.span);
            max_h = max_h.max(test_h).max(self.last_height);
            arms.push(SwitchArm {
                test,
                body,
                span: marker.span,
            });
            if self.restricted_failed() {
                return None;
            }
        }
        self.last_height = 1 + max_h.max(val_h);
        Some(NodeKind::Switch {
            value: value?,
            arms,
        })
    }

    fn section(&mut self, span: Span, raw: Option<Span>) -> Option<NodeKind> {
        let args = self.operands(span, raw, (1, 2));
        let arg_h = self.last_height;
        if self.restricted_failed() {
            return None;
        }
        let mut args = args.into_iter();
        let name = args.next();
        let content = args.next();
        let mut section_end = SectionEnd::Stop;
        let (body, body_h) = if content.is_none() {
            let stops: Vec<_> = [D::Endsection, D::Stop, D::Show, D::Append, D::Overwrite]
                .into_iter()
                .map(Stop::from)
                .collect();
            let body = self.nodes(stops.clone(), span);
            let body_h = self.last_height;
            if let Some(end) = self.end(&stops, span) {
                section_end = match end.kind {
                    TokenKind::Directive(D::Show, _) => SectionEnd::Show,
                    TokenKind::Directive(D::Append, _) => SectionEnd::Append,
                    TokenKind::Directive(D::Overwrite, _) => SectionEnd::Overwrite,
                    _ => SectionEnd::Stop,
                };
            }
            (body, body_h)
        } else {
            (Vec::new(), 0)
        };
        if self.restricted_failed() {
            return None;
        }
        self.last_height = 1 + arg_h.max(body_h);
        Some(NodeKind::Section {
            name: name?,
            content,
            body,
            end: section_end,
        })
    }

    fn block(
        &mut self,
        span: Span,
        raw: Option<Span>,
        kind: BlockKind,
        end: D,
        bounds: Bounds,
    ) -> Option<NodeKind> {
        let args = self.operands(span, raw, bounds);
        let arg_h = self.last_height;
        if self.restricted_failed() {
            return None;
        }
        let inline = match kind {
            BlockKind::Push | BlockKind::Prepend => args.len() == 2,
            BlockKind::Slot => {
                args.len() == 2
                    || args.get(1).is_some_and(|content| {
                        !matches!(content.kind, ExprKind::Literal(Literal::Null))
                    })
            }
            _ => false,
        };
        let (body, body_h) = if inline {
            (Vec::new(), 0)
        } else if kind == BlockKind::ComponentFirst {
            let stops = vec![D::Endcomponent.into(), D::Endcomponentfirst.into()];
            let body = self.nodes(stops.clone(), span);
            let body_h = self.last_height;
            self.end(&stops, span);
            (body, body_h)
        } else {
            let body = self.body(span, end);
            (body, self.last_height)
        };
        if self.restricted_failed() {
            return None;
        }
        self.last_height = 1 + arg_h.max(body_h);
        Some(NodeKind::Block { kind, args, body })
    }

    fn push_if(&mut self, opening: Span, raw: Option<Span>) -> Option<NodeKind> {
        let mut stops = vec![
            D::ElsePushIf.into(),
            D::ElsePush.into(),
            D::Endpushif.into(),
        ];
        let mut span = opening;
        let args_vec = self.operands(span, raw, (2, 2));
        let mut max_h = self.last_height;
        if self.restricted_failed() {
            return None;
        }
        let mut args = args_vec.into_iter();
        let mut branches = Vec::new();
        let mut unconditional = false;
        loop {
            let test = if unconditional { None } else { args.next() };
            let stack = args.next();
            let body = self.nodes(stops.clone(), span);
            max_h = max_h.max(self.last_height);
            if let Some(stack) = stack {
                branches.push(PushBranch {
                    condition: test,
                    stack,
                    body,
                    span,
                });
            }
            let Some(marker) = self.end(&stops, opening) else {
                break;
            };
            let TokenKind::Directive(name, raw) = marker.kind else {
                break;
            };
            if name == D::Endpushif {
                break;
            }
            span = marker.span;
            unconditional = name == D::ElsePush;
            if unconditional {
                stops = vec![D::Endpushif.into()];
            }
            let count = if unconditional { 1 } else { 2 };
            let next_args = self.operands(span, raw, (count, count));
            max_h = max_h.max(self.last_height);
            args = next_args.into_iter();
            if self.restricted_failed() {
                return None;
            }
        }
        self.last_height = 1 + max_h;
        Some(NodeKind::PushIf(branches))
    }

    fn tag(&mut self, span: Span, tag: Tag) -> Option<NodeKind> {
        let (attributes, attr_h) = if let Some(meter) = self.restricted.as_deref_mut() {
            attributes_restricted(self.source, tag.attributes, meter).ok()?
        } else {
            let (attrs, errors) = attributes(self.source, tag.attributes, &mut self.echo_sources);
            self.errors.extend(errors);
            (attrs, 0)
        };
        let slot = tag.is_slot();
        let mut body = Vec::new();
        let mut body_h = 0usize;
        if !tag.self_closing {
            let stop = tag.source_namespace_name(self.source, span).map_or_else(
                || Stop::Tag(tag.name.clone()),
                |name| Stop::NamespaceTag(name.into_owned()),
            );
            let stops = vec![stop];
            let pad_slot = slot && !self.preserve_slots;
            let previous_preserve_slots = self.preserve_slots;
            if !slot {
                self.preserve_slots = self
                    .compile_config
                    .is_some_and(|config| config.preserves_slots(&tag.name));
            }
            let prefix = pad_slot.then(|| space(span.file, span.end));
            body = self.nodes_with_prefix_inner(stops.clone(), prefix, Some(span.start));
            body_h = self.last_height;
            self.preserve_slots = previous_preserve_slots;
            if self.restricted_failed() {
                return None;
            }
            if let Some(close) = self.end(&stops, span) {
                let close_attr_span = match close.kind {
                    TokenKind::Tag(ref tag) => tag.attributes,
                    _ => close.span,
                };
                let close_text = self.text(close_attr_span);
                if let Some(meter) = self.restricted.as_deref_mut() {
                    meter
                        .charge_work(1 + close_text.len(), Some(close.span.start))
                        .ok()?;
                }
                if !lexer::strip_closed_comments(self.text(close_attr_span))
                    .trim()
                    .is_empty()
                {
                    self.error(close.span, "closing component tags cannot have attributes");
                    if self.restricted_failed() {
                        return None;
                    }
                }
                if pad_slot {
                    if let Some(meter) = self.restricted.as_deref_mut() {
                        meter.check_height(1, close.span.start).ok()?;
                        meter
                            .charge_ast_node(close.span.start, size_of::<Node>() + 1)
                            .ok()?;
                    }
                    body.push(space(span.file, close.span.start));
                }
            }
        }
        self.last_height = 1 + attr_h.max(body_h);
        Some(if slot {
            let name = tag.name.strip_prefix("slot:").map(str::to_owned);
            NodeKind::Slot(Slot {
                name,
                attributes,
                body,
                self_closing: tag.self_closing,
            })
        } else {
            NodeKind::Component(Component {
                name: tag.name,
                attributes,
                body,
                self_closing: tag.self_closing,
            })
        })
    }
}

// Before the first case, Blade leaves the PHP switch tag open. Unicode spaces
// there are identifier bytes unless they occur inside a PHP comment or string.
fn switch_prefix_whitespace(text: &str) -> Option<std::ops::Range<usize>> {
    let source = text.as_bytes();
    let mut at = 0;
    while let Some(&next) = source.get(at) {
        if let Some(end) = lexer::comment_end(source, at, true) {
            at = end;
        } else if matches!(next, b'\'' | b'"' | b'`') {
            at = lexer::quoted_end(source, at, true).map_or(at + 1, |end| end + 1);
        } else if next.is_ascii() {
            at += 1;
        } else {
            let ch = text[at..].chars().next()?;
            let end = at + ch.len_utf8();
            if ch.is_whitespace() {
                return Some(at..end);
            }
            at = end;
        }
    }
    None
}

fn space(file: FileId, at: u32) -> Node {
    Node {
        kind: NodeKind::Text(" ".into()),
        span: Span::new(file, at, at),
    }
}

type Bounds = (usize, usize);

fn condition(name: &D, has_args: bool) -> Option<(ConditionKind, Option<D>, D, Bounds)> {
    use ConditionKind as C;
    let (kind, branch, end, bounds) = match name {
        D::If => (C::If, None, D::Endif, (1, 1)),
        D::Unless => (C::Unless, None, D::Endunless, (1, 1)),
        D::Isset => (C::Isset, None, D::Endisset, (1, usize::MAX)),
        D::Empty if has_args => (C::Empty, None, D::Endempty, (1, 1)),
        D::Auth => (C::Auth, Some(D::Elseauth), D::Endauth, (0, 1)),
        D::Guest => (C::Guest, Some(D::Elseguest), D::Endguest, (0, 1)),
        D::Can => (C::Can, Some(D::Elsecan), D::Endcan, (1, 2)),
        D::Cannot => (C::Cannot, Some(D::Elsecannot), D::Endcannot, (1, 2)),
        D::CanAny => (C::CanAny, Some(D::Elsecanany), D::Endcanany, (1, 2)),
        D::Env => (C::Env, None, D::Endenv, (1, usize::MAX)),
        D::Production => (C::Production, None, D::Endproduction, (0, 0)),
        D::Session => (C::Session, None, D::Endsession, (1, 1)),
        D::Context => (C::Context, None, D::Endcontext, (1, 1)),
        D::Error => (C::Error, None, D::Enderror, (1, 2)),
        D::HasSection => (C::HasSection, None, D::Endif, (1, 1)),
        D::SectionMissing => (C::SectionMissing, None, D::Endif, (1, 1)),
        D::HasStack => (C::HasStack, None, D::Endif, (1, 1)),
        D::Condition(custom) | D::UnlessCondition(custom) => (
            C::Custom {
                name: custom.clone(),
                negated: matches!(name, D::UnlessCondition(_)),
            },
            Some(D::ElseCondition(custom.clone())),
            D::EndCondition(custom.clone()),
            (0, usize::MAX),
        ),
        _ => return None,
    };
    Some((kind, branch, end, bounds))
}

fn block(name: &D, raw: Option<&str>) -> Option<(BlockKind, D, Bounds)> {
    use BlockKind as B;
    let spec = match name {
        D::Once => (B::Once, D::Endonce, (0, 1)),
        D::Push => (B::Push, D::Endpush, (1, 2)),
        D::PushOnce => (B::PushOnce, D::Endpushonce, (1, 2)),
        D::Prepend => (B::Prepend, D::Endprepend, (1, 2)),
        D::PrependOnce => (B::PrependOnce, D::Endprependonce, (1, 2)),
        D::Fragment => (B::Fragment, D::Endfragment, (1, 1)),
        D::Component => (B::Component, D::Endcomponent, (1, 2)),
        D::ComponentFirst => (B::ComponentFirst, D::Endcomponentfirst, (1, 2)),
        D::Slot => (B::Slot, D::Endslot, (1, 3)),
        D::Lang
            if raw.is_none_or(|raw| {
                lexer::strip_closed_comments(raw)
                    .trim_start()
                    .starts_with(['{', '['])
            }) =>
        {
            (B::Lang, D::Endlang, (0, 1))
        }
        _ => return None,
    };
    Some(spec)
}

fn inline(name: &D) -> Option<(InlineKind, Bounds)> {
    use InlineKind as I;
    Some(match name {
        D::Extends => (I::Extends, (1, 2)),
        D::ExtendsFirst => (I::ExtendsFirst, (1, 2)),
        D::Yield => (I::Yield, (1, 2)),
        D::Parent => (I::Parent, (0, 0)),
        D::Include => (I::Include, (1, 2)),
        D::IncludeIf => (I::IncludeIf, (1, 2)),
        D::IncludeWhen => (I::IncludeWhen, (2, 3)),
        D::IncludeUnless => (I::IncludeUnless, (2, 3)),
        D::IncludeFirst => (I::IncludeFirst, (1, 2)),
        D::IncludeIsolated => (I::IncludeIsolated, (1, 2)),
        D::Each => (I::Each, (3, 4)),
        D::Break => (I::Break, (0, 1)),
        D::Continue => (I::Continue, (0, 1)),
        D::Unset => (I::Unset, (1, usize::MAX)),
        D::Class => (I::Class, (1, 1)),
        D::Style => (I::Style, (1, 1)),
        D::Checked => (I::Checked, (1, 1)),
        D::Selected => (I::Selected, (1, 1)),
        D::Disabled => (I::Disabled, (1, 1)),
        D::Readonly => (I::Readonly, (1, 1)),
        D::Required => (I::Required, (1, 1)),
        D::Bool => (I::Bool, (1, 1)),
        D::Csrf => (I::Csrf, (0, 0)),
        D::Method => (I::Method, (1, 1)),
        D::Json => (I::Json, (1, 3)),
        D::Js => (I::Js, (1, 3)),
        D::Lang => (I::Lang, (1, 3)),
        D::Choice => (I::Choice, (2, 4)),
        D::Vite => (I::Vite, (1, 2)),
        D::ViteReactRefresh => (I::ViteReactRefresh, (0, 0)),
        D::Fonts => (I::Fonts, (0, 1)),
        D::Dump => (I::Dump, (0, usize::MAX)),
        D::Dd => (I::Dd, (0, usize::MAX)),
        D::Stack => (I::Stack, (1, 2)),
        D::Custom(name) => (I::Custom(name.clone()), (0, usize::MAX)),
        _ => return None,
    })
}

fn opens_block(token: &TokenKind) -> bool {
    match token {
        TokenKind::Tag(tag) => !tag.closing && !tag.self_closing,
        TokenKind::Directive(name, args) => {
            condition(name, args.is_some()).is_some()
                || block(name, None).is_some()
                || matches!(
                    name,
                    D::RegionOpen(..)
                        | D::ClosureOpen(..)
                        | D::Switch
                        | D::Foreach
                        | D::Forelse
                        | D::For
                        | D::While
                        | D::Section
                        | D::PushIf
                        | D::CustomBlock(..)
                )
        }
        _ => false,
    }
}

/// Extract a literal slot name from the shared tag and attribute grammar.
#[doc(hidden)]
pub fn static_slot_name(source: &str, tag: &lexer::Tag) -> Option<String> {
    use crate::ast::{AttributePart, ComponentAttrKind};
    if let Some(name) = tag.name.strip_prefix("slot:") {
        return Some(name.to_owned());
    }
    let (attrs, _) = attributes(source, tag.attributes, &mut EchoTransforms::default());
    let mut names = attrs.into_iter().filter_map(|attr| match attr.kind {
        ComponentAttrKind::Literal { name, parts } if name == "name" => {
            Some(match parts.as_slice() {
                [AttributePart::Text(name)] => Some(name.clone()),
                _ => None,
            })
        }
        ComponentAttrKind::Bound { name, .. } if name == "name" => Some(None),
        ComponentAttrKind::Spread(_) | ComponentAttrKind::Shorthand(_) => Some(None),
        _ => None,
    });
    let name = names.next().flatten()?;
    names.next().is_none().then_some(name)
}

#[derive(Default)]
struct EchoTransforms<'a> {
    options: EchoOptions<'a>,
    bytes: usize,
    out_of_work: bool,
    spans: EchoSpans,
}

impl EchoTransforms<'_> {
    fn expression(&mut self, source: &str, kind: EchoKind, body: Span) -> Result<Expr> {
        if kind != EchoKind::Escaped || self.options.callbacks.is_empty() {
            return syntax::parse_echo_expression(source, body);
        }
        if let Some(memo) = self.options.memo
            && let Some(expr) = memo.borrow().get(&body)
        {
            return Ok(expr.clone());
        }
        if self.bytes > MAX_GENERATED_SOURCE_BYTES {
            return Err(echo_source_limit(body));
        }
        if self.out_of_work {
            return Err(LimitDiagnostic::Work.error(body));
        }
        let original = syntax::echo_source_text(source, body)?;
        let mut rewritten = None;
        for transform in self.options.callbacks {
            let current = rewritten.as_deref().unwrap_or(original.as_ref());
            match transform(current) {
                Ok(None) => {}
                Ok(Some(text)) => {
                    self.bytes = self.bytes.saturating_add(text.len());
                    if self.bytes > MAX_GENERATED_SOURCE_BYTES {
                        return Err(echo_source_limit(body));
                    }
                    if let Some(budget) = self.options.budget
                        && let Err(mut error) = budget.charge_work(text.len())
                    {
                        self.out_of_work = true;
                        error.span = Some(body);
                        return Err(error);
                    }
                    rewritten = Some(text);
                }
                Err(mut error) => {
                    error.span = Some(body);
                    return Err(error);
                }
            }
        }
        let expression = match rewritten {
            None => syntax::parse_echo_expression(source, body),
            Some(text) => {
                self.spans.rewritten.push(body.start..body.end);
                syntax::parse_echo_source(&text, source, body, &mut self.spans)
            }
        }?;
        if let Some(memo) = self.options.memo {
            memo.borrow_mut().insert(body, expression.clone());
        }
        Ok(expression)
    }
}

struct CommentMap {
    removed: Vec<(usize, usize)>,
}

impl CommentMap {
    fn strip(text: &str) -> (Cow<'_, str>, Self) {
        let Some(mut comment) = text.find("{{--") else {
            return (
                Cow::Borrowed(text),
                Self {
                    removed: Vec::new(),
                },
            );
        };
        let mut compact = String::with_capacity(text.len());
        let mut removed = Vec::new();
        let mut copied = 0;
        let mut cumulative = 0;
        while let Some(close) = text[comment + 4..].find("--}}") {
            let end = comment + 4 + close + 4;
            compact.push_str(&text[copied..comment]);
            cumulative += end - comment;
            removed.push((compact.len(), cumulative));
            copied = end;
            let Some(next) = text[copied..].find("{{--") else {
                break;
            };
            comment = copied + next;
        }
        if removed.is_empty() {
            return (Cow::Borrowed(text), Self { removed });
        }
        compact.push_str(&text[copied..]);
        (Cow::Owned(compact), Self { removed })
    }

    fn to_orig_start(&self, compact: usize) -> usize {
        if self.removed.is_empty() {
            return compact;
        }
        let index = self
            .removed
            .partition_point(|&(position, _)| position <= compact);
        compact
            + index
                .checked_sub(1)
                .map_or(0, |index| self.removed[index].1)
    }

    fn to_orig_end(&self, compact: usize) -> usize {
        if self.removed.is_empty() {
            return compact;
        }
        let index = self
            .removed
            .partition_point(|&(position, _)| position < compact);
        compact
            + index
                .checked_sub(1)
                .map_or(0, |index| self.removed[index].1)
    }
}

fn attributes_restricted(
    source: &str,
    span: Span,
    meter: &mut crate::restricted::budget::CompileMeter,
) -> std::result::Result<(Vec<ComponentAttr>, usize), crate::restricted::diag::RestrictedFailure> {
    let raw_text = span.slice(source).ok_or_else(|| {
        meter.fail_syntax(
            ErrorKind::Parse,
            "restricted.parse-error",
            span.start,
            Some(span),
        )
    })?;
    meter.charge_work(1usize.saturating_add(raw_text.len()), Some(span.start))?;
    let (compact, comments) = CommentMap::strip(raw_text);
    if matches!(compact, Cow::Owned(_)) {
        let alloc = compact.len().saturating_add(
            comments
                .removed
                .len()
                .saturating_mul(size_of::<(usize, usize)>()),
        );
        meter.charge_owned(alloc, compact.len().max(1), Some(span.start))?;
    }
    let text = compact.as_ref();
    let mut echo_sources = EchoTransforms::default();
    let mut parser = Attributes {
        source,
        span,
        text,
        comments,
        at: 0,
        errors: Vec::new(),
        echo_sources: &mut echo_sources,
        restricted: Some(meter),
        last_height: 0,
    };
    let mut attrs = Vec::new();
    let mut max_h = 0usize;
    parser.skip_spaces();
    while parser.at < text.len() {
        let start = parser.at;
        parser.last_height = 0;
        let attr_result = parser.attribute();
        if let Some(failure) = parser.restricted.as_deref().and_then(|m| m.failure) {
            return Err(failure);
        }
        match attr_result {
            Ok(Some(kind)) => {
                let attr_span = parser.span(start, parser.at);
                let h = parser.last_height.max(1);
                if let Some(meter) = parser.restricted.as_deref_mut() {
                    meter.check_height(h, attr_span.start)?;
                    meter.charge_ast_node(attr_span.start, size_of::<ComponentAttr>())?;
                }
                max_h = max_h.max(h);
                attrs.push(ComponentAttr {
                    span: attr_span,
                    kind,
                });
            }
            Ok(None) => {}
            Err(error) => {
                let offset = error.span.map(|s| s.start).unwrap_or(span.start);
                if let Some(meter) = parser.restricted.as_deref_mut() {
                    return Err(meter.fail_syntax(
                        error.kind,
                        "restricted.parse-error",
                        offset,
                        error.span,
                    ));
                }
                return Err(crate::restricted::diag::RestrictedFailure::new(
                    error.kind,
                    "restricted.parse-error",
                    Some(offset),
                    error.span,
                ));
            }
        }
        if parser.at == start {
            parser.at += text[start..].chars().next().map_or(1, char::len_utf8);
        }
        parser.skip_spaces();
    }
    if let Some(failure) = parser.restricted.as_deref().and_then(|m| m.failure) {
        return Err(failure);
    }
    Ok((attrs, max_h))
}

fn attributes<'a>(
    source: &'a str,
    span: Span,
    echo_sources: &mut EchoTransforms<'a>,
) -> (Vec<ComponentAttr>, Vec<Error>) {
    let Some(raw_text) = span.slice(source) else {
        return (
            Vec::new(),
            vec![Error::new(
                ErrorKind::Parse,
                "invalid attribute range",
                span,
            )],
        );
    };
    let (compact, comments) = CommentMap::strip(raw_text);
    let text = compact.as_ref();
    let mut parser = Attributes {
        source,
        span,
        text,
        comments,
        at: 0,
        errors: Vec::new(),
        echo_sources,
        restricted: None,
        last_height: 0,
    };
    let mut attrs = Vec::new();
    parser.skip_spaces();
    while parser.at < text.len() {
        let start = parser.at;
        match parser.attribute() {
            Ok(Some(kind)) => attrs.push(ComponentAttr {
                span: parser.span(start, parser.at),
                kind,
            }),
            Ok(None) => {}
            Err(error) => parser.errors.push(error),
        }
        if parser.at == start {
            parser.at += text[start..].chars().next().map_or(1, char::len_utf8);
        }
        parser.skip_spaces();
    }
    (attrs, parser.errors)
}

struct Attributes<'src, 'text, 'echo, 'r> {
    source: &'src str,
    span: Span,
    text: &'text str,
    comments: CommentMap,
    at: usize,
    errors: Vec<Error>,
    echo_sources: &'echo mut EchoTransforms<'src>,
    restricted: Option<&'r mut crate::restricted::budget::CompileMeter>,
    last_height: usize,
}

impl Attributes<'_, '_, '_, '_> {
    fn parse_attr_expr(&mut self, span: Span) -> Result<Expr> {
        if let Some(meter) = self.restricted.as_deref_mut() {
            match syntax::parse_expression_restricted(self.source, span, meter) {
                Ok((expr, height)) => {
                    self.last_height = self.last_height.max(height);
                    Ok(expr)
                }
                Err(_) => Err(Error::new(
                    ErrorKind::Syntax,
                    "restricted syntax error",
                    span,
                )),
            }
        } else {
            syntax::parse_expression(self.source, span)
        }
    }

    fn parse_attr_echo(&mut self, kind: EchoKind, span: Span) -> Result<Expr> {
        if let Some(meter) = self.restricted.as_deref_mut() {
            match syntax::parse_echo_expression_restricted(self.source, span, meter) {
                Ok((expr, height)) => {
                    self.last_height = self.last_height.max(height);
                    Ok(expr)
                }
                Err(_) => Err(Error::new(
                    ErrorKind::Syntax,
                    "restricted syntax error",
                    span,
                )),
            }
        } else {
            self.echo_sources.expression(self.source, kind, span)
        }
    }

    fn span(&self, start: usize, end: usize) -> Span {
        if start == end {
            let at = self.comments.to_orig_end(start);
            Span::new(
                self.span.file,
                self.span.start + at as u32,
                self.span.start + at as u32,
            )
        } else {
            Span::new(
                self.span.file,
                self.span.start + self.comments.to_orig_start(start) as u32,
                self.span.start + self.comments.to_orig_end(end) as u32,
            )
        }
    }

    fn skip_spaces(&mut self) {
        while self
            .text
            .as_bytes()
            .get(self.at)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.at += 1;
        }
    }

    fn attribute(&mut self) -> Result<Option<ComponentAttrKind>> {
        let start = self.at;
        let rest = &self.text[start..];
        if let Some((_, open, close)) = lexer::echo_delimiters(rest.as_bytes()) {
            let body = start + open;
            if let Some(meter) = self.restricted.as_deref_mut()
                && meter
                    .charge_work(
                        1 + self.text.len().saturating_sub(body),
                        Some(self.span.start + start as u32),
                    )
                    .is_err()
            {
                return Err(LimitDiagnostic::Work.error(self.span(start, body)));
            }
            let end =
                lexer::echo_end(self.text.as_bytes(), body, close, false).ok_or_else(|| {
                    Error::new(
                        ErrorKind::Parse,
                        "unclosed attribute echo",
                        self.span(start, body),
                    )
                })?;
            self.at = end + close.len();
            let expr = self.parse_attr_expr(self.span(body, end))?;
            return Ok(Some(ComponentAttrKind::Spread(expr)));
        }

        let name_end = start
            + rest
                .bytes()
                .take_while(|byte| {
                    !byte.is_ascii_whitespace()
                        && !matches!(byte, b'=' | b'\'' | b'"' | b'<' | b'>' | b'(')
                })
                .count();
        let name = &self.text[start..name_end];
        if name.is_empty() {
            let end = start + rest.chars().next().map_or(0, char::len_utf8);
            return Err(Error::new(
                ErrorKind::Parse,
                "expected a component attribute",
                self.span(start, end),
            ));
        }
        self.at = name_end;
        self.skip_spaces();
        if let Some(class) = match name.to_ascii_lowercase().as_str() {
            "@class" => Some(true),
            "@style" => Some(false),
            _ => None,
        } {
            let opening = self.at;
            if let Some(meter) = self.restricted.as_deref_mut()
                && meter
                    .charge_work(
                        1 + self.text.len().saturating_sub(opening),
                        Some(self.span.start + opening as u32),
                    )
                    .is_err()
            {
                return Err(LimitDiagnostic::Work.error(self.span(start, name_end)));
            }
            let end = (self.text.as_bytes().get(opening) == Some(&b'('))
                .then(|| lexer::argument_end(self.text.as_bytes(), opening, Mode::Template))
                .flatten()
                .ok_or_else(|| {
                    Error::new(
                        ErrorKind::Parse,
                        "expected attribute directive arguments",
                        self.span(start, name_end),
                    )
                })?;
            self.at = end + 1;
            let expr = self.parse_attr_expr(self.span(opening + 1, end))?;
            return Ok(Some(if class {
                ComponentAttrKind::Class(expr)
            } else {
                ComponentAttrKind::Style(expr)
            }));
        }

        let value = if self.text.as_bytes().get(self.at) == Some(&b'=') {
            self.at += 1;
            self.skip_spaces();
            Some(self.value()?)
        } else {
            self.at = name_end;
            None
        };
        let kind = if let Some(shorthand) = name.strip_prefix(":$") {
            let mut chars = shorthand.chars();
            if value.is_some()
                || !chars
                    .next()
                    .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
                || !chars.all(|ch| ch.is_alphanumeric() || ch == '_')
            {
                return Err(Error::new(
                    ErrorKind::Parse,
                    "invalid shorthand attribute",
                    self.span(start, self.at),
                ));
            }
            ComponentAttrKind::Shorthand(shorthand.to_owned())
        } else if name.starts_with("::") {
            let parts = value.map(|(val_start, val_end)| self.parts(val_start, val_end));
            ComponentAttrKind::Escaped {
                name: name[1..].to_owned(),
                parts,
            }
        } else if let Some(name) = name.strip_prefix(':') {
            let (val_start, val_end) = value.ok_or_else(|| {
                Error::new(
                    ErrorKind::Parse,
                    "bound attribute requires a value",
                    self.span(start, name_end),
                )
            })?;
            let expr = self.parse_attr_expr(self.span(val_start, val_end))?;
            ComponentAttrKind::Bound {
                name: name.to_owned(),
                value: expr,
            }
        } else if let Some((val_start, val_end)) = value {
            ComponentAttrKind::Literal {
                name: name.to_owned(),
                parts: self.parts(val_start, val_end),
            }
        } else {
            ComponentAttrKind::Bare(name.to_owned())
        };
        Ok(Some(kind))
    }

    fn value(&mut self) -> Result<(usize, usize)> {
        let start = self.at;
        let Some(&next) = self.text.as_bytes().get(start) else {
            return Err(Error::new(
                ErrorKind::Parse,
                "expected an attribute value",
                self.span(start, start),
            ));
        };
        if matches!(next, b'\'' | b'"') {
            let end = lexer::tag_quote_end(self.text.as_bytes(), start, Mode::Template)
                .ok_or_else(|| {
                    Error::new(
                        ErrorKind::Parse,
                        "unclosed attribute value",
                        self.span(start, start + 1),
                    )
                })?;
            self.at = end + 1;
            Ok((start + 1, end))
        } else {
            self.at += self.text[start..]
                .bytes()
                .take_while(|byte| !byte.is_ascii_whitespace())
                .count();
            Ok((start, self.at))
        }
    }

    fn parts(&mut self, val_start: usize, val_end: usize) -> Vec<AttributePart> {
        let text = &self.text[val_start..val_end];
        let mut parts = Vec::new();
        let mut start = 0;
        let mut at = 0;
        while at < text.len() {
            if self.restricted.as_deref().is_some_and(|m| m.failed()) {
                break;
            }
            let escaped = text.as_bytes()[at] == b'@';
            let marker = at + usize::from(escaped);
            if let Some((kind, open, close)) = lexer::echo_delimiters(&text.as_bytes()[marker..]) {
                let body = marker + open;
                if let Some(end) = lexer::echo_end(text.as_bytes(), body, close, escaped) {
                    if start < at {
                        parts.push(AttributePart::Text(text[start..at].to_owned()));
                    }
                    at = end + close.len();
                    start = at;
                    if escaped {
                        parts.push(AttributePart::Text(text[marker..at].to_owned()));
                    } else {
                        let expr_span = self.span(val_start + body, val_start + end);
                        match self.parse_attr_echo(kind, expr_span) {
                            Ok(expr) => parts.push(AttributePart::Echo(kind, expr)),
                            Err(error) => {
                                if let Some(meter) = self.restricted.as_deref_mut() {
                                    let offset =
                                        error.span.map(|s| s.start).unwrap_or(expr_span.start);
                                    meter.fail_syntax(
                                        error.kind,
                                        "restricted.syntax-error",
                                        offset,
                                        error.span,
                                    );
                                    break;
                                }
                                self.errors.push(error);
                            }
                        }
                    }
                    continue;
                }
                let span = self.span(val_start + marker, val_start + body);
                if let Some(meter) = self.restricted.as_deref_mut() {
                    meter.fail_syntax(
                        ErrorKind::Parse,
                        "restricted.parse-error",
                        span.start,
                        Some(span),
                    );
                    break;
                }
                self.errors.push(Error::new(
                    ErrorKind::Parse,
                    "unclosed attribute echo",
                    span,
                ));
                break;
            }
            at += 1;
        }
        if start < text.len() {
            parts.push(AttributePart::Text(text[start..].to_owned()));
        }
        parts
    }
}
