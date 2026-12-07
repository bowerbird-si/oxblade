//! Conservative dependency candidates, independent of the checker's diagnostics.

use oxblade::{
    ast::{
        AttributePart, Block, ComponentAttr, ComponentAttrKind, DirectiveName, Expr, ExprKind,
        FieldDecl, InlineKind, Literal, MapKey, Node, NodeKind, Pattern, PatternKind, Stmt,
        StmtKind,
    },
    lexer::{DirectiveTable, Mode, Token, TokenKind, lex},
    span::{FileId, Span},
    syntax::parse_expression,
};

pub(super) fn visit(
    nodes: &[Node],
    directive: &mut impl FnMut(&str),
    literal: &mut impl FnMut(&str),
) {
    for node in nodes {
        match &node.kind {
            NodeKind::Echo(_, expr) => expression(expr, literal),
            NodeKind::Inline { kind, args, .. } => {
                if let InlineKind::Custom(name) = kind {
                    directive(name);
                }
                expressions(args, literal);
            }
            NodeKind::Block { args, body, .. } => {
                expressions(args, literal);
                visit(body, directive, literal);
            }
            NodeKind::Component(component) => {
                literal(&component.name);
                attributes(&component.attributes, literal);
                visit(&component.body, directive, literal);
            }
            NodeKind::Slot(slot) => {
                attributes(&slot.attributes, literal);
                visit(&slot.body, directive, literal);
            }
            NodeKind::Conditional(branches) => {
                for branch in branches {
                    if let Some(test) = &branch.test {
                        expressions(&test.args, literal);
                    }
                    visit(&branch.body, directive, literal);
                }
            }
            NodeKind::Loop {
                pattern: binding,
                iterable,
                body,
                empty,
                ..
            } => {
                pattern(binding, literal);
                expression(iterable, literal);
                visit(body, directive, literal);
                if let Some(empty) = empty {
                    visit(empty, directive, literal);
                }
            }
            NodeKind::While { test, body } => {
                expression(test, literal);
                visit(body, directive, literal);
            }
            NodeKind::Switch { value, arms } => {
                expression(value, literal);
                for arm in arms {
                    optional(&arm.test, literal);
                    visit(&arm.body, directive, literal);
                }
            }
            NodeKind::PushIf(branches) => {
                for branch in branches {
                    optional(&branch.condition, literal);
                    expression(&branch.stack, literal);
                    visit(&branch.body, directive, literal);
                }
            }
            NodeKind::Section {
                name,
                content,
                body,
                ..
            } => {
                expression(name, literal);
                optional(content, literal);
                visit(body, directive, literal);
            }
            NodeKind::Region(region) => {
                expressions(&region.args, literal);
                visit(&region.body, directive, literal);
            }
            NodeKind::Code(code) => statements(code, literal),
            NodeKind::Props(fields) | NodeKind::Aware(fields) => defaults(fields, literal),
            NodeKind::Inject(field) => defaults(std::slice::from_ref(field), literal),
            _ => {}
        }
    }
}

fn optional(expr: &Option<Expr>, literal: &mut impl FnMut(&str)) {
    if let Some(expr) = expr {
        expression(expr, literal);
    }
}

fn defaults(fields: &[FieldDecl], literal: &mut impl FnMut(&str)) {
    for field in fields {
        optional(&field.default, literal);
    }
}

fn attributes(attributes: &[ComponentAttr], literal: &mut impl FnMut(&str)) {
    for attribute in attributes {
        match &attribute.kind {
            ComponentAttrKind::Bound { value, .. }
            | ComponentAttrKind::Spread(value)
            | ComponentAttrKind::Class(value)
            | ComponentAttrKind::Style(value) => expression(value, literal),
            ComponentAttrKind::Literal { parts, .. }
            | ComponentAttrKind::Escaped {
                parts: Some(parts), ..
            } => {
                for part in parts {
                    match part {
                        AttributePart::Text(text) => literal(text),
                        AttributePart::Echo(_, value) => expression(value, literal),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

// Read each authored token's operands before expansion can erase them. PHP
// remains opaque and is never executed; only direct quoted names are collected.
pub(super) fn authored(source: &str, tokens: Vec<Token>, literal: &mut impl FnMut(&str)) {
    for token in tokens {
        let span = match token.kind {
            TokenKind::Php(span)
            | TokenKind::RawPhp(span)
            | TokenKind::Directive(DirectiveName::Php, Some(span)) => {
                if let Some(body) = span.slice(source) {
                    quoted(body, false, literal);
                }
                continue;
            }
            TokenKind::Code(span)
            | TokenKind::Echo(_, span)
            | TokenKind::Directive(_, Some(span)) => span,
            TokenKind::Tag(tag) if !tag.closing => {
                if let Some(attributes) = tag.attributes.slice(source) {
                    quoted(attributes, true, literal);
                    if attributes.contains('{') {
                        // Tag tokens keep attribute echoes inside their operand span.
                        for token in lex(
                            FileId(0),
                            attributes,
                            &DirectiveTable::default(),
                            Mode::Template,
                        )
                        .tokens
                        {
                            if let TokenKind::Echo(_, expr) = token.kind
                                && let Some(expr) = expr.slice(attributes)
                            {
                                quoted(expr, true, literal);
                            }
                        }
                    }
                }
                continue;
            }
            _ => continue,
        };
        if let Some(operand) = span.slice(source) {
            quoted(operand, true, literal);
        }
    }
}

fn quoted(source: &str, rust: bool, literal: &mut impl FnMut(&str)) {
    let mut bytes = source.bytes().enumerate().peekable();
    while let Some((at, byte)) = bytes.next() {
        match (byte, bytes.peek().map(|(_, next)| *next)) {
            (b'/', Some(b'/')) | (b'#', _) if byte != b'#' || !rust => {
                for (_, byte) in bytes.by_ref() {
                    if matches!(byte, b'\r' | b'\n') {
                        break;
                    }
                }
            }
            (b'/', Some(b'*')) => {
                bytes.next();
                let mut star = false;
                for (_, byte) in bytes.by_ref() {
                    if star && byte == b'/' {
                        break;
                    }
                    star = byte == b'*';
                }
            }
            (quote @ (b'\'' | b'"' | b'`'), _) => {
                let mut escaped = false;
                while let Some((end, byte)) = bytes.next() {
                    if byte == b'\\' {
                        escaped = true;
                        bytes.next();
                    } else if byte == quote {
                        if quote != b'`' {
                            if !escaped {
                                literal(&source[at + 1..end]);
                            } else if rust
                                && let Ok(expr) = parse_expression(
                                    source,
                                    Span::new(FileId(0), at as u32, end as u32 + 1),
                                )
                                && let ExprKind::Literal(Literal::String(text)) = &expr.kind
                            {
                                literal(text);
                            }
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
}

fn expressions(args: &[Expr], literal: &mut impl FnMut(&str)) {
    for arg in args {
        expression(arg, literal);
    }
}

fn expression(expr: &Expr, literal: &mut impl FnMut(&str)) {
    match &expr.kind {
        ExprKind::Literal(Literal::String(text)) => literal(text),
        ExprKind::List(items) | ExprKind::Tuple(items) => expressions(items, literal),
        ExprKind::Map(entries) => {
            for (key, value) in entries {
                match key {
                    MapKey::Static(text) => literal(text),
                    MapKey::Computed(key) => expression(key, literal),
                    _ => {}
                }
                expression(value, literal);
            }
        }
        ExprKind::ConditionalEntry { value, condition }
        | ExprKind::Binary {
            left: value,
            right: condition,
            ..
        }
        | ExprKind::Index {
            receiver: value,
            index: condition,
            ..
        } => {
            expression(value, literal);
            expression(condition, literal);
        }
        ExprKind::NamedArgument { value, .. }
        | ExprKind::Field {
            receiver: value, ..
        }
        | ExprKind::Try(value)
        | ExprKind::Cast { value, .. }
        | ExprKind::Unary { value, .. } => expression(value, literal),
        ExprKind::Call { callee, args }
        | ExprKind::Method {
            receiver: callee,
            args,
            ..
        } => {
            expression(callee, literal);
            expressions(&args.values, literal);
        }
        ExprKind::Range { start, end, .. } => {
            for endpoint in start.iter().chain(end) {
                expression(endpoint, literal);
            }
        }
        ExprKind::If {
            test,
            then,
            otherwise,
        } => {
            expression(test, literal);
            block(then, literal);
            if let Some(otherwise) = otherwise {
                expression(otherwise, literal);
            }
        }
        ExprKind::Block(body) => block(body, literal),
        ExprKind::Match { value, arms } => {
            expression(value, literal);
            for arm in arms {
                pattern(&arm.pattern, literal);
                if let Some(guard) = &arm.guard {
                    expression(guard, literal);
                }
                expression(&arm.value, literal);
            }
        }
        ExprKind::Closure { params, body } => {
            for param in params {
                pattern(param, literal);
            }
            expression(body, literal);
        }
        _ => {}
    }
}

fn pattern(pat: &Pattern, literal: &mut impl FnMut(&str)) {
    match &pat.kind {
        PatternKind::Literal(Literal::String(text)) => literal(text),
        PatternKind::Tuple(items) | PatternKind::List(items) | PatternKind::Or(items) => {
            for item in items {
                pattern(item, literal);
            }
        }
        _ => {}
    }
}

fn block(body: &Block, literal: &mut impl FnMut(&str)) {
    statements(&body.statements, literal);
    if let Some(tail) = &body.tail {
        expression(tail, literal);
    }
}

fn statements(statements: &[Stmt], literal: &mut impl FnMut(&str)) {
    for statement in statements {
        match &statement.kind {
            StmtKind::Let {
                pattern: binding,
                value,
                ..
            } => {
                pattern(binding, literal);
                expression(value, literal);
            }
            StmtKind::Expr(value) => expression(value, literal),
            StmtKind::Assign { target, value, .. } => {
                expression(target, literal);
                expression(value, literal);
            }
            StmtKind::For {
                pattern: binding,
                iterable,
                body,
            } => {
                pattern(binding, literal);
                expression(iterable, literal);
                block(body, literal);
            }
            StmtKind::While { test, body } => {
                expression(test, literal);
                block(body, literal);
            }
            _ => {}
        }
    }
}
