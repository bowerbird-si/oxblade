//! Dedicated restricted evaluator operating exclusively on a [`CheckedProgram`].

use std::fmt::Write as _;

use serde_json::{Map, Value};

use crate::{
    ast::{
        BinaryOp, ConditionKind, EchoKind, Expr, ExprKind, InlineKind, Literal, LoopKind, Node,
        NodeKind, PatternKind, UnaryOp,
    },
    encode::escape_parts,
};

use super::{
    admit::CheckedProgram,
    budget::EvalMeter,
    diag::RestrictedFailure,
    preflight::{JsonNumber, decode_json_number, numbers_equal},
};

/// Borrowed runtime value in restricted evaluation.
///
/// Never owns or clones JSON collections or strings, and carries no markup trust.
#[derive(Clone, Copy, Debug)]
enum RVal<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    Array(&'a [Value]),
    Object(&'a Map<String, Value>),
}

/// Evaluates an admitted [`CheckedProgram`] over explicit borrowed JSON data.
///
/// Output is buffered privately and returned only on `Ok`.
pub(crate) fn eval_restricted(
    checked: &CheckedProgram,
    data: &Map<String, Value>,
    meter: &mut EvalMeter,
) -> Result<String, RestrictedFailure> {
    let scope_bytes = meter
        .limits
        .eval_depth
        .saturating_mul(size_of::<(&str, RVal<'_>)>());
    meter.phase.charge_owned(scope_bytes, 4, Some(0))?;
    let mut evaluator = Evaluator {
        data,
        scopes: Vec::with_capacity(meter.limits.eval_depth),
        output: String::new(),
        output_cap: 0,
        meter,
    };
    evaluator.exec_nodes(&checked.program().template.nodes)?;
    Ok(evaluator.output)
}

struct Evaluator<'a, 'm> {
    data: &'a Map<String, Value>,
    scopes: Vec<(&'a str, RVal<'a>)>,
    output: String,
    output_cap: usize,
    meter: &'m mut EvalMeter,
}

/// Streaming `fmt::Write` adapter into `Evaluator::write_str` so finite floats of any
/// decimal length (e.g. `1e100`, `f64::MAX`, `-5e-324`) render without fixed-buffer
/// truncation and stop immediately if the output or work budget is exhausted.
struct MeteredFmtWriter<'a, 'b, 'm> {
    eval: &'b mut Evaluator<'a, 'm>,
    offset: u32,
    error: Option<RestrictedFailure>,
}

impl std::fmt::Write for MeteredFmtWriter<'_, '_, '_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        if self.error.is_some() {
            return Err(std::fmt::Error);
        }
        if let Err(failure) = self.eval.write_str(s, self.offset) {
            self.error = Some(failure);
            return Err(std::fmt::Error);
        }
        Ok(())
    }
}

impl<'a> Evaluator<'a, '_> {
    fn write_str(&mut self, text: &str, offset: u32) -> Result<(), RestrictedFailure> {
        if text.is_empty() {
            return Ok(());
        }
        self.meter
            .charge_work(1usize.saturating_add(text.len()), offset)?;
        self.meter.charge_output(text.len(), offset)?;
        let needed = self.output.len().saturating_add(text.len());
        if needed > self.output.capacity() {
            let max_out = self.meter.limits.eval_output;
            let next_cap = needed
                .checked_next_power_of_two()
                .map_or(max_out, |cap| cap.min(max_out).max(needed));
            // Charge the new buffer allocation and prepaid copy/teardown work before growing.
            self.meter
                .phase
                .charge_owned(next_cap, next_cap.max(1), Some(offset))?;
            let old_cap = self.output_cap;
            self.output.reserve_exact(next_cap - self.output.len());
            self.output_cap = self.output.capacity();
            if old_cap > 0 {
                self.meter.phase.release_live(old_cap);
            }
        }
        self.output.push_str(text);
        Ok(())
    }

    fn exec_nodes(&mut self, nodes: &'a [Node]) -> Result<(), RestrictedFailure> {
        for node in nodes {
            self.exec_node(node)?;
        }
        Ok(())
    }

    fn exec_node(&mut self, node: &'a Node) -> Result<(), RestrictedFailure> {
        self.meter.enter_depth(node.span.start)?;
        let result = self.exec_node_inner(node);
        self.meter.leave_depth();
        result
    }

    fn exec_node_inner(&mut self, node: &'a Node) -> Result<(), RestrictedFailure> {
        self.meter.charge_work(1, node.span.start)?;
        match &node.kind {
            NodeKind::Text(text) => self.write_str(text, node.span.start),
            NodeKind::Comment => Ok(()),
            NodeKind::Echo(EchoKind::Escaped | EchoKind::Legacy, expr) => {
                let value = self.eval_expr(expr, false)?;
                match value {
                    RVal::Null => Ok(()),
                    RVal::Bool(b) => {
                        self.write_str(if b { "true" } else { "false" }, expr.span.start)
                    }
                    RVal::Int(i) => {
                        let mut writer = MeteredFmtWriter {
                            eval: self,
                            offset: expr.span.start,
                            error: None,
                        };
                        if write!(&mut writer, "{i}").is_err() {
                            return Err(writer.error.unwrap_or_else(|| {
                                RestrictedFailure::render(
                                    "restricted.format-error",
                                    Some(expr.span.start),
                                    Some(expr.span),
                                )
                            }));
                        }
                        Ok(())
                    }
                    RVal::Float(f) => {
                        let mut writer = MeteredFmtWriter {
                            eval: self,
                            offset: expr.span.start,
                            error: None,
                        };
                        if write!(&mut writer, "{f}").is_err() {
                            return Err(writer.error.unwrap_or_else(|| {
                                RestrictedFailure::render(
                                    "restricted.format-error",
                                    Some(expr.span.start),
                                    Some(expr.span),
                                )
                            }));
                        }
                        Ok(())
                    }
                    RVal::Str(text) => {
                        self.meter
                            .charge_work(1usize.saturating_add(text.len()), expr.span.start)?;
                        escape_parts(text, true, |part| self.write_str(part, expr.span.start))
                    }
                    RVal::Array(_) | RVal::Object(_) => Err(RestrictedFailure::render(
                        "restricted.non-scalar-echo",
                        Some(expr.span.start),
                        Some(expr.span),
                    )),
                }
            }
            NodeKind::Inline { kind, args, .. } => {
                let arg = args.first().ok_or_else(|| {
                    RestrictedFailure::check("restricted.inline-arity", node.span)
                })?;
                let val = self.eval_expr(arg, false)?;
                let flag = match val {
                    RVal::Bool(b) => b,
                    _ => {
                        return Err(RestrictedFailure::render(
                            "restricted.expected-bool",
                            Some(arg.span.start),
                            Some(arg.span),
                        ));
                    }
                };
                match kind {
                    InlineKind::Checked => {
                        if flag {
                            self.write_str("checked", node.span.start)?;
                        }
                        Ok(())
                    }
                    InlineKind::Selected => {
                        if flag {
                            self.write_str("selected", node.span.start)?;
                        }
                        Ok(())
                    }
                    InlineKind::Disabled => {
                        if flag {
                            self.write_str("disabled", node.span.start)?;
                        }
                        Ok(())
                    }
                    InlineKind::Readonly => {
                        if flag {
                            self.write_str("readonly", node.span.start)?;
                        }
                        Ok(())
                    }
                    InlineKind::Required => {
                        if flag {
                            self.write_str("required", node.span.start)?;
                        }
                        Ok(())
                    }
                    InlineKind::Bool => {
                        self.write_str(if flag { "true" } else { "false" }, node.span.start)
                    }
                    _ => Err(RestrictedFailure::check(
                        "restricted.unadmitted-op",
                        node.span,
                    )),
                }
            }
            NodeKind::Conditional(branches) => {
                for branch in branches {
                    self.meter.charge_work(1, branch.span.start)?;
                    match &branch.test {
                        Some(cond) => {
                            let arg = cond.args.first().ok_or_else(|| {
                                RestrictedFailure::check("restricted.condition-arity", branch.span)
                            })?;
                            let val = self.eval_expr(arg, false)?;
                            let flag = match val {
                                RVal::Bool(b) => b,
                                _ => {
                                    return Err(RestrictedFailure::render(
                                        "restricted.expected-bool",
                                        Some(arg.span.start),
                                        Some(arg.span),
                                    ));
                                }
                            };
                            let matched = match cond.kind {
                                ConditionKind::If => flag,
                                ConditionKind::Unless => !flag,
                                _ => {
                                    return Err(RestrictedFailure::check(
                                        "restricted.unadmitted-op",
                                        branch.span,
                                    ));
                                }
                            };
                            if matched {
                                return self.exec_nodes(&branch.body);
                            }
                        }
                        None => {
                            return self.exec_nodes(&branch.body);
                        }
                    }
                }
                Ok(())
            }
            NodeKind::Loop {
                kind: LoopKind::Foreach | LoopKind::Forelse,
                pattern,
                iterable,
                body,
                empty,
            } => {
                let PatternKind::Binding(name) = &pattern.kind else {
                    return Err(RestrictedFailure::check(
                        "restricted.unadmitted-op",
                        pattern.span,
                    ));
                };
                let iter_val = self.eval_expr(iterable, false)?;
                let items = match iter_val {
                    RVal::Array(items) => items,
                    _ => {
                        return Err(RestrictedFailure::render(
                            "restricted.expected-array",
                            Some(iterable.span.start),
                            Some(iterable.span),
                        ));
                    }
                };
                if items.is_empty() {
                    if let Some(empty_body) = empty {
                        self.exec_nodes(empty_body)?;
                    }
                    return Ok(());
                }
                if self.scopes.len() >= self.meter.limits.eval_depth {
                    return Err(RestrictedFailure::limit(
                        "restricted.eval-depth-limit",
                        Some(node.span.start),
                        Some(node.span),
                    ));
                }
                for item in items {
                    self.meter.charge_expansion(1, node.span.start)?;
                    self.meter.charge_iteration(node.span.start)?;
                    let bound = self.decode_json_value(item, node.span.start)?;
                    self.scopes.push((name.as_str(), bound));
                    let step = self.exec_nodes(body);
                    self.scopes.pop();
                    step?;
                }
                Ok(())
            }
            _ => Err(RestrictedFailure::check(
                "restricted.unadmitted-op",
                node.span,
            )),
        }
    }

    fn eval_expr(&mut self, expr: &'a Expr, tolerant: bool) -> Result<RVal<'a>, RestrictedFailure> {
        self.meter.enter_depth(expr.span.start)?;
        let result = self.eval_expr_inner(expr, tolerant);
        self.meter.leave_depth();
        result
    }

    fn eval_expr_inner(
        &mut self,
        expr: &'a Expr,
        tolerant: bool,
    ) -> Result<RVal<'a>, RestrictedFailure> {
        self.meter.charge_work(1, expr.span.start)?;
        match &expr.kind {
            ExprKind::Literal(lit) => match lit {
                Literal::Null => Ok(RVal::Null),
                Literal::Bool(b) => Ok(RVal::Bool(*b)),
                Literal::Int(i) => Ok(RVal::Int(*i)),
                Literal::Float(f) => {
                    if f.is_finite() {
                        Ok(RVal::Float(*f))
                    } else {
                        Err(RestrictedFailure::render(
                            "restricted.non-finite-float",
                            Some(expr.span.start),
                            Some(expr.span),
                        ))
                    }
                }
                Literal::String(s) => Ok(RVal::Str(s.as_str())),
            },
            ExprKind::Path(segments) => {
                let [name] = segments.as_slice() else {
                    return Err(RestrictedFailure::check(
                        "restricted.qualified-path",
                        expr.span,
                    ));
                };
                // Check enclosing loop bindings innermost-first.
                for &(bound_name, val) in self.scopes.iter().rev() {
                    self.meter.charge_work(1, expr.span.start)?;
                    if bound_name.len() == name.len() {
                        self.meter.charge_work(name.len(), expr.span.start)?;
                        if bound_name == name.as_str() {
                            return Ok(val);
                        }
                    }
                }
                // Explicitly charged scan over supplied JSON root data only.
                // No ambient `errors`, `user`, `loop`, constants, or helpers.
                if let Some(value) = self.lookup_object(self.data, name, expr.span.start)? {
                    return self.decode_json_value(value, expr.span.start);
                }
                if tolerant {
                    Ok(RVal::Null)
                } else {
                    Err(RestrictedFailure::render(
                        "restricted.missing-variable",
                        Some(expr.span.start),
                        Some(expr.span),
                    ))
                }
            }
            ExprKind::Field {
                receiver,
                name,
                optional,
            } => {
                let allow_absent = tolerant || *optional;
                let base = self.eval_expr(receiver, allow_absent)?;
                match base {
                    RVal::Null => {
                        if allow_absent {
                            Ok(RVal::Null)
                        } else {
                            Err(RestrictedFailure::render(
                                "restricted.null-field-receiver",
                                Some(expr.span.start),
                                Some(expr.span),
                            ))
                        }
                    }
                    RVal::Object(map) => {
                        if let Some(value) = self.lookup_object(map, name, expr.span.start)? {
                            self.decode_json_value(value, expr.span.start)
                        } else if allow_absent {
                            Ok(RVal::Null)
                        } else {
                            Err(RestrictedFailure::render(
                                "restricted.missing-field",
                                Some(expr.span.start),
                                Some(expr.span),
                            ))
                        }
                    }
                    _ => Err(RestrictedFailure::render(
                        "restricted.invalid-field-receiver",
                        Some(expr.span.start),
                        Some(expr.span),
                    )),
                }
            }
            ExprKind::Index {
                receiver,
                index,
                optional,
            } => {
                let allow_absent = tolerant || *optional;
                let base = self.eval_expr(receiver, allow_absent)?;
                if matches!(base, RVal::Null) {
                    if allow_absent {
                        return Ok(RVal::Null);
                    }
                    return Err(RestrictedFailure::render(
                        "restricted.null-index-receiver",
                        Some(expr.span.start),
                        Some(expr.span),
                    ));
                }
                if !matches!(base, RVal::Array(_) | RVal::Object(_)) {
                    return Err(RestrictedFailure::render(
                        "restricted.invalid-index-receiver",
                        Some(expr.span.start),
                        Some(expr.span),
                    ));
                }
                let key = self.eval_expr(index, false)?;
                match (base, key) {
                    (RVal::Array(items), RVal::Int(idx)) => {
                        if idx < 0 {
                            return Err(RestrictedFailure::render(
                                "restricted.invalid-index",
                                Some(index.span.start),
                                Some(index.span),
                            ));
                        }
                        let idx_usize = usize::try_from(idx).ok();
                        if let Some(item) = idx_usize.and_then(|i| items.get(i)) {
                            self.decode_json_value(item, expr.span.start)
                        } else if allow_absent {
                            Ok(RVal::Null)
                        } else {
                            Err(RestrictedFailure::render(
                                "restricted.index-out-of-bounds",
                                Some(expr.span.start),
                                Some(expr.span),
                            ))
                        }
                    }
                    (RVal::Array(_), _) => Err(RestrictedFailure::render(
                        "restricted.invalid-index",
                        Some(index.span.start),
                        Some(index.span),
                    )),
                    (RVal::Object(map), RVal::Str(key_str)) => {
                        if let Some(value) = self.lookup_object(map, key_str, expr.span.start)? {
                            self.decode_json_value(value, expr.span.start)
                        } else if allow_absent {
                            Ok(RVal::Null)
                        } else {
                            Err(RestrictedFailure::render(
                                "restricted.missing-key",
                                Some(expr.span.start),
                                Some(expr.span),
                            ))
                        }
                    }
                    (RVal::Object(_), _) => Err(RestrictedFailure::render(
                        "restricted.invalid-index",
                        Some(index.span.start),
                        Some(index.span),
                    )),
                    (_, _) => Err(RestrictedFailure::render(
                        "restricted.invalid-index-receiver",
                        Some(expr.span.start),
                        Some(expr.span),
                    )),
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Not,
                value,
            } => {
                let operand = self.eval_expr(value, false)?;
                match operand {
                    RVal::Bool(b) => Ok(RVal::Bool(!b)),
                    _ => Err(RestrictedFailure::render(
                        "restricted.expected-bool",
                        Some(value.span.start),
                        Some(value.span),
                    )),
                }
            }
            ExprKind::Binary { op, left, right } => match op {
                BinaryOp::Coalesce => {
                    let lhs = self.eval_expr(left, true)?;
                    if matches!(lhs, RVal::Null) {
                        self.eval_expr(right, tolerant)
                    } else {
                        self.meter.charge_work(1, expr.span.start)?;
                        Ok(lhs)
                    }
                }
                BinaryOp::And => {
                    let lhs = self.eval_expr(left, false)?;
                    let RVal::Bool(lhs_bool) = lhs else {
                        return Err(RestrictedFailure::render(
                            "restricted.expected-bool",
                            Some(left.span.start),
                            Some(left.span),
                        ));
                    };
                    if !lhs_bool {
                        self.meter.charge_work(1, expr.span.start)?;
                        return Ok(RVal::Bool(false));
                    }
                    let rhs = self.eval_expr(right, false)?;
                    match rhs {
                        RVal::Bool(rhs_bool) => Ok(RVal::Bool(rhs_bool)),
                        _ => Err(RestrictedFailure::render(
                            "restricted.expected-bool",
                            Some(right.span.start),
                            Some(right.span),
                        )),
                    }
                }
                BinaryOp::Or => {
                    let lhs = self.eval_expr(left, false)?;
                    let RVal::Bool(lhs_bool) = lhs else {
                        return Err(RestrictedFailure::render(
                            "restricted.expected-bool",
                            Some(left.span.start),
                            Some(left.span),
                        ));
                    };
                    if lhs_bool {
                        self.meter.charge_work(1, expr.span.start)?;
                        return Ok(RVal::Bool(true));
                    }
                    let rhs = self.eval_expr(right, false)?;
                    match rhs {
                        RVal::Bool(rhs_bool) => Ok(RVal::Bool(rhs_bool)),
                        _ => Err(RestrictedFailure::render(
                            "restricted.expected-bool",
                            Some(right.span.start),
                            Some(right.span),
                        )),
                    }
                }
                BinaryOp::Eq | BinaryOp::Ne => {
                    let lhs = self.eval_expr(left, false)?;
                    let rhs = self.eval_expr(right, false)?;
                    let eq = self.eval_eq(lhs, rhs, expr.span)?;
                    Ok(RVal::Bool(if matches!(op, BinaryOp::Eq) {
                        eq
                    } else {
                        !eq
                    }))
                }
                _ => Err(RestrictedFailure::check(
                    "restricted.unadmitted-op",
                    expr.span,
                )),
            },
            _ => Err(RestrictedFailure::check(
                "restricted.unadmitted-op",
                expr.span,
            )),
        }
    }

    /// Explicitly charged linear scan of a JSON object so every traversed entry and
    /// examined key byte is accounted for independently of map implementation details.
    fn lookup_object(
        &mut self,
        map: &'a Map<String, Value>,
        key: &str,
        offset: u32,
    ) -> Result<Option<&'a Value>, RestrictedFailure> {
        self.meter.charge_work(1, offset)?;
        for (entry_key, entry_val) in map.iter() {
            self.meter.charge_work(1, offset)?;
            if entry_key.len() == key.len() {
                self.meter.charge_work(key.len(), offset)?;
                if entry_key.as_str() == key {
                    return Ok(Some(entry_val));
                }
            }
        }
        Ok(None)
    }

    fn decode_json_value(
        &mut self,
        value: &'a Value,
        offset: u32,
    ) -> Result<RVal<'a>, RestrictedFailure> {
        match value {
            Value::Null => Ok(RVal::Null),
            Value::Bool(b) => Ok(RVal::Bool(*b)),
            Value::Number(num) => {
                let decoded = decode_json_number(
                    num,
                    self.meter.limits.json_max_number_bytes,
                    &mut self.meter.phase,
                    Some(offset),
                )?;
                Ok(match decoded {
                    JsonNumber::Int(i) => RVal::Int(i),
                    JsonNumber::Float(f) => RVal::Float(f),
                })
            }
            Value::String(s) => Ok(RVal::Str(s.as_str())),
            Value::Array(items) => Ok(RVal::Array(items.as_slice())),
            Value::Object(map) => Ok(RVal::Object(map)),
        }
    }

    fn eval_eq(
        &mut self,
        lhs: RVal<'a>,
        rhs: RVal<'a>,
        span: crate::span::Span,
    ) -> Result<bool, RestrictedFailure> {
        match (lhs, rhs) {
            (RVal::Null, RVal::Null) => Ok(true),
            (RVal::Bool(a), RVal::Bool(b)) => Ok(a == b),
            (RVal::Str(a), RVal::Str(b)) => {
                self.meter.charge_work(1, span.start)?;
                if a.len() != b.len() {
                    return Ok(false);
                }
                // Charge the full compared byte length BEFORE reading the strings.
                self.meter.charge_work(a.len(), span.start)?;
                Ok(a.as_bytes() == b.as_bytes())
            }
            (RVal::Int(a), RVal::Int(b)) => Ok(a == b),
            (RVal::Float(a), RVal::Float(b)) => {
                Ok(numbers_equal(JsonNumber::Float(a), JsonNumber::Float(b)))
            }
            (RVal::Int(a), RVal::Float(b)) => {
                Ok(numbers_equal(JsonNumber::Int(a), JsonNumber::Float(b)))
            }
            (RVal::Float(a), RVal::Int(b)) => {
                Ok(numbers_equal(JsonNumber::Float(a), JsonNumber::Int(b)))
            }
            _ => Err(RestrictedFailure::render(
                "restricted.incomparable-values",
                Some(span.start),
                Some(span),
            )),
        }
    }
}
