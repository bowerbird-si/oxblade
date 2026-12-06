//! Conservative dependency candidates, independent of the checker's diagnostics.

use oxblade::ast::{
    AttributePart, Block, BlockKind, ComponentAttrKind, Expr, ExprKind, InlineKind, Literal,
    MapKey, Node, NodeKind, Pattern, PatternKind, StmtKind,
};

pub(super) fn visit(
    nodes: &[Node],
    include_alias: &impl Fn(&str) -> bool,
    literal: &mut impl FnMut(&str),
) {
    for node in nodes {
        match &node.kind {
            NodeKind::Inline { kind, args, .. } if view_directive(kind, include_alias) => {
                expressions(args, literal);
            }
            NodeKind::Block { kind, args, body } => {
                if matches!(kind, BlockKind::Component | BlockKind::ComponentFirst) {
                    expressions(args, literal);
                }
                visit(body, include_alias, literal);
            }
            NodeKind::Component(component) => {
                for attribute in &component.attributes {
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
                visit(&component.body, include_alias, literal);
            }
            NodeKind::Conditional(branches) => {
                for branch in branches {
                    visit(&branch.body, include_alias, literal);
                }
            }
            NodeKind::Loop { body, empty, .. } => {
                visit(body, include_alias, literal);
                if let Some(empty) = empty {
                    visit(empty, include_alias, literal);
                }
            }
            NodeKind::Switch { arms, .. } => {
                for arm in arms {
                    visit(&arm.body, include_alias, literal);
                }
            }
            NodeKind::PushIf(branches) => {
                for branch in branches {
                    visit(&branch.body, include_alias, literal);
                }
            }
            NodeKind::While { body, .. } | NodeKind::Section { body, .. } => {
                visit(body, include_alias, literal);
            }
            NodeKind::Region(region) => visit(&region.body, include_alias, literal),
            NodeKind::Slot(slot) => visit(&slot.body, include_alias, literal),
            _ => {}
        }
    }
}

fn view_directive(kind: &InlineKind, include_alias: &impl Fn(&str) -> bool) -> bool {
    use InlineKind::*;
    match kind {
        Include | IncludeIf | IncludeWhen | IncludeUnless | IncludeFirst | IncludeIsolated
        | Each | Extends | ExtendsFirst => true,
        Custom(name) => name.eq_ignore_ascii_case("livewire") || include_alias(name),
        _ => false,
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
    for statement in &body.statements {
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
    if let Some(tail) = &body.tail {
        expression(tail, literal);
    }
}
