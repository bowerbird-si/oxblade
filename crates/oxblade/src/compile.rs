//! An immutable, source-spanned program for the renderer.

use std::sync::Arc;

mod regions;
mod slots;
pub(crate) mod structural;

pub(crate) use regions::{RegionProgram, Regions};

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
    parser::{self, EchoOptions, Parsed, StructuralSites},
    span::{EchoSpans, FileId},
};

pub(crate) const MAX_GENERATED_SOURCE_BYTES: usize = 8 * 1024 * 1024;

/// A parsed program with whitespace decisions applied by the parser.
#[derive(Debug)]
pub struct Program {
    pub(crate) template: Template,
    pub(crate) structural: structural::StructuralPlan,
    pub(crate) regions: Regions,
    pub(crate) echo_spans: Option<Arc<EchoSpans>>,
    pub(crate) revision: Option<([u8; 32], [u8; 32])>,
    pub(crate) layout_separator: bool,
    pub(crate) read_only: bool,
    pub(crate) read_only_layout: Option<usize>,
    pub(crate) projected_component: bool,
    pub(crate) row_programs: std::collections::HashMap<crate::span::Span, RowProgram>,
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
        let enabled = directives.compile_config.markers().is_some();
        let parsed =
            parser::parse_prepared(file, source, &lexed.tokens, lexed.errors, echo, enabled);
        Self::from_parsed(source, directives, &lexed.tokens, parsed)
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
        let enabled = directives.compile_config.markers().is_some();
        let parsed = parser::parse_prepared(file, source, tokens, Vec::new(), echo, enabled);
        Self::from_parsed(source, directives, tokens, parsed)
    }

    fn from_parsed(
        source: &str,
        directives: &DirectiveTable,
        tokens: &[Token],
        (mut parsed, echo_spans, sites): (Parsed, Option<Arc<EchoSpans>>, StructuralSites),
    ) -> Result<Self> {
        let enabled = directives.compile_config.markers().is_some();
        if let Some(error) = parsed.errors.into_iter().next() {
            return Err(error);
        }
        let mut planner = enabled.then(|| structural::Planner::new(source, tokens, sites));
        nodes(&mut parsed.template.nodes, None, &mut planner, true)?;
        let mut row_programs = std::collections::HashMap::new();
        slots::compile(&parsed.template.nodes, &mut row_programs);
        Ok(Self {
            regions: if directives.has_regions()
                && tokens.iter().any(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Directive(DirectiveName::RegionOpen(..), _)
                    )
                }) {
                Regions::compile(&parsed.template.nodes, source, directives, tokens)?
            } else {
                Regions::default()
            },
            echo_spans,
            revision: None,
            read_only: read_only::nodes(&parsed.template.nodes),
            read_only_layout: read_only::layout(&parsed.template.nodes),
            projected_component: read_only::projected_component(&parsed.template.nodes),
            template: parsed.template,
            structural: planner.map_or_else(Default::default, structural::Planner::finish),
            row_programs,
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
        TokenKind::Tag(tag) => tag.closing || (tag.self_closing && !tag.is_slot()),
        _ => false,
    })
}

// None keeps code-transfer validation unchanged outside regions.
pub(crate) fn plan_recovered(
    source: &str,
    tokens: &[Token],
    nodes_: &mut [Node],
    sites: parser::StructuralSites,
) {
    let mut planner = Some(structural::Planner::new(source, tokens, sites));
    let _ = nodes(nodes_, None, &mut planner, false);
}

// The checker already owns expression validation and must retain parser recovery.
fn nodes(
    nodes: &mut [Node],
    loops: Option<usize>,
    planner: &mut Option<structural::Planner<'_>>,
    validate: bool,
) -> Result<()> {
    let mut previous_echo = None;
    for item in nodes {
        if let Some(planner) = planner.as_mut() {
            planner.visit(item);
        }
        if validate
            && let NodeKind::Text(text) = &mut item.kind
            && previous_echo == Some(item.span.start)
            && text.starts_with('\r')
            && !text.starts_with("\r\n")
        {
            text.remove(0);
        }
        previous_echo = matches!(item.kind, NodeKind::Echo(..)).then_some(item.span.end);
        node(item, loops, planner, validate)?;
    }
    Ok(())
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

fn node(
    node: &mut Node,
    loops: Option<usize>,
    planner: &mut Option<structural::Planner<'_>>,
    validate: bool,
) -> Result<()> {
    macro_rules! validate {
        ($check:expr) => {
            if validate {
                $check?;
            }
        };
    }
    match &mut node.kind {
        NodeKind::Text(_) | NodeKind::Comment | NodeKind::Use(_) => {}
        NodeKind::Echo(_, expr) => validate!(expression(expr, loops)),
        NodeKind::Inline { args, .. } => validate!(expressions(args, loops)),
        NodeKind::Code(stmts) => validate!(statements(stmts, loops)),
        NodeKind::Conditional(branches) => {
            for branch in branches {
                if let Some(test) = &branch.test {
                    validate!(expressions(&test.args, loops));
                }
                nodes(&mut branch.body, loops, planner, validate)?;
            }
        }
        NodeKind::While { test, body } => {
            validate!(expression(test, loops));
            nodes(body, loops, planner, validate)?;
        }
        NodeKind::Loop {
            iterable,
            body,
            empty,
            ..
        } => {
            validate!(expression(iterable, loops));
            nodes(body, loops, planner, validate)?;
            if let Some(empty) = empty {
                nodes(empty, loops, planner, validate)?;
            }
        }
        NodeKind::Switch { value, arms } => {
            validate!(expression(value, loops));
            for arm in arms {
                if let Some(test) = &arm.test {
                    validate!(expression(test, loops));
                }
                nodes(&mut arm.body, loops, planner, validate)?;
            }
        }
        NodeKind::Region(region) => {
            validate!(expressions(&region.args, Some(0)));
            nodes(
                std::sync::Arc::make_mut(&mut region.body),
                Some(0),
                planner,
                validate,
            )?;
        }
        NodeKind::Block { args, body, .. } => {
            validate!(expressions(args, loops));
            nodes(body, loops, planner, validate)?;
        }
        NodeKind::Section {
            name,
            content,
            body,
            ..
        } => {
            validate!(expression(name, loops));
            if let Some(content) = content {
                validate!(expression(content, loops));
            }
            nodes(body, loops, planner, validate)?;
        }
        NodeKind::PushIf(branches) => {
            for branch in branches {
                if let Some(test) = &branch.condition {
                    validate!(expression(test, loops));
                }
                validate!(expression(&branch.stack, loops));
                nodes(&mut branch.body, loops, planner, validate)?;
            }
        }
        NodeKind::Props(props) | NodeKind::Aware(props) => validate!(fields(props, loops)),
        NodeKind::Inject(field) => validate!(fields(std::slice::from_ref(field), loops)),
        NodeKind::Component(component) => {
            validate!(attrs(&component.attributes, loops));
            nodes(&mut component.body, loops, planner, validate)?;
        }
        NodeKind::Slot(slot) => {
            validate!(attrs(&slot.attributes, loops));
            nodes(&mut slot.body, loops, planner, validate)?;
        }
    }
    Ok(())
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
