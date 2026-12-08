//! An immutable, source-spanned program for the renderer.

use std::sync::Arc;

mod regions;
mod slots;
pub(crate) mod structural;

pub(crate) use regions::{RegionProgram, Regions, reject_view_state};

pub(crate) mod read_only;

pub(crate) use slots::{RowOp, RowProgram};

use crate::{
    ast::{
        AttributePart, Block, ComponentAttr, ComponentAttrKind, DirectiveName, Expr, ExprKind,
        MapKey, Node, NodeKind, Stmt, StmtKind, Template,
    },
    error::{Error, ErrorKind, Result},
    eval::{FormatPiece, format_pieces},
    lexer::{self, DirectiveTable, Mode, Token, TokenKind},
    parser::{self, EchoMemo, EchoOptions, Parsed, StructuralSites},
    span::{EchoSpans, FileId},
};

pub(crate) const MAX_GENERATED_SOURCE_BYTES: usize = 8 * 1024 * 1024;

/// A parsed program with whitespace decisions applied by the parser.
#[derive(Debug)]
pub struct Program {
    pub(crate) template: Template,
    pub(crate) structural: structural::StructuralPlan,
    regions: Option<Arc<Regions>>,
    // A framed program still uses the stock table for inline value captures.
    inline_regions: Option<Arc<Regions>>,
    pub(crate) echo_spans: Option<Arc<EchoSpans>>,
    pub(crate) revision: Option<([u8; 32], [u8; 32])>,
    pub(crate) layout_separator: bool,
    pub(crate) read_only: bool,
    pub(crate) read_only_layout: Option<usize>,
    pub(crate) projected_component: bool,
    framed: Option<Result<Arc<Program>>>,
    pub(crate) row_programs: std::collections::HashMap<crate::span::Span, RowProgram>,
    pub(crate) component_source_names: std::collections::HashMap<crate::span::Span, Box<str>>,
}

impl Program {
    /// Parses a view and returns its first diagnostic on failure.
    pub fn compile(file: FileId, source: &str, directives: &DirectiveTable) -> Result<Self> {
        Self::compile_with_echo_sources(file, source, directives, EchoOptions::default())
    }

    pub(crate) fn compile_with_echo_sources(
        file: FileId,
        source: &str,
        directives: &DirectiveTable,
        echo: EchoOptions<'_>,
    ) -> Result<Self> {
        let lexed = lexer::lex(file, source, directives, Mode::Template);
        Self::build(file, source, directives, &lexed.tokens, echo, lexed.errors)
    }

    /// Builds a side-table-free program directly from a restricted template parse.
    pub(crate) fn from_restricted_template(template: Template) -> Self {
        Self {
            template,
            structural: structural::StructuralPlan::default(),
            regions: None,
            inline_regions: None,
            echo_spans: None,
            revision: None,
            layout_separator: false,
            read_only: false,
            read_only_layout: None,
            projected_component: false,
            framed: None,
            row_programs: std::collections::HashMap::new(),
            component_source_names: std::collections::HashMap::new(),
        }
    }

    /// Returns `true` if this program carries any executable side tables or
    /// optimized projections forbidden by restricted admission.
    pub(crate) fn has_executable_side_tables(&self) -> bool {
        self.regions.is_some()
            || self.inline_regions.is_some()
            || self.echo_spans.is_some()
            || self.framed.is_some()
            || !self.row_programs.is_empty()
            || !self.component_source_names.is_empty()
            || self.read_only
            || self.read_only_layout.is_some()
            || self.projected_component
            || !self.structural.is_empty()
    }

    /// Returns the parsed template after compilation, including generated directive bodies.
    pub fn template(&self) -> &Template {
        &self.template
    }

    pub(crate) fn compile_tokens(
        file: FileId,
        source: &str,
        directives: &DirectiveTable,
        tokens: &[Token],
        echo: EchoOptions<'_>,
    ) -> Result<Self> {
        Self::build(file, source, directives, tokens, echo, Vec::new())
    }

    fn build(
        file: FileId,
        source: &str,
        directives: &DirectiveTable,
        tokens: &[Token],
        echo: EchoOptions<'_>,
        errors: Vec<Error>,
    ) -> Result<Self> {
        let structural = directives.compile_config.has_structural();
        let memo = EchoMemo::default();
        let echo = EchoOptions {
            memo: (directives.compile_config.keys().is_some() && !echo.callbacks.is_empty())
                .then_some(&memo),
            ..echo
        };
        let parsed = parser::parse_prepared(
            file,
            source,
            tokens,
            errors,
            echo,
            structural,
            Some(&directives.compile_config),
        );
        let eligibility = structural
            .then(|| lexer::structural_eligibility(source, tokens, directives, echo.memo));
        let framed = eligibility.as_ref().and_then(|sites| {
            structural::framed_tokens(source, sites, tokens, &parsed.0.template.nodes)
        });
        let mut program = Self::from_parsed(source, directives, tokens, parsed, eligibility)?;
        if let Some(tokens) = framed {
            let mut parsed = parser::parse_prepared(
                file,
                source,
                &tokens,
                Vec::new(),
                echo,
                true,
                Some(&directives.compile_config),
            );
            parsed.1 = program.echo_spans.clone();
            let sites = lexer::structural_eligibility(source, &tokens, directives, echo.memo);
            program.framed = Some(
                Self::from_parsed(source, directives, &tokens, parsed, Some(sites)).map(
                    |mut framed| {
                        framed.inline_regions = program.regions.clone();
                        Arc::new(framed)
                    },
                ),
            );
        }
        Ok(program)
    }

    pub(crate) fn for_render(self: &Arc<Self>, frames: bool) -> Result<&Arc<Self>> {
        if let (true, Some(framed)) = (frames, &self.framed) {
            framed.as_ref().map_err(Clone::clone)
        } else {
            Ok(self)
        }
    }

    pub(crate) fn regions(&self, inline: bool) -> Option<&Regions> {
        if inline && let Some(stock) = &self.inline_regions {
            Some(stock)
        } else {
            self.regions.as_deref()
        }
    }

    pub(crate) fn set_revision(&mut self, revision: ([u8; 32], [u8; 32])) {
        self.revision = Some(revision);
        if let Some(Ok(framed)) = self.framed.as_mut()
            && let Some(framed) = Arc::get_mut(framed)
        {
            framed.revision = Some(revision);
        }
    }

    fn from_parsed(
        source: &str,
        directives: &DirectiveTable,
        tokens: &[Token],
        (mut parsed, echo_spans, sites): (Parsed, Option<Arc<EchoSpans>>, StructuralSites),
        eligibility: Option<lexer::StructuralEligibility>,
    ) -> Result<Self> {
        if let Some(error) = parsed.errors.into_iter().next() {
            return Err(error);
        }
        let mut walk = Walk {
            source,
            planner: eligibility.map(|eligibility| {
                structural::Planner::new(tokens, sites, &directives.compile_config, eligibility)
            }),
            loops: None,
            component_source_names: std::collections::HashMap::new(),
        };
        walk.nodes(&mut parsed.template.nodes)?;
        let mut row_programs = std::collections::HashMap::new();
        slots::compile(&parsed.template.nodes, &mut row_programs);
        Ok(Self {
            regions: if directives.has_bodies()
                && tokens.iter().any(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Directive(
                            DirectiveName::RegionOpen(..) | DirectiveName::ClosureOpen(..),
                            _
                        )
                    )
                }) {
                Some(Arc::new(Regions::compile(
                    &parsed.template.nodes,
                    source,
                    directives,
                    tokens,
                )?))
            } else {
                None
            },
            inline_regions: None,
            echo_spans,
            revision: None,
            framed: None,
            read_only: read_only::nodes(&parsed.template.nodes),
            read_only_layout: read_only::layout(&parsed.template.nodes),
            projected_component: read_only::projected_component(&parsed.template.nodes),
            template: parsed.template,
            structural: walk
                .planner
                .map_or_else(Default::default, structural::Planner::finish),
            row_programs,
            component_source_names: walk.component_source_names,
            layout_separator: layout_separator(source, directives, tokens),
        })
    }
}

/// Blade appends one LF before its layout footer. A closing PHP tag at the end of
/// the body can consume that LF, either alone or as the second byte of a CRLF.
fn layout_separator(source: &str, directives: &DirectiveTable, tokens: &[Token]) -> bool {
    use DirectiveName::{Extends, ExtendsFirst};
    let mut body = tokens.iter().rev().filter(|token| {
        !matches!(
            token.kind,
            TokenKind::Comment | TokenKind::Directive(Extends | ExtendsFirst, _)
        )
    });
    let mut tail = body.next();
    if tail.is_some_and(|token| {
        token.kind == TokenKind::Text && token.span.slice(source) == Some("\r")
    }) {
        tail = body.next();
    }
    !tail.is_some_and(|token| match &token.kind {
        TokenKind::Directive(name, args) => directives.whole_tag(name, args.is_some()),
        TokenKind::Echo(..) | TokenKind::Code(..) => true,
        TokenKind::Tag(tag) => {
            (tag.closing
                && !directives
                    .compile_config
                    .preserves_closing_newline(&tag.name))
                || (tag.self_closing && !tag.is_slot())
        }
        _ => false,
    })
}

fn expressions(exprs: &[Expr], loops: Option<usize>) -> Result<()> {
    exprs.iter().try_for_each(|expr| expression(expr, loops))
}

fn fields(fields: &[crate::ast::FieldDecl], loops: Option<usize>) -> Result<()> {
    fields
        .iter()
        .filter_map(|field| field.default.as_ref())
        .try_for_each(|expr| expression(expr, loops))
}

struct Walk<'a> {
    source: &'a str,
    // None keeps code-transfer validation unchanged outside regions.
    loops: Option<usize>,
    planner: Option<structural::Planner<'a>>,
    component_source_names: std::collections::HashMap<crate::span::Span, Box<str>>,
}

impl Walk<'_> {
    fn nodes(&mut self, nodes: &mut [Node]) -> Result<()> {
        let mut previous_echo = None;
        for item in nodes {
            if let Some(planner) = &mut self.planner {
                planner.visit(item);
            }
            if let NodeKind::Text(text) = &mut item.kind
                && previous_echo == Some(item.span.start)
                && text.starts_with('\r')
                && !text.starts_with("\r\n")
            {
                text.remove(0);
            }
            previous_echo = matches!(item.kind, NodeKind::Echo(..)).then_some(item.span.end);
            self.node(item)?;
            if let Some(planner) = &mut self.planner {
                planner.after(item)?;
            }
        }
        Ok(())
    }

    fn node(&mut self, node: &mut Node) -> Result<()> {
        let loops = self.loops;
        match &mut node.kind {
            NodeKind::Text(_) | NodeKind::Comment | NodeKind::Use(_) => {}
            NodeKind::Echo(_, expr) => expression(expr, loops)?,
            NodeKind::Inline { args, .. } => expressions(args, loops)?,
            NodeKind::Code(stmts) => statements(stmts, loops)?,
            NodeKind::Conditional(branches) => {
                for branch in branches {
                    if let Some(test) = &branch.test {
                        expressions(&test.args, loops)?;
                    }
                    self.nodes(&mut branch.body)?;
                }
            }
            NodeKind::While { test, body } => {
                expression(test, loops)?;
                self.nodes(body)?;
            }
            NodeKind::Loop {
                iterable,
                body,
                empty,
                ..
            } => {
                expression(iterable, loops)?;
                self.nodes(body)?;
                if let Some(empty) = empty {
                    self.nodes(empty)?;
                }
            }
            NodeKind::Switch { value, arms } => {
                expression(value, loops)?;
                for arm in arms {
                    if let Some(test) = &arm.test {
                        expression(test, loops)?;
                    }
                    self.nodes(&mut arm.body)?;
                }
            }
            NodeKind::Region(region) => {
                expressions(&region.args, Some(0))?;
                let loops = self.loops.replace(0);
                let result = self.nodes(std::sync::Arc::make_mut(&mut region.body));
                self.loops = loops;
                result?;
            }
            NodeKind::Block { args, body, .. } => {
                expressions(args, loops)?;
                self.nodes(body)?;
            }
            NodeKind::Section {
                name,
                content,
                body,
                ..
            } => {
                expression(name, loops)?;
                if let Some(content) = content {
                    expression(content, loops)?;
                }
                self.nodes(body)?;
            }
            NodeKind::PushIf(branches) => {
                for branch in branches {
                    if let Some(test) = &branch.condition {
                        expression(test, loops)?;
                    }
                    expression(&branch.stack, loops)?;
                    self.nodes(&mut branch.body)?;
                }
            }
            NodeKind::Props(props) | NodeKind::Aware(props) => fields(props, loops)?,
            NodeKind::Inject(field) => fields(std::slice::from_ref(field), loops)?,
            NodeKind::Component(component) => {
                if let Some(tag) = extract_source_tag_name(self.source, node.span.start)
                    && tag.strip_prefix("x-") != Some(component.name.as_str())
                {
                    self.component_source_names
                        .insert(node.span, tag.into_boxed_str());
                }
                attrs(&component.attributes, loops)?;
                self.nodes(&mut component.body)?;
            }
            NodeKind::Slot(slot) => {
                attrs(&slot.attributes, loops)?;
                self.nodes(&mut slot.body)?;
            }
        }
        Ok(())
    }
}

fn attrs(attrs: &[ComponentAttr], loops: Option<usize>) -> Result<()> {
    for attr in attrs {
        match &attr.kind {
            ComponentAttrKind::Bound { value, .. }
            | ComponentAttrKind::Spread(value)
            | ComponentAttrKind::Class(value)
            | ComponentAttrKind::Style(value) => expression(value, loops)?,
            ComponentAttrKind::Literal { parts, .. }
            | ComponentAttrKind::Escaped {
                parts: Some(parts), ..
            } => {
                for part in parts {
                    if let AttributePart::Echo(_, value) = part {
                        expression(value, loops)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn block(body: &Block, loops: Option<usize>) -> Result<()> {
    statements(&body.statements, loops)?;
    if let Some(tail) = &body.tail {
        expression(tail, loops)?;
    }
    Ok(())
}

fn statements(stmts: &[Stmt], loops: Option<usize>) -> Result<()> {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Expr(value) => expression(value, loops)?,
            StmtKind::Assign { target, value, .. } => {
                expression(target, loops)?;
                expression(value, loops)?;
            }
            StmtKind::For { iterable, body, .. } => {
                expression(iterable, loops)?;
                block(body, loops.map(|depth| depth + 1))?;
            }
            StmtKind::While { test, body } => {
                expression(test, loops)?;
                block(body, loops.map(|depth| depth + 1))?;
            }
            StmtKind::Break | StmtKind::Continue if loops == Some(0) => {
                return Err(Error::new(
                    ErrorKind::Compile,
                    "code break or continue requires a code loop",
                    stmt.span,
                ));
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
    Ok(())
}

fn expression(expr: &Expr, loops: Option<usize>) -> Result<()> {
    match &expr.kind {
        ExprKind::Literal(_) | ExprKind::Path(_) => {}
        ExprKind::List(items) | ExprKind::Tuple(items) => expressions(items, loops)?,
        ExprKind::Map(fields) => {
            for (key, value) in fields {
                if let MapKey::Computed(key) = key {
                    expression(key, loops)?;
                }
                expression(value, loops)?;
            }
        }
        ExprKind::ConditionalEntry { value, condition } => {
            expression(value, loops)?;
            expression(condition, loops)?;
        }
        ExprKind::NamedArgument { value, .. }
        | ExprKind::Field {
            receiver: value, ..
        }
        | ExprKind::Try(value)
        | ExprKind::Cast { value, .. }
        | ExprKind::Unary { value, .. } => expression(value, loops)?,
        ExprKind::Binary { left, right, .. }
        | ExprKind::Index {
            receiver: left,
            index: right,
            ..
        } => {
            expression(left, loops)?;
            expression(right, loops)?;
        }
        ExprKind::Call { callee, args } => {
            if matches!(&callee.kind, ExprKind::Path(path) if path == &["format"]) {
                validate_format(&args.values, expr.span)?;
            }
            expression(callee, loops)?;
            expressions(&args.values, loops)?;
        }
        ExprKind::Method { receiver, args, .. } => {
            expression(receiver, loops)?;
            expressions(&args.values, loops)?;
        }
        ExprKind::Range { start, end, .. } => {
            for endpoint in [start, end].into_iter().flatten() {
                expression(endpoint, loops)?;
            }
        }
        ExprKind::If {
            test,
            then,
            otherwise,
        } => {
            expression(test, loops)?;
            block(then, loops)?;
            if let Some(otherwise) = otherwise {
                expression(otherwise, loops)?;
            }
        }
        ExprKind::Block(body) => block(body, loops)?,
        ExprKind::Match { value, arms } => {
            expression(value, loops)?;
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    expression(guard, loops)?;
                }
                expression(&arm.value, loops)?;
            }
        }
        ExprKind::Closure { body, .. } => expression(body, loops.map(|_| 0))?,
    }
    Ok(())
}

fn validate_format(args: &[Expr], span: crate::span::Span) -> Result<()> {
    let bad = |message| Error::new(ErrorKind::Compile, message, span);
    let [
        Expr {
            kind: ExprKind::Literal(crate::ast::Literal::String(format)),
            ..
        },
        operands @ ..,
    ] = args
    else {
        return Err(bad("format requires a literal format string".to_owned()));
    };
    let pieces = format_pieces(format).map_err(|error| bad(error.message))?;
    if pieces
        .iter()
        .filter(|piece| matches!(piece, FormatPiece::Positional))
        .count()
        != operands.len()
    {
        return Err(bad(
            "format placeholder count does not match the argument count".to_owned(),
        ));
    }
    Ok(())
}

fn extract_source_tag_name(source: &str, start: u32) -> Option<String> {
    let rest = source.get(start as usize..)?.strip_prefix('<')?;
    let bytes = rest.as_bytes();
    let mut at = 0;
    let mut out = String::new();
    while at < bytes.len() {
        if rest[at..].starts_with("{{--")
            && let Some(close) = rest[at + 4..].find("--}}")
        {
            at += 4 + close + 4;
            continue;
        }
        let byte = bytes[at];
        if byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>') {
            break;
        }
        let ch = rest[at..].chars().next()?;
        out.push(ch);
        at += ch.len_utf8();
    }
    (!out.is_empty()).then_some(out)
}
