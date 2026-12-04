use crate::ast::{
    Condition, ConditionKind, Expr, ExprKind, FieldDecl, InlineKind, Literal, Node, NodeKind,
};

pub(crate) fn nodes(nodes: &[Node]) -> bool {
    nodes.iter().all(node)
}

pub(super) fn layout(nodes: &[Node]) -> Option<usize> {
    let mut layout = None;
    for (index, item) in nodes.iter().enumerate() {
        if let NodeKind::Inline {
            kind: InlineKind::Extends,
            args,
            ..
        } = &item.kind
            && let [name] = args.as_slice()
            && literal_string(name).is_some()
            && layout.is_none()
        {
            layout = Some(index);
        } else if !node(item) {
            return None;
        }
    }
    layout
}

pub(crate) fn literal_string(expr: &Expr) -> Option<&str> {
    if let ExprKind::Literal(Literal::String(text)) = &expr.kind {
        return Some(text);
    }
    None
}

fn node(node: &Node) -> bool {
    match &node.kind {
        NodeKind::Text(_) | NodeKind::Comment => true,
        NodeKind::Echo(_, expr) => can_read(expr),
        NodeKind::Conditional(branches) => branches.iter().all(|branch| {
            branch
                .test
                .as_ref()
                .is_none_or(|test| test_operand(test).is_some())
                && self::nodes(&branch.body)
        }),
        NodeKind::Section {
            name,
            body,
            content,
            ..
        } => literal_string(name).is_some() && content.is_none() && nodes(body),
        NodeKind::Inline {
            kind: InlineKind::Yield,
            args,
            ..
        } => {
            matches!(args.as_slice(), [name] if literal_string(name).is_some())
        }
        _ => false,
    }
}

pub(crate) fn test_operand(test: &Condition) -> Option<(&Expr, bool)> {
    match (&test.kind, test.args.as_slice()) {
        (ConditionKind::If | ConditionKind::Unless, [expr]) if can_read(expr) => {
            Some((expr, test.kind == ConditionKind::If))
        }
        _ => None,
    }
}

fn can_read(expr: &Expr) -> bool {
    if let ExprKind::Field {
        receiver,
        optional: false,
        ..
    } = &expr.kind
    {
        return name(receiver).is_some_and(|name| name != "loop");
    }
    name(expr).is_some()
}

pub(crate) fn name(expr: &Expr) -> Option<&str> {
    if let ExprKind::Path(path) = &expr.kind
        && let [name] = path.as_slice()
    {
        return Some(name);
    }
    None
}

pub(super) fn projected_component(output: &[Node]) -> bool {
    let [
        Node {
            kind: NodeKind::Props(props),
            ..
        },
        body @ ..,
    ] = output
    else {
        return false;
    };
    props.iter().enumerate().all(|(i, prop)| {
        prop.default.is_none()
            && !matches!(prop.name.as_str(), "attributes" | "slot")
            && prop
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && !prop.name.starts_with('_')
            && !prop.name.contains("__")
            && !declares(&props[..i], &prop.name)
    }) && body.iter().all(|node| match &node.kind {
        NodeKind::Text(_) | NodeKind::Comment => true,
        NodeKind::Echo(_, expr) => name(expr).is_some_and(|name| declares(props, name)),
        _ => false,
    })
}

fn declares(props: &[FieldDecl], name: &str) -> bool {
    props.iter().any(|prop| prop.name == name)
}
