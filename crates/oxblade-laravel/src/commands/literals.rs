//! Conservative dependency candidates, independent of the checker's diagnostics.

use oxblade::{
    ast::{
        AttributePart, Block, ComponentAttr, ComponentAttrKind, DirectiveName, Expr, ExprKind,
        FieldDecl, Literal, MapKey, Node, NodeKind, Pattern, PatternKind, Stmt, StmtKind,
    },
    lexer::{DirectiveTable, Mode, TokenKind, lex},
    span::FileId,
};

pub(super) fn visit(nodes: &[Node], literal: &mut impl FnMut(&str)) {
    for node in nodes {
        match &node.kind {
            NodeKind::Echo(_, expr) => expression(expr, literal),
            NodeKind::Inline { args, .. } => expressions(args, literal),
            NodeKind::Block { args, body, .. } => {
                expressions(args, literal);
                visit(body, literal);
            }
            NodeKind::Component(component) => {
                attributes(&component.attributes, literal);
                visit(&component.body, literal);
            }
            NodeKind::Slot(slot) => {
                attributes(&slot.attributes, literal);
                visit(&slot.body, literal);
            }
            NodeKind::Conditional(branches) => {
                for branch in branches {
                    if let Some(test) = &branch.test {
                        expressions(&test.args, literal);
                    }
                    visit(&branch.body, literal);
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
                visit(body, literal);
                if let Some(empty) = empty {
                    visit(empty, literal);
                }
            }
            NodeKind::While { test, body } => {
                expression(test, literal);
                visit(body, literal);
            }
            NodeKind::Switch { value, arms } => {
                expression(value, literal);
                for arm in arms {
                    optional(&arm.test, literal);
                    visit(&arm.body, literal);
                }
            }
            NodeKind::PushIf(branches) => {
                for branch in branches {
                    optional(&branch.condition, literal);
                    expression(&branch.stack, literal);
                    visit(&branch.body, literal);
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
                visit(body, literal);
            }
            NodeKind::Region(region) => {
                expressions(&region.args, literal);
                visit(&region.body, literal);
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

// PHP blocks are deliberately opaque to the Rust parser and still fail validation.
// Reuse the Blade lexer's block boundaries to find quoted dependency names without
// parsing, translating, or evaluating PHP.
pub(super) fn opaque_php(source: &str, literal: &mut impl FnMut(&str)) {
    if !source.contains("<?")
        && !source
            .as_bytes()
            .windows(4)
            .any(|window| window.eq_ignore_ascii_case(b"@php"))
    {
        return;
    }
    for token in lex(
        FileId(0),
        source,
        &DirectiveTable::default(),
        Mode::Lossless,
    )
    .tokens
    {
        let span = match token.kind {
            TokenKind::Php(span)
            | TokenKind::RawPhp(span)
            | TokenKind::Directive(DirectiveName::Php, Some(span)) => span,
            _ => continue,
        };
        if let Some(body) = span.slice(source) {
            php_strings(body, literal);
        }
    }
}

fn php_strings(source: &str, literal: &mut impl FnMut(&str)) {
    let mut bytes = source.bytes().enumerate().peekable();
    while let Some((at, byte)) = bytes.next() {
        match (byte, bytes.peek().map(|(_, next)| *next)) {
            (b'/', Some(b'/')) | (b'#', _) => {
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
                        if !escaped && quote != b'`' {
                            literal(&source[at + 1..end]);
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
