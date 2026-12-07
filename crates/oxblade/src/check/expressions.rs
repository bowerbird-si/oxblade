use super::types::{Environment, Place, Ty, union};
use super::{DiagnosticKind, Fix, Run};
use crate::ast::{
    AssignOp, BinaryOp, Block, Expr, ExprKind, Literal, MapKey, Pattern, PatternKind, Stmt,
    StmtKind, UnaryOp,
};
use crate::shape::TypeDesc;
use crate::span::Span;
use std::collections::BTreeMap;

pub(super) fn string(expr: &Expr) -> Option<&str> {
    match &expr.kind {
        ExprKind::Literal(Literal::String(s)) => Some(s),
        _ => None,
    }
}

pub(super) fn integer(expr: &Expr) -> Option<i64> {
    match &expr.kind {
        ExprKind::Literal(Literal::Int(i)) => Some(*i),
        ExprKind::Unary {
            op: UnaryOp::Negate,
            value,
        } => integer(value)?.checked_neg(),
        _ => None,
    }
}

pub(super) fn operand(expr: &Expr) -> &Expr {
    match &expr.kind {
        ExprKind::NamedArgument { value, .. } => value,
        _ => expr,
    }
}

impl Run<'_, '_> {
    pub(super) fn expr(&mut self, expr: &Expr, env: &mut Environment) -> Ty {
        self.expression(expr, env, false)
    }

    pub(super) fn guarded(&mut self, expr: &Expr, env: &mut Environment) -> Ty {
        self.expression(expr, env, true)
    }

    fn expression(&mut self, expr: &Expr, env: &mut Environment, guard: bool) -> Ty {
        let span = expr.span;
        let ty = match &expr.kind {
            ExprKind::Literal(literal) => Ty::literal(literal),
            ExprKind::Path(path) => self.name(path, span, env, guard),
            ExprKind::List(list) => {
                Ty::ListLiteral(list.iter().map(|elt| self.expr(elt, env)).collect())
            }
            ExprKind::Tuple(items) => {
                Ty::Tuple(items.iter().map(|elt| self.expr(elt, env)).collect())
            }
            ExprKind::Map(entries) => {
                let mut fields = BTreeMap::new();
                let mut dynamic = false;
                let mut keys = Ty::Infer;
                let mut values = Ty::Infer;
                for (key, value) in entries {
                    let ty = self.expr(value, env);
                    let name = match key {
                        MapKey::Static(name) => Some(name.as_str()),
                        MapKey::Computed(expr) => string(expr),
                    };
                    if let Some(name) = name {
                        keys = union(keys, Ty::String);
                        fields.insert(name.into(), ty.clone());
                    } else if let MapKey::Computed(key) = key {
                        dynamic = true;
                        let k = self.expr(key, env);
                        self.require(
                            &k,
                            &Ty::Union(vec![Ty::String, Ty::Int]),
                            key.span,
                            "map-key",
                        );
                        keys = union(keys, k);
                    }
                    values = union(values, ty);
                }
                if dynamic {
                    Ty::map(keys, values)
                } else {
                    Ty::Record(fields)
                }
            }
            ExprKind::ConditionalEntry { value, condition } => {
                self.condition(condition, env);
                let value = self.expr(value, env);
                match condition.kind {
                    ExprKind::Literal(Literal::Bool(true)) => value,
                    ExprKind::Literal(Literal::Bool(false)) => Ty::Null,
                    _ => value.optional(),
                }
            }
            ExprKind::NamedArgument { value, .. } => self.expr(value, env),
            ExprKind::Field {
                receiver,
                name,
                optional,
            } => {
                let ty = self.expression(receiver, env, guard || *optional);
                let may_be_missing = self.potentially_missing(&ty);
                let base = self.access_receiver(&ty, receiver.span, guard || *optional, false);
                let name_span = self
                    .config
                    .sources
                    .rewritten_field_name(span, receiver.span)
                    .unwrap_or_else(|| {
                        Span::new(
                            span.file,
                            span.end.saturating_sub(name.len() as u32),
                            span.end,
                        )
                    });
                let ty = self.read_field(&base, name, name_span, guard || *optional);
                if *optional || guard && may_be_missing {
                    ty.optional()
                } else {
                    ty
                }
            }
            ExprKind::Index {
                receiver,
                index,
                optional,
            } => {
                let ty = self.expression(receiver, env, guard || *optional);
                let key = self.expr(index, env);
                let may_be_missing = self.potentially_missing(&ty);
                let base = self.access_receiver(&ty, receiver.span, guard || *optional, false);
                let guarded = guard
                    || *optional
                    || Place::of(expr).is_some_and(|place| env.narrowed.contains(&place));
                let ty = self.index(&base, &key, index, guarded);
                if *optional || guard && may_be_missing {
                    ty.optional()
                } else {
                    ty
                }
            }
            ExprKind::Call { callee, args } => self.call(callee, args, span, env),
            ExprKind::Method {
                receiver,
                name,
                optional,
                args,
            } => {
                let ty = self.expression(receiver, env, guard || *optional);
                let guarded = guard || *optional;
                let may_be_missing = self.potentially_missing(&ty);
                let base = self.access_receiver(
                    &ty,
                    receiver.span,
                    guarded,
                    !guarded && matches!(name.as_str(), "is_some" | "is_none" | "unwrap_or"),
                );
                if guarded && base == Ty::Null {
                    for arg in &args.values {
                        self.expr(arg, env);
                    }
                    Ty::Null
                } else {
                    let result = self.method(receiver, &base, name, args, span, env);
                    if *optional || guard && may_be_missing {
                        result.optional()
                    } else {
                        result
                    }
                }
            }
            ExprKind::Try(value) => {
                let ty = self.expr(value, env);
                match self.resolve(&ty) {
                    Ty::Option(inner) => *inner,
                    ty if ty.unknown() => ty,
                    other => {
                        self.error(
                            "invalid-try",
                            span,
                            format!("`?` requires a fallible value, found {}", other.label()),
                        );
                        Ty::Error
                    }
                }
            }
            ExprKind::Cast { value, ty } => {
                let actual = self.expr(value, env);
                let expected = match ty.as_str() {
                    "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64"
                    | "usize" => Some(Ty::Int),
                    "f32" | "f64" => Some(Ty::Float),
                    _ => None,
                };
                if let Some(expected @ (Ty::Int | Ty::Float)) = expected
                    && (matches!(self.resolve(&actual), Ty::Int | Ty::Float) || actual.unknown())
                {
                    expected
                } else {
                    self.error(
                        "invalid-cast",
                        span,
                        format!("cannot cast {} to `{ty}`", self.type_name(&actual)),
                    );
                    Ty::Error
                }
            }
            ExprKind::Unary { op, value } => match op {
                UnaryOp::Not => {
                    self.condition(value, env);
                    Ty::Bool
                }
                UnaryOp::Negate => {
                    let ty = self.expr(value, env);
                    self.require(
                        &ty,
                        &Ty::Union(vec![Ty::Int, Ty::Float]),
                        span,
                        "numeric-operand",
                    );
                    ty
                }
            },
            ExprKind::Binary { op, left, right } => self.binary(op, left, right, span, env),
            ExprKind::Range { start, end, .. } => {
                for bound in start.iter().chain(end) {
                    let ty = self.expr(bound, env);
                    self.require(
                        &ty,
                        &Ty::Union(vec![Ty::Int, Ty::String]),
                        bound.span,
                        "range-bound",
                    );
                }
                if start.is_none() || end.is_none() {
                    self.unchecked(
                        "open-range",
                        span,
                        "range bounds must be supplied by its runtime consumer",
                    );
                }
                Ty::Range
            }
            ExprKind::If {
                test,
                then,
                otherwise,
            } => {
                self.condition(test, env);
                let mut yes = env.clone();
                narrow(test, true, &mut yes);
                let a = self.block(then, &mut yes);
                let mut no = env.clone();
                narrow(test, false, &mut no);
                let b = otherwise.as_ref().map(|expr| self.expr(expr, &mut no));
                env.join(&yes);
                env.join(&no);
                if let Some(b) = b {
                    self.merge_branches(a, b, span)
                } else {
                    a.optional()
                }
            }
            ExprKind::Block(block) => {
                let mut local = env.clone();
                let result = self.block(block, &mut local);
                env.join(&local);
                result
            }
            ExprKind::Match { value, arms } => {
                let value = self.expr(value, env);
                let mut result = Ty::Infer;
                let mut exits = Vec::new();
                let mut remaining = true;
                for arm in arms {
                    let mut local = env.clone();
                    self.pattern(&arm.pattern, &value, false, &mut local);
                    let guard = if let Some(test) = &arm.guard {
                        self.condition(test, &mut local);
                        narrow(test, true, &mut local);
                        match test.kind {
                            ExprKind::Literal(Literal::Bool(value)) => Some(value),
                            _ => None,
                        }
                    } else {
                        Some(true)
                    };
                    let ty = self.expr(&arm.value, &mut local);
                    if remaining && guard != Some(false) {
                        result = self.merge_branches(result, ty, arm.value.span);
                        exits.push(local);
                    }
                    if guard == Some(true)
                        && matches!(
                            arm.pattern.kind,
                            PatternKind::Wildcard | PatternKind::Binding(_)
                        )
                    {
                        remaining = false;
                    }
                }
                for exit in exits {
                    env.join(&exit);
                }
                result
            }
            ExprKind::Closure { params, .. } => {
                self.unchecked(
                    "closure-parameters",
                    span,
                    "closure has no contextual parameter types",
                );
                let params = vec![Ty::Any; params.len()];
                let result = self.closure(expr, &params, env);
                Ty::Closure(params, Box::new(result))
            }
        };
        let ty = if Place::of(expr).is_some_and(|place| env.narrowed.contains(&place)) {
            self.present_type(ty)
        } else if !guard && matches!(self.resolve(&ty), Ty::Absent(_)) {
            self.error(
                "absent-access",
                span,
                "binding or field may be absent; use `??`, `?.` or `isset`",
            );
            Ty::Error
        } else {
            ty
        };
        if self.resolve(&ty) == Ty::Any {
            self.unchecked("any-value", span, "value has no static shape");
        }
        ty
    }

    fn merge_branches(&mut self, a: Ty, b: Ty, span: Span) -> Ty {
        if self.fits(&a, &b) {
            return if b == Ty::Infer { a } else { b };
        }
        if self.fits(&b, &a) {
            return a;
        }
        if a == Ty::Null || b == Ty::Null {
            return union(a, b);
        }
        self.error(
            "branch-type",
            span,
            format!(
                "branch types {} and {} differ",
                self.type_name(&a),
                self.type_name(&b)
            ),
        );
        Ty::Error
    }

    pub(super) fn name(
        &mut self,
        path: &[String],
        span: Span,
        env: &Environment,
        guard: bool,
    ) -> Ty {
        let name = env.resolve_path(path);
        if guard && env.absent.contains(&name) {
            return Ty::Null;
        }
        if let Some(binding) = env.bindings.get(&name) {
            if binding.model
                && let Some(frame) = self.frames.last_mut()
            {
                frame.reads.insert(name.clone());
            }
            if binding.middleware {
                self.unchecked(
                    "middleware-value",
                    span,
                    format!("middleware may not provide `{name}` for this view"),
                );
            }
            return binding.ty.clone();
        }
        if !env.absent.contains(&name)
            && let Some(ty) = self.config.constants.bindings.get(&name)
        {
            return Ty::from(ty.clone());
        }
        if env.optional_slots
            && guard
            && !env.absent.contains(&name)
            && path.len() == 1
            && name != "loop"
        {
            return Ty::Slot.optional();
        }
        if env.dynamic_slots && name != "loop" && !env.absent.contains(&name) && path.len() == 1 {
            self.unchecked(
                "dynamic-component-slot",
                span,
                format!("binding `{name}` depends on a computed slot name"),
            );
            return Ty::Slot;
        }
        if env.untyped && name != "loop" && !env.absent.contains(&name) {
            self.unchecked(
                "untyped-view-data",
                span,
                format!("binding `{name}` is supplied by the caller at runtime"),
            );
            return Ty::Any;
        }
        if guard && name != "loop" && !env.absent.contains(&name) {
            return Ty::Null;
        }
        let suggestion = nearest(&name, env.bindings.keys().map(String::as_str));
        let hint = suggestion
            .map(|s| format!("; did you mean `{s}`?"))
            .unwrap_or_default();
        let message = if name == "loop" {
            "`loop` is only available in a loop".into()
        } else if env.absent.contains(&name) {
            format!("`{name}` was unset")
        } else {
            format!("unknown name `{name}`{hint}")
        };
        self.error("unknown-name", span, message);
        Ty::Error
    }

    fn access_receiver(&mut self, ty: &Ty, span: Span, guarded: bool, preserve_option: bool) -> Ty {
        match self.resolve(ty) {
            Ty::Option(_) | Ty::Absent(_) if guarded && !preserve_option => {
                self.present_type(ty.clone())
            }
            Ty::Option(_) | Ty::Null if !guarded && !preserve_option => {
                self.error(
                    "optional-access",
                    span,
                    "value may be None or missing; use optional access or guard it",
                );
                Ty::Error
            }
            _ => ty.clone(),
        }
    }

    pub(super) fn read_field(&mut self, ty: &Ty, name: &str, span: Span, guarded: bool) -> Ty {
        if let Some(field) = self.field(ty, name) {
            return field;
        }
        if guarded
            && matches!(
                self.resolve(ty),
                Ty::Null
                    | Ty::Record(_)
                    | Ty::Nominal(TypeDesc::Struct(_) | TypeDesc::Enum(_), _)
                    | Ty::Loop(_)
            )
        {
            return Ty::Null;
        }
        let fields = self.members(ty).unwrap_or_default();
        let hint = nearest(name, fields.keys().map(String::as_str))
            .map(|s| format!("; did you mean `{s}`?"))
            .unwrap_or_default();
        let index = self.issue(
            DiagnosticKind::Error,
            "unknown-field",
            span,
            format!("no field `{name}` on `{}`{hint}", self.type_name(ty)),
        );
        if let Ty::Nominal(TypeDesc::Ref(name), direction) = ty
            && let Some(named) = self.config.types.get(name, *direction)
        {
            let note = format!(
                "`{}` is declared at {}:{}",
                named.name, named.source.file, named.source.line
            );
            if !self.report.diagnostics[index].notes.contains(&note) {
                self.report.diagnostics[index].notes.push(note);
            }
        }
        Ty::Error
    }

    fn index(&mut self, ty: &Ty, key: &Ty, expr: &Expr, guarded: bool) -> Ty {
        self.index_bounded(ty, key, expr, guarded, &mut 128)
    }

    fn index_bounded(
        &mut self,
        ty: &Ty,
        key: &Ty,
        expr: &Expr,
        guarded: bool,
        remaining: &mut usize,
    ) -> Ty {
        let Some(next) = remaining.checked_sub(1) else {
            self.unchecked(
                "recursive-index",
                expr.span,
                "index into a deeply nested or recursive union is checked at runtime",
            );
            return Ty::Any;
        };
        *remaining = next;
        let (items, length, element, fixed) = match self.resolve(ty) {
            Ty::Tuple(items) => {
                let len = items.len();
                (Some(items), Some(len), Ty::Infer, true)
            }
            Ty::ListLiteral(items) => {
                let len = items.len();
                (Some(items), Some(len), Ty::Infer, false)
            }
            Ty::List(element, length) => (None, length, *element, false),
            Ty::Map(k, v) => return self.map_index(key, &k, *v, expr.span, guarded),
            Ty::Translation => {
                return self.map_index(
                    key,
                    &Ty::Union(vec![Ty::Int, Ty::String]),
                    Ty::Translation,
                    expr.span,
                    guarded,
                );
            }
            Ty::PageUrls => {
                return self.map_index(key, &Ty::Int, Ty::String, expr.span, guarded);
            }
            Ty::Record(_) | Ty::Nominal(TypeDesc::Struct(_) | TypeDesc::Enum(_), _) => {
                self.require(key, &Ty::String, expr.span, "index-key");
                if let Some(name) = string(expr) {
                    return self.read_field(ty, name, expr.span, guarded);
                }
                self.unchecked(
                    "dynamic-field",
                    expr.span,
                    "record field name is computed at runtime",
                );
                return self
                    .members(ty)
                    .and_then(|fields| fields.into_values().reduce(union))
                    .unwrap_or(Ty::Any);
            }
            Ty::Union(types) => {
                return types
                    .iter()
                    .map(|ty| self.index_bounded(ty, key, expr, guarded, remaining))
                    .reduce(union)
                    .unwrap_or(Ty::Infer);
            }
            Ty::Null if guarded => return Ty::Null,
            other if other.unknown() => return other,
            other => {
                self.error(
                    "not-indexable",
                    expr.span,
                    format!("{} cannot be indexed", other.label()),
                );
                return Ty::Error;
            }
        };
        self.require(key, &Ty::Int, expr.span, "index-key");
        if !self.fits(key, &Ty::Int) {
            return Ty::Error;
        }
        if let Some(index) = integer(expr) {
            if let Ok(index) = usize::try_from(index)
                && length.is_none_or(|len| index < len)
            {
                if length.is_none() && !guarded {
                    self.unchecked(
                        "list-index",
                        expr.span,
                        "list index may be out of range at runtime",
                    );
                }
                let value = items.map_or(element, |items| items[index].clone());
                return if guarded && length.is_none() {
                    value.optional()
                } else {
                    value
                };
            }
            if guarded {
                return Ty::Null;
            }
            self.error(
                "index-bounds",
                expr.span,
                format!("index {index} is out of bounds"),
            );
        } else if fixed {
            self.error(
                "tuple-index",
                expr.span,
                "tuple index must be an integer literal",
            );
        } else {
            if !guarded {
                self.unchecked(
                    "list-index",
                    expr.span,
                    "list index may be out of range at runtime",
                );
            }
            let value = items.map_or(element, |items| {
                items.into_iter().reduce(union).unwrap_or(Ty::Infer)
            });
            return if guarded { value.optional() } else { value };
        }
        Ty::Error
    }

    fn map_index(&mut self, key: &Ty, expected: &Ty, item: Ty, span: Span, guarded: bool) -> Ty {
        self.require(key, expected, span, "index-key");
        if !self.fits(key, expected) {
            return Ty::Error;
        }
        if !guarded {
            self.unchecked("map-key", span, "the map key may be absent at runtime");
        }
        if guarded { item.optional() } else { item }
    }

    fn binary(
        &mut self,
        op: &BinaryOp,
        left: &Expr,
        right: &Expr,
        span: Span,
        env: &mut Environment,
    ) -> Ty {
        match op {
            BinaryOp::Coalesce => {
                let a = self.guarded(left, env);
                let b = self.expr(right, env);
                match self.resolve(&a) {
                    Ty::Null => b,
                    Ty::Option(_) | Ty::Absent(_) => union(self.present_type(a), b),
                    _ => a,
                }
            }
            BinaryOp::And | BinaryOp::Or => {
                self.condition(left, env);
                let mut evaluated = env.clone();
                narrow(left, matches!(op, BinaryOp::And), &mut evaluated);
                self.condition(right, &mut evaluated);
                env.join(&evaluated);
                Ty::Bool
            }
            BinaryOp::Xor => {
                self.condition(left, env);
                self.condition(right, env);
                Ty::Bool
            }
            _ => {
                let a = self.expr(left, env);
                let b = self.expr(right, env);
                self.operator(op, &a, &b, span);
                if matches!(op, BinaryOp::Div | BinaryOp::Rem) {
                    self.divisor(right);
                }
                if matches!(
                    op,
                    BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                ) {
                    Ty::Bool
                } else if matches!(op, BinaryOp::Add)
                    && matches!(
                        (self.resolve(&a), self.resolve(&b)),
                        (Ty::Translation, Ty::String | Ty::Translation)
                            | (Ty::String, Ty::Translation)
                    )
                {
                    Ty::String
                } else {
                    a
                }
            }
        }
    }

    fn operator(&mut self, op: &BinaryOp, a: &Ty, b: &Ty, span: Span) {
        use BinaryOp::*;
        let matching = self.comparable(a, b);
        let a = self.resolve(a);
        let b = self.resolve(b);
        let valid = match op {
            Eq | Ne => matching,
            Lt | Le | Gt | Ge => {
                matching
                    && (matches!(
                        a,
                        Ty::Int | Ty::Float | Ty::String | Ty::Translation | Ty::Date
                    ) || a.unknown())
            }
            Add => {
                matching
                    && (matches!(a, Ty::Int | Ty::Float | Ty::String | Ty::Translation)
                        || a.unknown())
                    && (matches!(b, Ty::Int | Ty::Float | Ty::String | Ty::Translation)
                        || b.unknown())
            }
            Sub | Mul | Div | Rem => {
                matching
                    && (matches!(a, Ty::Int | Ty::Float) || a.unknown())
                    && (matches!(b, Ty::Int | Ty::Float) || b.unknown())
            }
            Xor => self.fits(&a, &Ty::Bool) && self.fits(&b, &Ty::Bool),
            _ => true,
        };
        if !valid {
            self.error(
                "operator-types",
                span,
                format!("{op:?} cannot combine {} and {}", a.label(), b.label()),
            );
        }
    }

    fn divisor(&mut self, right: &Expr) {
        match number_literal(right) {
            Some(0.0) => self.error("division-by-zero", right.span, "divisor is zero"),
            None => self.unchecked(
                "nonzero-divisor",
                right.span,
                "divisor may be zero at runtime",
            ),
            _ => {}
        }
    }

    pub(super) fn require(&mut self, actual: &Ty, expected: &Ty, span: Span, code: &'static str) {
        if !self.fits(actual, expected) {
            self.error(
                code,
                span,
                format!(
                    "expected {}, found {}",
                    self.type_name(expected),
                    self.type_name(actual)
                ),
            );
        }
    }

    pub(super) fn condition(&mut self, test: &Expr, env: &mut Environment) {
        let actual = self.expr(test, env);
        if self.fits(&actual, &Ty::Bool) {
            return;
        }
        let index = self.issue(
            DiagnosticKind::Error,
            "condition-type",
            test.span,
            format!("condition must be Bool, found {}", self.type_name(&actual)),
        );
        if let Some(text) = self.config.sources.authored_text(test.span) {
            let parenthesized = if matches!(
                test.kind,
                ExprKind::Path(_)
                    | ExprKind::Field { .. }
                    | ExprKind::Index { .. }
                    | ExprKind::Method { .. }
                    | ExprKind::Call { .. }
                    | ExprKind::Literal(_)
            ) {
                text.to_owned()
            } else {
                format!("({text})")
            };
            let replacement = match self.resolve(&actual) {
                Ty::Int => format!("{parenthesized} != 0"),
                Ty::Float => format!("{parenthesized} != 0.0"),
                Ty::Option(_) | Ty::Null => format!("{parenthesized}.is_some()"),
                _ => format!("filled({text})"),
            };
            self.report.diagnostics[index].fix = Some(Fix {
                span: test.span,
                replacement,
            });
        }
    }

    pub(super) fn iterable(&mut self, ty: &Ty, span: Span) -> (Ty, Ty) {
        match self.resolve(ty) {
            Ty::List(element, _) | Ty::Paginator(element) => (Ty::Int, *element),
            Ty::PageUrls => (Ty::Int, Ty::String),
            Ty::ListLiteral(items) | Ty::Tuple(items) => (
                Ty::Int,
                items.into_iter().reduce(union).unwrap_or(Ty::Infer),
            ),
            Ty::Map(key, value) => (*key, *value),
            Ty::Translation => (Ty::Union(vec![Ty::Int, Ty::String]), Ty::Translation),
            Ty::Record(fields) => (
                Ty::String,
                fields.into_values().reduce(union).unwrap_or(Ty::Infer),
            ),
            Ty::Range => (Ty::Int, Ty::Int),
            ty if ty.unknown() => (ty.clone(), ty),
            other => {
                if let Some(types) = other.list_or_map() {
                    return types;
                }
                self.error(
                    "not-iterable",
                    span,
                    format!("{} is not a list, map, range or paginator", ty.label()),
                );
                (Ty::Error, Ty::Error)
            }
        }
    }

    pub(super) fn pattern(
        &mut self,
        pattern: &Pattern,
        ty: &Ty,
        mutable: bool,
        env: &mut Environment,
    ) {
        match &pattern.kind {
            PatternKind::Binding(name) => env.bind(name.clone(), ty.clone(), mutable),
            PatternKind::Wildcard => {}
            PatternKind::Literal(literal) => {
                let actual = Ty::literal(literal);
                if !self.comparable(&actual, ty) {
                    self.require(&actual, ty, pattern.span, "pattern-type");
                }
            }
            PatternKind::Path(path) => {
                let actual = self.name(path, pattern.span, env, false);
                self.require(&actual, ty, pattern.span, "pattern-type");
            }
            PatternKind::Tuple(patterns) | PatternKind::List(patterns) => {
                let types = match self.resolve(ty) {
                    Ty::Tuple(items) | Ty::ListLiteral(items) => {
                        if patterns.len() != items.len() {
                            self.error(
                                "pattern-length",
                                pattern.span,
                                format!(
                                    "pattern binds {} items, value has {}",
                                    patterns.len(),
                                    items.len()
                                ),
                            );
                        }
                        items
                    }
                    Ty::List(element, length) => {
                        if length.is_some_and(|len| patterns.len() != len) {
                            self.error(
                                "pattern-length",
                                pattern.span,
                                format!(
                                    "pattern binds {} items, value has {}",
                                    patterns.len(),
                                    length.unwrap_or_default()
                                ),
                            );
                        } else if length.is_none() {
                            self.unchecked(
                                "pattern-length",
                                pattern.span,
                                "list length may not match the destructuring pattern at runtime",
                            );
                        }
                        vec![*element; patterns.len()]
                    }
                    ty if ty.unknown() => vec![ty; patterns.len()],
                    _ => {
                        self.error(
                            "pattern-type",
                            pattern.span,
                            format!("{} cannot be destructured as a sequence", ty.label()),
                        );
                        Vec::new()
                    }
                };
                for (index, pattern) in patterns.iter().enumerate() {
                    self.pattern(
                        pattern,
                        types.get(index).unwrap_or(&Ty::Error),
                        mutable,
                        env,
                    );
                }
            }
            PatternKind::Or(patterns) => {
                let mut alternatives = Vec::new();
                for pattern in patterns {
                    let mut local = Environment::default();
                    local.bindings.extend(env.bindings.clone());
                    self.pattern(pattern, ty, mutable, &mut local);
                    alternatives.push(local.bindings);
                }
                if let Some(first) = alternatives.first() {
                    for (name, binding) in first {
                        if env.bindings.get(name) == Some(binding) {
                            continue;
                        }
                        if alternatives.iter().all(|other| {
                            other
                                .get(name)
                                .is_some_and(|b| self.same(&b.ty, &binding.ty))
                        }) {
                            env.bind(name.clone(), binding.ty.clone(), mutable);
                        } else {
                            self.error(
                                "or-pattern-bindings",
                                pattern.span,
                                "pattern alternatives must bind the same names",
                            );
                        }
                    }
                    if alternatives
                        .iter()
                        .any(|other| other.keys().ne(first.keys()))
                    {
                        self.error(
                            "or-pattern-bindings",
                            pattern.span,
                            "pattern alternatives must bind the same names",
                        );
                    }
                }
            }
        }
    }

    pub(super) fn closure(&mut self, expr: &Expr, types: &[Ty], env: &mut Environment) -> Ty {
        let ExprKind::Closure { params, body } = &expr.kind else {
            let actual = self.expr(expr, env);
            if let Ty::Closure(params, result) = actual {
                for (expected, supplied) in params.iter().zip(types) {
                    self.require(supplied, expected, expr.span, "closure-parameter");
                }
                return *result;
            }
            if let Ty::TemplateClosure(required) = actual {
                if required > types.len() {
                    self.arity("closure", types.len(), required, None, expr.span);
                }
                return Ty::Html;
            }
            self.error("expected-closure", expr.span, "expected a closure argument");
            return Ty::Error;
        };
        if params.len() > types.len() || (params.is_empty() && !types.is_empty()) {
            self.error(
                "closure-arity",
                expr.span,
                format!(
                    "closure takes {} parameters, expected 1 to {}",
                    params.len(),
                    types.len()
                ),
            );
        }
        let mut local = env.clone();
        local.code_loops = 0;
        for binding in local.bindings.values_mut() {
            binding.mutable = false;
        }
        for (index, pattern) in params.iter().enumerate() {
            self.pattern(
                pattern,
                types.get(index).unwrap_or(&Ty::Error),
                false,
                &mut local,
            );
        }
        self.expr(body, &mut local)
    }

    fn block(&mut self, block: &Block, env: &mut Environment) -> Ty {
        self.statements(&block.statements, env);
        block
            .tail
            .as_ref()
            .map_or(Ty::Null, |tail| self.expr(tail, env))
    }

    pub(super) fn statements(&mut self, statements: &[Stmt], env: &mut Environment) {
        for statement in statements {
            match &statement.kind {
                StmtKind::Let {
                    pattern,
                    mutable,
                    ty,
                    value,
                } => {
                    let mut actual = self.expr(value, env);
                    if let Some(text) = ty {
                        if let Some(expected) = self.annotation(text) {
                            self.require(&actual, &expected, value.span, "binding-type");
                            actual = expected;
                        } else {
                            self.error(
                                "unknown-type",
                                statement.span,
                                format!("unknown type `{text}`"),
                            );
                        }
                    } else if *mutable && let Ty::ListLiteral(items) = actual {
                        actual = Ty::list(items.into_iter().reduce(union).unwrap_or(Ty::Infer));
                    }
                    self.pattern(pattern, &actual, *mutable, env);
                }
                StmtKind::Assign { target, op, value } => {
                    let actual = self.expr(value, env);
                    let name = self.mutable_target(target, env);
                    let mut target_env = env.clone();
                    if matches!(op, AssignOp::Set)
                        && let Some(name) = &name
                    {
                        target_env.narrowed.retain(|place| &place.name != name);
                    }
                    let expected = self.expr(target, &mut target_env);
                    match op {
                        AssignOp::Set => {
                            self.require(&actual, &expected, value.span, "assignment-type")
                        }
                        other => {
                            let op = match other {
                                AssignOp::Add => BinaryOp::Add,
                                AssignOp::Sub => BinaryOp::Sub,
                                AssignOp::Mul => BinaryOp::Mul,
                                AssignOp::Div => BinaryOp::Div,
                                AssignOp::Rem => BinaryOp::Rem,
                                AssignOp::Xor => BinaryOp::Xor,
                                AssignOp::Set => unreachable!(),
                            };
                            self.operator(&op, &expected, &actual, statement.span);
                            if matches!(op, BinaryOp::Div | BinaryOp::Rem) {
                                self.divisor(value);
                            }
                        }
                    }
                    if let Some(name) = name {
                        env.write(&name, None);
                    }
                }
                StmtKind::Expr(expr) => {
                    self.expr(expr, env);
                }
                StmtKind::For {
                    pattern,
                    iterable,
                    body,
                } => {
                    let ty = self.expr(iterable, env);
                    let (key, item) = self.iterable(&ty, iterable.span);
                    let item = if matches!(pattern.kind, PatternKind::Tuple(_)) {
                        Ty::Tuple(vec![key, item])
                    } else {
                        item
                    };
                    let mut local = env.clone();
                    local.code_loops += 1;
                    self.pattern(pattern, &item, false, &mut local);
                    let mut next = local.clone();
                    self.block(body, &mut local);
                    if next.forget_loop_mutations(env, &local) {
                        self.block(body, &mut next);
                    }
                    env.join(&local);
                }
                StmtKind::While { test, body } => {
                    self.condition(test, env);
                    let mut local = env.clone();
                    local.code_loops += 1;
                    narrow(test, true, &mut local);
                    self.block(body, &mut local);
                    env.join(&local);
                }
                StmtKind::Break | StmtKind::Continue if env.code_loops == 0 => self.error(
                    "loop-control",
                    statement.span,
                    "loop control requires a code loop",
                ),
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }

    pub(super) fn mutable_target(&mut self, target: &Expr, env: &Environment) -> Option<String> {
        let Some(name) = Place::writable_root(target) else {
            self.error(
                "invalid-assignment",
                target.span,
                "mutation requires an assignable binding",
            );
            return None;
        };
        let binding = env.bindings.get(name)?;
        if binding.mutable {
            return Some(name.to_owned());
        }
        self.error(
            "immutable-binding",
            target.span,
            format!("`{name}` must be declared with `let mut` before mutation"),
        );
        None
    }
}

pub(super) fn narrow(test: &Expr, positive: bool, env: &mut Environment) {
    match &test.kind {
        ExprKind::Unary {
            op: UnaryOp::Not,
            value,
        } => narrow(value, !positive, env),
        ExprKind::Binary {
            op: BinaryOp::And,
            left,
            right,
        } if positive => {
            narrow(left, true, env);
            narrow(right, true, env);
        }
        ExprKind::Binary {
            op: BinaryOp::Or,
            left,
            right,
        } if !positive => {
            narrow(left, false, env);
            narrow(right, false, env);
        }
        ExprKind::Method {
            receiver,
            name,
            optional: false,
            ..
        } if (name == "is_some" && positive) || (name == "is_none" && !positive) => {
            present(receiver, env)
        }
        ExprKind::Call { callee, args }
            if positive
                && matches!(&callee.kind, ExprKind::Path(path) if (path == &["isset"] || path == &["filled"])) =>
        {
            for arg in &args.values {
                present(arg, env);
            }
        }
        _ => {}
    }
}

pub(super) fn present(expr: &Expr, env: &mut Environment) {
    if let Some(place) = Place::of(expr) {
        if !env.bindings.contains_key(&place.name)
            && env.optional_slots
            && !env.absent.contains(&place.name)
        {
            env.bind(place.name.clone(), Ty::Slot.optional(), false);
        }
        env.narrowed.insert(place);
    }
    match &expr.kind {
        ExprKind::Field { receiver, .. } | ExprKind::Index { receiver, .. } => {
            present(receiver, env)
        }
        _ => {}
    }
}

fn number_literal(expr: &Expr) -> Option<f64> {
    match &expr.kind {
        ExprKind::Literal(Literal::Float(n)) => Some(*n),
        ExprKind::Cast { value, .. } => number_literal(value),
        ExprKind::Unary {
            op: UnaryOp::Negate,
            value,
        } => number_literal(value).map(|n| -n),
        _ => integer(expr).map(|n| n as f64),
    }
}

fn nearest<'a>(name: &str, choices: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    choices
        .map(|choice| (distance(name, choice), choice))
        .filter(|(distance, _)| *distance <= 2)
        .min()
        .map(|(_, choice)| choice)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<_> = b.chars().collect();
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, a) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, b) in b.iter().enumerate() {
            let previous = row[j + 1];
            row[j + 1] = (diagonal + usize::from(a != *b))
                .min(previous + 1)
                .min(row[j] + 1);
            diagonal = previous;
        }
    }
    row[b.len()]
}
