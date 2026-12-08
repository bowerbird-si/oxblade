use crate::error::LimitDiagnostic;
use crate::{
    ast::BinaryOp,
    error::Result,
    library::{CallLimits, boolean, fault},
    value::Value,
};

pub(super) fn binary<'a>(
    op: &BinaryOp,
    left: &Value<'a>,
    right: &Value<'a>,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    use BinaryOp::*;
    Ok(match op {
        Eq | Ne => Value::Bool(equal(left, right, limits)? == (*op == Eq)),
        And => Value::Bool(boolean(left)? && boolean(right)?),
        Or => Value::Bool(boolean(left)? || boolean(right)?),
        Xor => Value::Bool(boolean(left)? ^ boolean(right)?),
        Lt | Le | Gt | Ge => {
            fn apply<T: PartialOrd>(op: &BinaryOp, left: T, right: T) -> bool {
                match op {
                    Lt => left < right,
                    Le => left <= right,
                    Gt => left > right,
                    Ge => left >= right,
                    _ => false,
                }
            }
            if let (Some(a), Some(b)) = (left.as_str(), right.as_str()) {
                let order = crate::library::text_work::compare(a.as_bytes(), b.as_bytes(), limits)?;
                Value::Bool(apply(op, order, std::cmp::Ordering::Equal))
            } else {
                limits.charge_copy(left)?;
                limits.charge_copy(right)?;
                Value::Bool(match (left.scalar(), right.scalar()) {
                    (Value::Int(left), Value::Int(right)) => apply(op, left, right),
                    (Value::Float(left), Value::Float(right)) => apply(op, left, right),
                    _ => return Err(incompatible(left, right)),
                })
            }
        }
        Add | Sub | Mul | Div | Rem => {
            limits.charge_copy(left)?;
            limits.charge_copy(right)?;
            match (left.scalar(), right.scalar()) {
                (Value::Str(left), Value::Str(right)) if *op == Add => {
                    limits.charge_work(left.len().saturating_add(right.len()))?;
                    let mut text = left.into_owned();
                    text.push_str(&right);
                    Value::string(text)
                }
                (Value::Int(left), Value::Int(right)) => {
                    if matches!(op, Div | Rem) && right == 0 {
                        return Err(fault("division by zero"));
                    }
                    let value = match op {
                        Add => left.checked_add(right),
                        Sub => left.checked_sub(right),
                        Mul => left.checked_mul(right),
                        Div => left.checked_div(right),
                        Rem => left.checked_rem(right),
                        _ => None,
                    };
                    Value::Int(value.ok_or_else(|| fault("integer overflow"))?)
                }
                (Value::Float(left), Value::Float(right)) => {
                    if matches!(op, Div | Rem) && right == 0.0 {
                        return Err(fault("division by zero"));
                    }
                    let value = match op {
                        Add => left + right,
                        Sub => left - right,
                        Mul => left * right,
                        Div => left / right,
                        Rem => left % right,
                        _ => return Err(fault("invalid float operation")),
                    };
                    if !value.is_finite() {
                        return Err(fault("float overflow"));
                    }
                    Value::Float(value)
                }
                _ => return Err(incompatible(left, right)),
            }
        }
        Coalesce => return Err(fault("invalid eager coalesce")),
    })
}

pub(crate) fn equal(left: &Value<'_>, right: &Value<'_>, limits: CallLimits<'_>) -> Result<bool> {
    equal_at(left, right, 0, limits)
}

fn equal_at(
    left: &Value<'_>,
    right: &Value<'_>,
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<bool> {
    limits.charge_work(1)?;
    if depth >= 128 {
        return Err(LimitDiagnostic::ComparisonDepth.error(None));
    }
    let left_is_map = left.type_name() == "map"
        || matches!(left, Value::Object(object) if object.is_native_map());
    let right_is_map = right.type_name() == "map"
        || matches!(right, Value::Object(object) if object.is_native_map());
    if left.type_name() != right.type_name() && !(left_is_map && right_is_map) {
        return Err(incompatible(left, right));
    }
    #[cfg(feature = "format")]
    if let (Some(a), Some(b)) = (left.php_collection(), right.php_collection()) {
        return Ok(a.identity() == b.identity());
    }
    if crate::collections::is_collection(left) && crate::collections::is_collection(right) {
        let left_len = crate::collections::size(left);
        let right_len = crate::collections::size(right);
        // The old map comparison reads the right size without enumerating it.
        // Keep the legacy entry cap on the left, and on both sides for lists.
        if left_len <= 100_000 && left_is_map && left_len != right_len {
            return Ok(false);
        }
        if left_len > 100_000 || right_len > 100_000 {
            return Err(crate::value::expansion_error());
        }
        return crate::collections::equal_collection(left, right, limits, |left, right| {
            equal_at(left, right, depth + 1, limits)
        });
    }
    if let (Some(a), Some(b)) = (left.as_str(), right.as_str()) {
        return limits.equal_text(a, b);
    }
    if let (Some(a), Some(b)) = (left.html_str(), right.html_str()) {
        return limits.equal_text(a, b);
    }
    limits.charge_copy(left)?;
    limits.charge_copy(right)?;
    Ok(match (left.scalar(), right.scalar()) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Int(left), Value::Int(right)) => left == right,
        (Value::Float(left), Value::Float(right)) => left == right,
        (Value::Str(left), Value::Str(right)) | (Value::Html(left), Value::Html(right)) => {
            limits.equal_text(&left, &right)?
        }
        _ if left.type_name() == "list" => {
            if let Some(budget) = limits.work {
                left.charge_entries_work(budget)?;
                right.charge_entries_work(budget)?;
            }
            let left = left.entries(100_000)?;
            let right = right.entries(100_000)?;
            if left.len() != right.len() {
                return Ok(false);
            }
            for ((_, left), (_, right)) in left.iter().zip(&right) {
                if !equal_at(left, right, depth + 1, limits)? {
                    return Ok(false);
                }
            }
            true
        }
        _ if left.type_name() == "map" => {
            if let Some(budget) = limits.work {
                left.charge_entries_work(budget)?;
            }
            let entries = left.entries(100_000)?;
            let count = match right {
                Value::Map(map) => map.len(),
                Value::Json(serde_json::Value::Object(map)) => map.len(),
                _ => right.entries(100_000)?.len(),
            };
            if entries.len() != count {
                return Ok(false);
            }
            for (field, value) in entries {
                let key = crate::library::key(&field)?;
                limits.charge_work(key.len())?;
                if let Value::Map(fields) = right
                    && let Some(value) = fields.get(&key)
                {
                    limits.charge_copy(value)?;
                }
                let Some(other) = right.field(&key) else {
                    return Ok(false);
                };
                if !equal_at(&value, &other, depth + 1, limits)? {
                    return Ok(false);
                }
            }
            true
        }
        _ => {
            return Err(fault(format!(
                "{} does not support equality",
                left.type_name()
            )));
        }
    })
}

fn incompatible(left: &Value<'_>, right: &Value<'_>) -> crate::error::Error {
    fault(format!(
        "incompatible operand types: {} and {}",
        left.type_name(),
        right.type_name()
    ))
}

pub(super) fn cast<'a>(value: &Value<'_>, ty: &str) -> Result<Value<'a>> {
    macro_rules! integer {
        ($value:expr) => {
            match ty {
                "i8" => Value::Int(($value as i8) as i64),
                "i16" => Value::Int(($value as i16) as i64),
                "i32" => Value::Int(($value as i32) as i64),
                "i64" | "isize" => Value::Int($value as i64),
                "u8" => Value::Int(($value as u8) as i64),
                "u16" => Value::Int(($value as u16) as i64),
                "u32" => Value::Int(($value as u32) as i64),
                "u64" | "usize" => Value::Int(i64::try_from($value as u64).map_err(|_| {
                    fault("unsigned cast does not fit the engine integer representation")
                })?),
                "f32" => Value::Float(($value as f32) as f64),
                "f64" => Value::Float($value as f64),
                _ => return Err(fault(format!("unsupported cast target `{ty}`"))),
            }
        };
    }
    Ok(match value.scalar() {
        Value::Int(value) => integer!(value),
        Value::Float(value) => integer!(value),
        Value::Bool(value) if !matches!(ty, "f32" | "f64") => integer!(i64::from(value)),
        _ => return Err(fault(format!("cannot cast {} to {ty}", value.type_name()))),
    })
}
