use crate::{
    ast::BinaryOp,
    error::Result,
    library::{boolean, fault},
    value::Value,
};

pub(super) fn binary<'a>(op: &BinaryOp, left: &Value<'a>, right: &Value<'a>) -> Result<Value<'a>> {
    use BinaryOp::*;
    Ok(match op {
        Eq | Ne => Value::Bool(equal(left, right)? == (*op == Eq)),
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
            Value::Bool(match (left.scalar(), right.scalar()) {
                (Value::Int(left), Value::Int(right)) => apply(op, left, right),
                (Value::Float(left), Value::Float(right)) => apply(op, left, right),
                (Value::Str(left), Value::Str(right)) => apply(op, left, right),
                _ => return Err(incompatible(left, right)),
            })
        }
        Add | Sub | Mul | Div | Rem => match (left.scalar(), right.scalar()) {
            (Value::Str(left), Value::Str(right)) if *op == Add => {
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
        },
        Coalesce => return Err(fault("invalid eager coalesce")),
    })
}

pub(crate) fn equal(left: &Value<'_>, right: &Value<'_>) -> Result<bool> {
    equal_at(left, right, 0)
}

fn equal_at(left: &Value<'_>, right: &Value<'_>, depth: usize) -> Result<bool> {
    if depth >= 128 {
        return Err(crate::error::Error::new(
            crate::error::ErrorKind::Limit,
            "value comparison depth limit exceeded",
            None,
        ));
    }
    if left.type_name() != right.type_name() {
        return Err(incompatible(left, right));
    }
    Ok(match (left.scalar(), right.scalar()) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Int(left), Value::Int(right)) => left == right,
        (Value::Float(left), Value::Float(right)) => left == right,
        (Value::Str(left), Value::Str(right)) | (Value::Html(left), Value::Html(right)) => {
            left == right
        }
        _ if left.type_name() == "list" => {
            let left = left.entries(100_000)?;
            let right = right.entries(100_000)?;
            if left.len() != right.len() {
                return Ok(false);
            }
            for ((_, left), (_, right)) in left.iter().zip(&right) {
                if !equal_at(left, right, depth + 1)? {
                    return Ok(false);
                }
            }
            true
        }
        _ if left.type_name() == "map" => {
            let entries = left.entries(100_000)?;
            let count = match right {
                Value::Map(map) => map.len(),
                Value::IntMap(map) => map.len(),
                Value::Json(serde_json::Value::Object(map)) => map.len(),
                _ => right.entries(100_000)?.len(),
            };
            if entries.len() != count {
                return Ok(false);
            }
            for (field, value) in entries {
                let key = crate::library::key(&field)?;
                let Some(other) = right.field(&key) else {
                    return Ok(false);
                };
                if !equal_at(&value, &other, depth + 1)? {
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
