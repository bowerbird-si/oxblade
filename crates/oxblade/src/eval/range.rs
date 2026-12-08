use crate::php_compat::PhpNumber;

use crate::{
    error::Result,
    library::{CallLimits, fault, integer},
    value::{Arg, Object, Value, expansion_error},
};

/// Parse range operands without truncating decimal numeric strings.
pub(crate) fn bound(
    value: &Value<'_>,
    limits: CallLimits<'_>,
    allow_float: bool,
) -> Result<PhpNumber> {
    if let Some(text) = value.as_str() {
        limits.check_bytes(Some(text.len()))?;
        return crate::library::numeric_work::number(text, limits)?.ok_or_else(|| {
            fault("expected integer or numeric string range bound, got non-numeric string")
        });
    }
    match value {
        Value::Int(value) => Ok(PhpNumber::Int(*value)),
        Value::Json(serde_json::Value::Number(number)) => {
            if let Some(value) = number.as_i64() {
                Ok(PhpNumber::Int(value))
            } else if allow_float && let Some(value) = number.as_f64() {
                Ok(PhpNumber::Float(value))
            } else {
                Err(bound_type(value))
            }
        }
        Value::Float(value) if allow_float => Ok(PhpNumber::Float(*value)),
        Value::Object(object) if let Some(value) = object.underlying() => {
            bound(value, limits, allow_float)
        }
        _ => Err(bound_type(value)),
    }
}

fn bound_type(value: &Value<'_>) -> crate::error::Error {
    fault(format!(
        "expected integer or numeric string range bound, got {}",
        value.type_name()
    ))
}

// First integer satisfying i >= number (or i > number for a strict lower
// boundary). PHP compares a floating numeric string against i as a double.
// At large magnitudes several adjacent integers can map to the same double.
fn cut(number: PhpNumber, strict: bool) -> i128 {
    match number {
        PhpNumber::Int(value) => i128::from(value) + i128::from(strict),
        PhpNumber::Float(value) if value.abs() < (1_u64 << 53) as f64 => {
            if strict {
                value.floor() as i128 + 1
            } else {
                value.ceil() as i128
            }
        }
        PhpNumber::Float(value) => {
            let mut first = i128::from(i64::MIN);
            let mut last = i128::from(i64::MAX) + 1;
            while first < last {
                let mid = first + (last - first) / 2;
                let candidate = mid as f64;
                let past_cut = if strict {
                    candidate > value
                } else {
                    candidate >= value
                };
                if past_cut {
                    last = mid;
                } else {
                    first = mid + 1;
                }
            }
            first
        }
    }
}

/// Descending integer range with an exclusive comparison against its lower bound.
#[cfg(feature = "format")]
pub(crate) fn descending<'a>(start: PhpNumber, lower: PhpNumber) -> Value<'a> {
    Value::object(Range::half_open(cut(lower, true), cut(start, true)).reverse())
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Range {
    first: i128,
    stride: i128,
    count: i128,
}

impl Range {
    pub(super) fn new(
        start: Option<PhpNumber>,
        end: Option<PhpNumber>,
        inclusive: bool,
    ) -> Result<Self> {
        let start = start.ok_or_else(|| fault("iterable range requires a lower endpoint"))?;
        let end = end.ok_or_else(|| fault("iterable range requires an upper endpoint"))?;
        Ok(Self::half_open(cut(start, false), cut(end, inclusive)))
    }

    fn half_open(start: i128, end: i128) -> Self {
        Self {
            first: start,
            stride: 1,
            count: (end - start).max(0),
        }
    }

    fn step(self, step: i64) -> Result<Self> {
        let step = i128::from(step);
        if step <= 0 {
            return Err(fault("step_by requires a positive step"));
        }
        let count = (self.count + step - 1) / step;
        let stride = if count > 1 {
            self.stride * step
        } else {
            self.stride
        };
        Ok(Self {
            stride,
            count,
            ..self
        })
    }

    fn reverse(self) -> Self {
        Self {
            first: self.first + self.stride * (self.count - 1).max(0),
            stride: -self.stride,
            ..self
        }
    }
}

impl<'a> Object<'a> for Range {
    fn type_name(&self) -> &'static str {
        "range"
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        Some(match (name, args.as_slice()) {
            ("step_by", [Arg::Value(step)]) => integer(step)
                .and_then(|step| self.step(step))
                .map(Value::object),
            ("rev", []) => Ok(Value::object(self.reverse())),
            _ => return None,
        })
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.count > limit as i128 {
            return Err(expansion_error());
        }
        Ok((0..self.count)
            .map(|offset| {
                (
                    Value::Int(offset as i64),
                    Value::Int((self.first + self.stride * offset) as i64),
                )
            })
            .collect())
    }
}
