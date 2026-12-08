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
    let (parsed, spans, _) = parse_prepared(
        file,
        source,
        &lexed.tokens,
        lexed.errors,
        echo,
        false,
        Some(&directives.compile_config),
    );
    (parsed, spans)
}

pub(crate) fn parse_tokens_with_echo_sources(
    file: FileId,
    source: &str,
    tokens: &[Token],
    errors: Vec<Error>,
    echo: EchoOptions<'_>,
) -> (Parsed, Option<Arc<EchoSpans>>) {
    let (parsed, spans, _) = parse_prepared(file, source, tokens, errors, echo, false, None);
    (parsed, spans)
}

pub(crate) type StructuralSites = std::collections::HashMap<Span, Boundaries>;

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
) -> (Parsed, Option<Arc<EchoSpans>>, StructuralSites) {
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
    };
    let nodes = parser.nodes(Vec::new());
    parser
        .errors
        .sort_by_key(|error| error.span.map(|span| span.start));
    (
        Parsed {
            template: Template { span, nodes },
            errors: parser.errors,
        },
        parser.echo_sources.spans.shared(),
        parser.sites,
    )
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

struct Parser<'a> {
    source: &'a str,
    tokens: &'a [Token],
    at: usize,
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
}

const MAX_TEMPLATE_DEPTH: usize = 96;

impl Parser<'_> {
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
        self.at += 1;
        Some(token)
    }

    fn text(&self, span: Span) -> &str {
        span.slice(self.source).unwrap_or_default()
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.errors
            .push(Error::new(ErrorKind::Parse, message, span));
    }

    fn record<T>(&mut self, value: Result<T>) -> Option<T> {
        match value {
            Ok(value) => Some(value),
            Err(error) => {
                self.errors.push(error);
                None
            }
        }
    }

    fn nodes(&mut self, stops: Vec<Stop>) -> Vec<Node> {
        self.nodes_with_prefix(stops, None)
    }

    fn nodes_with_prefix(&mut self, stops: Vec<Stop>, prefix: Option<Node>) -> Vec<Node> {
        let mut nodes: Vec<_> = prefix.into_iter().collect();
        self.stops.push(stops);
        while let Some(token) = self.current() {
            if self.at_stop(token) {
                break;
            }
            let Some(token) = self.advance() else { break };
            if self.stops.len() >= MAX_TEMPLATE_DEPTH && opens_block(&token.kind) {
                self.error(token.span, "template nesting limit exceeded");
                continue;
            }

            let pad_slot = !self.preserve_slots
                && matches!(&token.kind, TokenKind::Tag(tag) if !tag.closing && tag.is_slot());
            if pad_slot {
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
            if let Some(node) = self.node(token) {
                if let Some(boundaries) = self.boundaries.take() {
                    let prior = self.sites.insert(node.span, boundaries);
                    debug_assert!(prior.is_none(), "duplicate prepared structural site");
                }
                let trailing = (!self.preserve_slots
                    && matches!(
                        &node.kind,
                        NodeKind::Slot(Slot {
                            self_closing: true,
                            ..
                        })
                    ))
                .then(|| space(node.span.file, node.span.end));
                nodes.push(node);
                nodes.extend(trailing);
            }
            self.boundaries = previous;
        }
        self.stops.pop();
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
        if stops.iter().any(|stop| self.matches(stop)) {
            let at = self.at;
            let token = self.advance();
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
        let expected = stops
            .iter()
            .map(Stop::label)
            .collect::<Vec<_>>()
            .join(" or ");
        let span = self.current().map_or(self.eof, |token| token.span);
        self.errors.push(
            Error::new(ErrorKind::Parse, format!("expected {expected}"), span)
                .with_help(format!("unclosed block starts at byte {}", opening.start)),
        );
        None
    }

    fn node(&mut self, token: Token) -> Option<Node> {
        let mut span = token.span;
        let after_token = self.at;
        let kind = match token.kind {
            TokenKind::Text => {
                let previous = self.tokens[..self.at - 1]
                    .iter()
                    .rev()
                    .find(|token| !matches!(token.kind, TokenKind::Comment));
                if previous.is_some_and(|token| {
                    token.consumes_newline
                        && !(self.preserve_slots
                            && matches!(
                                &token.kind,
                                TokenKind::Tag(tag) if tag.closing && tag.is_slot()
                            ))
                }) {
                    span.start += lexer::newline_len(self.text(span).as_bytes()) as u32;
                }
                if span.start == span.end {
                    return None;
                }
                NodeKind::Text(self.text(span).to_owned())
            }
            TokenKind::Comment => NodeKind::Comment,
            TokenKind::Escaped { head, arguments } => {
                let mut text = self.text(head).to_owned();
                if let Some(arguments) = arguments {
                    text.push_str(self.text(arguments));
                }
                NodeKind::Text(text)
            }
            TokenKind::Verbatim(body) => NodeKind::Text(self.text(body).to_owned()),
            TokenKind::Code(body) => {
                let (statements, errors) = syntax::parse_code(self.source, body);
                self.errors.extend(errors);
                NodeKind::Code(statements)
            }
            TokenKind::Php(_) | TokenKind::RawPhp(_) => {
                self.php_error(span);
                return None;
            }
            TokenKind::Echo(kind, body) => {
                let expression = self.echo_sources.expression(self.source, kind, body);
                NodeKind::Echo(kind, self.record(expression)?)
            }
            TokenKind::Directive(name, args) => self.directive(span, name, args)?,
            TokenKind::Tag(tag) if !tag.closing => self.tag(span, tag),
            TokenKind::Tag(tag) => {
                let name = tag
                    .source_namespace_name(self.source, span)
                    .map_or_else(|| format!("x-{}", tag.name), std::borrow::Cow::into_owned);
                self.error(span, format!("unexpected closing tag </{name}>"));
                return None;
            }
        };
        if self.at != after_token {
            span = span.cover(self.previous());
        }
        Some(Node { span, kind })
    }

    fn php_error(&mut self, span: Span) {
        self.errors.push(
            Error::new(ErrorKind::Parse, "PHP is not supported in Rust Blade", span)
                .with_help("use @code for Rust statements or migrate the PHP Blade source"),
        );
    }

    fn arguments(&mut self, args: Option<Span>) -> Option<Vec<Expr>> {
        args.map_or(Some(Vec::new()), |span| {
            self.record(syntax::parse_arguments(self.source, span))
        })
    }

    fn labeled_arguments(&mut self, args: Option<Span>) -> Vec<Expr> {
        args.and_then(|span| self.record(syntax::parse_labeled_arguments(self.source, span)))
            .unwrap_or_default()
    }

    fn required(&mut self, args: Option<Span>, opening: Span) -> Option<Span> {
        if args.is_none() {
            let at = Span::new(opening.file, opening.end, opening.end);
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
            return Some(self.conditional(span, raw, test, branch, end, bounds));
        }
        if let Some((kind, end, bounds)) = block(&name, raw.map(|span| self.text(span))) {
            return Some(self.block(span, raw, kind, end, bounds));
        }
        if let Some((kind, bounds)) = inline(&name) {
            let args = if matches!(kind, InlineKind::Custom(_)) {
                self.labeled_arguments(raw)
            } else if bounds == (0, 0) {
                Vec::new()
            } else {
                self.operands(span, raw, bounds)
            };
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
                let body = self.nodes(stops.clone());
                if let Some(Token {
                    kind: TokenKind::Directive(_, Some(args)),
                    ..
                }) = self.end(&stops, span)
                {
                    self.error(args, "block closing directive does not accept arguments");
                }
                Some(NodeKind::Block {
                    kind: BlockKind::Custom(name),
                    args,
                    body,
                })
            }
            D::RegionOpen(kind, close) => {
                let args = self.labeled_arguments(raw);
                let stops = vec![D::RegionClose(close).into()];
                let body = self.nodes(stops.clone());
                let end = self.end(&stops, span)?;
                if let TokenKind::Directive(_, Some(args)) = end.kind {
                    self.error(args, "region closer does not accept arguments");
                }
                Some(NodeKind::Region(RegionNode {
                    kind,
                    opener: span,
                    closer: end.span,
                    args: args.into(),
                    body: body.into(),
                }))
            }
            D::ClosureOpen(kind, close) => {
                // The package parses the opener at compile time. A closer's arguments
                // are dropped, as Laravel drops what it hands a directive that takes none.
                let stops = vec![D::ClosureClose(close).into()];
                let body = self.nodes(stops.clone());
                let end = self.end(&stops, span)?;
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
                let body = self.body(span, D::Endwhile);
                Some(NodeKind::While { test: test?, body })
            }
            D::Let | D::Code => {
                let args = self.required(raw, span)?;
                let parse = if name == D::Let {
                    syntax::parse_binding
                } else {
                    syntax::parse_statement
                };
                Some(NodeKind::Code(vec![self.record(parse(self.source, args))?]))
            }
            D::Props | D::Aware => {
                let args = self.required(raw, span)?;
                let fields = self.record(syntax::parse_fields(self.source, args))?;
                Some(if name == D::Props {
                    NodeKind::Props(fields)
                } else {
                    NodeKind::Aware(fields)
                })
            }
            D::Inject => {
                let args = self.required(raw, span)?;
                Some(NodeKind::Inject(
                    self.record(syntax::parse_injection(self.source, args))?,
                ))
            }
            D::Use => {
                let args = self.required(raw, span)?;
                Some(NodeKind::Use(
                    self.record(syntax::parse_import(self.source, args))?,
                ))
            }
            D::Section => self.section(span, raw),
            D::PushIf => Some(self.push_if(span, raw)),
            D::Php => {
                self.php_error(span);
                None
            }
            D::Verbatim => {
                self.error(span, "unclosed @verbatim block");
                None
            }
            _ => {
                self.error(span, format!("unexpected directive @{}", name.spelling()));
                None
            }
        }
    }

    fn operands(&mut self, opening: Span, raw: Option<Span>, bounds: Bounds) -> Vec<Expr> {
        let (minimum, maximum) = bounds;
        if maximum == 0 || (minimum > 0 && self.required(raw, opening).is_none()) {
            return Vec::new();
        }
        let Some(args) = self.arguments(raw) else {
            return Vec::new();
        };
        if !(minimum..=maximum).contains(&args.len()) {
            let count = if minimum == maximum {
                minimum.to_string()
            } else if maximum == usize::MAX {
                format!("at least {minimum}")
            } else {
                format!("{minimum} to {maximum}")
            };
            self.error(
                raw.unwrap_or(opening),
                format!("expected {count} directive arguments"),
            );
        }
        args
    }

    fn expression(&mut self, opening: Span, raw: Option<Span>) -> Option<Expr> {
        let raw = self.required(raw, opening)?;
        self.record(syntax::parse_expression(self.source, raw))
    }

    fn body(&mut self, opening: Span, end: D) -> Vec<Node> {
        let stops = vec![end.into()];
        let body = self.nodes(stops.clone());
        self.end(&stops, opening);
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
    ) -> NodeKind {
        let close = Stop::from(end);
        let mut stops = vec![close.clone(), D::Else.into(), D::Elseif.into()];
        if let Some(branch) = &branch
            && *branch != D::Elseif
        {
            stops.push(branch.clone().into());
        }
        let mut test = Some(Condition {
            args: self.operands(opening, raw, bounds),
            kind: kind.clone(),
        });
        let mut span = opening;
        let mut branches = Vec::new();
        loop {
            let body = self.nodes(stops.clone());
            let final_else = test.is_none();
            branches.push(Branch { test, body, span });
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
                Some(Condition {
                    kind: ConditionKind::If,
                    args: self.operands(span, raw, (1, 1)),
                })
            } else if branch.as_ref() == Some(&name) {
                let branch_kind = match &kind {
                    ConditionKind::Custom { name, .. } => ConditionKind::Custom {
                        name: name.clone(),
                        negated: false,
                    },
                    _ => kind.clone(),
                };
                Some(Condition {
                    kind: branch_kind,
                    args: self.operands(span, raw, bounds),
                })
            } else {
                break;
            };
        }
        NodeKind::Conditional(branches)
    }

    fn iteration(&mut self, span: Span, args: Option<Span>, name: D) -> Option<NodeKind> {
        let iteration = self
            .required(args, span)
            .and_then(|raw| self.record(syntax::parse_iteration(self.source, raw)));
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
        let body = self.nodes(stops.clone());
        let empty = match self.end(&stops, span) {
            Some(Token {
                kind: TokenKind::Directive(D::Empty, None),
                ..
            }) => {
                if let Some(site) = &mut self.boundaries {
                    site.transition = Some(self.at - 1);
                }
                let empty = self.nodes(vec![close.clone()]);
                self.end(&[close], span);
                Some(empty)
            }
            _ => None,
        };
        let (pattern, iterable) = iteration?;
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
        let stops = vec![D::Case.into(), D::Default.into(), D::Endswitch.into()];
        while let Some(token) = self.current() {
            if self.at_stop(token)
                || stops
                    .iter()
                    .any(|stop: &Stop| stop.matches(token, self.source))
            {
                break;
            }
            if token.kind == TokenKind::Text
                && let Some(space) = switch_prefix_whitespace(self.text(token.span))
            {
                let start = token.span.start + space.start as u32;
                let end = token.span.start + space.end as u32;
                self.error(
                    Span::new(token.span.file, start, end),
                    "non-ASCII whitespace before the first switch arm",
                );
            }
            self.advance();
        }
        let mut arms = Vec::new();
        let mut default_seen = false;
        while let Some(marker) = self.end(&stops, span) {
            let test = match marker.kind {
                TokenKind::Directive(D::Case, raw) => self.expression(marker.span, raw),
                TokenKind::Directive(D::Default, _) => {
                    if default_seen {
                        self.error(marker.span, "duplicate @default in switch");
                    }
                    default_seen = true;
                    None
                }
                _ => break,
            };
            let body = self.nodes(stops.clone());
            arms.push(SwitchArm {
                test,
                body,
                span: marker.span,
            });
        }
        Some(NodeKind::Switch {
            value: value?,
            arms,
        })
    }

    fn section(&mut self, span: Span, raw: Option<Span>) -> Option<NodeKind> {
        let mut args = self.operands(span, raw, (1, 2)).into_iter();
        let name = args.next();
        let content = args.next();
        let mut section_end = SectionEnd::Stop;
        let body = if content.is_none() {
            let stops: Vec<_> = [D::Endsection, D::Stop, D::Show, D::Append, D::Overwrite]
                .into_iter()
                .map(Stop::from)
                .collect();
            let body = self.nodes(stops.clone());
            if let Some(end) = self.end(&stops, span) {
                section_end = match end.kind {
                    TokenKind::Directive(D::Show, _) => SectionEnd::Show,
                    TokenKind::Directive(D::Append, _) => SectionEnd::Append,
                    TokenKind::Directive(D::Overwrite, _) => SectionEnd::Overwrite,
                    _ => SectionEnd::Stop,
                };
            }
            body
        } else {
            Vec::new()
        };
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
    ) -> NodeKind {
        let args = self.operands(span, raw, bounds);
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
        let body = if inline {
            Vec::new()
        } else if kind == BlockKind::ComponentFirst {
            let stops = vec![D::Endcomponent.into(), D::Endcomponentfirst.into()];
            let body = self.nodes(stops.clone());
            self.end(&stops, span);
            body
        } else {
            self.body(span, end)
        };
        NodeKind::Block { kind, args, body }
    }

    fn push_if(&mut self, opening: Span, raw: Option<Span>) -> NodeKind {
        let mut stops = vec![
            D::ElsePushIf.into(),
            D::ElsePush.into(),
            D::Endpushif.into(),
        ];
        let mut span = opening;
        let mut args = self.operands(span, raw, (2, 2)).into_iter();
        let mut branches = Vec::new();
        let mut unconditional = false;
        loop {
            let test = if unconditional { None } else { args.next() };
            let stack = args.next();
            let body = self.nodes(stops.clone());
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
            args = self.operands(span, raw, (count, count)).into_iter();
        }
        NodeKind::PushIf(branches)
    }

    fn tag(&mut self, span: Span, tag: Tag) -> NodeKind {
        let (attributes, errors) = attributes(self.source, tag.attributes, &mut self.echo_sources);
        self.errors.extend(errors);
        let slot = tag.is_slot();
        let mut body = Vec::new();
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
            body = self.nodes_with_prefix(stops.clone(), prefix);
            self.preserve_slots = previous_preserve_slots;
            if let Some(close) = self.end(&stops, span) {
                if !lexer::strip_closed_comments(self.text(match close.kind {
                    TokenKind::Tag(ref tag) => tag.attributes,
                    _ => close.span,
                }))
                .trim()
                .is_empty()
                {
                    self.error(close.span, "closing component tags cannot have attributes");
                }
                if pad_slot {
                    body.push(space(span.file, close.span.start));
                }
            }
        }
        if slot {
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
        }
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

struct Attributes<'src, 'text, 'echo> {
    source: &'src str,
    span: Span,
    text: &'text str,
    comments: CommentMap,
    at: usize,
    errors: Vec<Error>,
    echo_sources: &'echo mut EchoTransforms<'src>,
}

impl Attributes<'_, '_, '_> {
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
            let end =
                lexer::echo_end(self.text.as_bytes(), body, close, false).ok_or_else(|| {
                    Error::new(
                        ErrorKind::Parse,
                        "unclosed attribute echo",
                        self.span(start, body),
                    )
                })?;
            self.at = end + close.len();
            return Ok(Some(ComponentAttrKind::Spread(syntax::parse_expression(
                self.source,
                self.span(body, end),
            )?)));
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
            let expr = syntax::parse_expression(self.source, self.span(opening + 1, end))?;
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
            ComponentAttrKind::Bound {
                name: name.to_owned(),
                value: syntax::parse_expression(self.source, self.span(val_start, val_end))?,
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
                        match self.echo_sources.expression(self.source, kind, expr_span) {
                            Ok(expr) => parts.push(AttributePart::Echo(kind, expr)),
                            Err(error) => self.errors.push(error),
                        }
                    }
                    continue;
                }
                let span = self.span(val_start + marker, val_start + body);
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
