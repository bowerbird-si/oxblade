use std::cmp::Ordering;

use laravel_rust_format_core::{
    PhpNumber,
    php::{self, PhpKind},
};

use crate::{
    error::Result,
    library::{CallLimits, numeric_work, text_work},
    value::Value,
};

use super::{Args, render_error};

/// Evaluate a converted PHP arithmetic operator without changing native operators.
pub(super) fn arithmetic<'a>(name: &str, args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let read = |index| {
        let kind = operand(args, index)?;
        let number = match kind {
            PhpKind::Null => Some(PhpNumber::Int(0)),
            PhpKind::Bool(value) => Some(PhpNumber::Int(i64::from(value))),
            kind => number(kind, args.limits)?,
        };
        let number = number.ok_or_else(|| args.invalid(index, "a number or numeric string"))?;
        Ok((kind, number))
    };
    let (left_kind, left) = read(0)?;
    match name {
        "pos" => return Ok(value(left)),
        "neg" => {
            return Ok(match left {
                PhpNumber::Int(n) => n
                    .checked_neg()
                    .map_or_else(|| Value::Float(-(n as f64)), Value::Int),
                PhpNumber::Float(n) => Value::Float(-n),
            });
        }
        _ => {}
    }
    let (right_kind, right) = read(1)?;
    if name == "rem" {
        let left = remainder_operand(left_kind, left);
        let right = remainder_operand(right_kind, right);
        if right == 0 {
            return Err(render_error("division by zero"));
        }
        // MIN % -1 is zero in PHP, even though its quotient cannot fit in an int.
        return Ok(Value::Int(if right == -1 { 0 } else { left % right }));
    }
    if name == "div" && right.as_f64() == 0.0 {
        return Err(render_error("division by zero"));
    }
    if let (PhpNumber::Int(left), PhpNumber::Int(right)) = (left, right) {
        let integer = match name {
            "add" => left.checked_add(right),
            "sub" => left.checked_sub(right),
            "mul" => left.checked_mul(right),
            "div" => left
                .checked_div(right)
                .filter(|_| left.checked_rem(right) == Some(0)),
            _ => None,
        };
        if let Some(result) = integer {
            return Ok(Value::Int(result));
        }
    }
    let (left, right) = (left.as_f64(), right.as_f64());
    Ok(Value::Float(match name {
        "add" => left + right,
        "sub" => left - right,
        "mul" => left * right,
        "div" => left / right,
        _ => return Err(render_error("unknown PHP arithmetic operator")),
    }))
}

fn value<'a>(number: PhpNumber) -> Value<'a> {
    match number {
        PhpNumber::Int(n) => Value::Int(n),
        PhpNumber::Float(n) => Value::Float(n),
    }
}

fn remainder_operand(kind: PhpKind<'_>, number: PhpNumber) -> i64 {
    match number {
        PhpNumber::Int(n) => n,
        PhpNumber::Float(n) if matches!(kind, PhpKind::String(_)) => {
            // PHP saturates finite string conversions but wraps native floats.
            if n.is_finite() { n as i64 } else { 0 }
        }
        PhpNumber::Float(n) => php::intval(&n),
    }
}

fn operand<'s>(args: Args<'s, '_, '_>, index: usize) -> Result<PhpKind<'s>> {
    fn scalar<'s>(value: &'s Value<'_>) -> Option<PhpKind<'s>> {
        Some(match value {
            Value::Null | Value::Json(serde_json::Value::Null) => PhpKind::Null,
            Value::Bool(n) | Value::Json(serde_json::Value::Bool(n)) => PhpKind::Bool(*n),
            Value::Int(n) => PhpKind::Int(*n),
            Value::Float(n) => PhpKind::Float(*n),
            Value::Json(serde_json::Value::Number(n)) => match n.as_i64() {
                Some(n) => PhpKind::Int(n),
                None => PhpKind::Float(n.as_f64()?),
            },
            Value::Object(object) => return scalar(object.underlying()?),
            value => PhpKind::String(value.as_str()?),
        })
    }
    scalar(args.value(index)?).ok_or_else(|| args.invalid(index, "a PHP scalar"))
}

fn number(kind: PhpKind<'_>, limits: CallLimits<'_>) -> Result<Option<PhpNumber>> {
    Ok(match kind {
        PhpKind::Int(n) => Some(PhpNumber::Int(n)),
        PhpKind::Float(n) => Some(PhpNumber::Float(n)),
        PhpKind::String(text) => numeric_work::number(text, limits)?,
        _ => None,
    })
}

/// Compare scalar operands using PHP's ordered comparison.
pub(super) fn relation<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let op = args.str(0)?;
    let order = compare(operand(args, 1)?, operand(args, 2)?, args.limits)?;
    let matches: fn(Ordering) -> bool = match op {
        "<" => Ordering::is_lt,
        "<=" => Ordering::is_le,
        ">" => Ordering::is_gt,
        ">=" => Ordering::is_ge,
        _ => return Err(args.invalid(0, "one of '<', '<=', '>', or '>='")),
    };
    Ok(Value::Bool(order.is_some_and(matches)))
}

fn compare(
    left: PhpKind<'_>,
    right: PhpKind<'_>,
    limits: CallLimits<'_>,
) -> Result<Option<Ordering>> {
    use PhpKind::{Bool, Float, Null, String};

    let text_order =
        |a: &str, b: &str| text_work::compare(a.as_bytes(), b.as_bytes(), limits).map(Some);
    let truth = |kind| php::boolval(&super::super::php_values::PhpView::Scalar(kind));
    match (left, right) {
        (Bool(_), _) | (_, Bool(_)) => return Ok(Some(truth(left).cmp(&truth(right)))),
        (Null, String(b)) => return text_order("", b),
        (String(a), Null) => return text_order(a, ""),
        (Null, _) | (_, Null) => return Ok(Some(truth(left).cmp(&truth(right)))),
        (Float(n), _) | (_, Float(n)) if n.is_nan() => return Ok(None),
        _ => {}
    }
    let a = number(left, limits)?;
    let b = number(right, limits)?;
    match (a, b) {
        (Some(a), Some(b)) => {
            if let (String(left), String(right)) = (left, right) {
                // When both operands are strings, PHP avoids false equality from
                // rounding over-wide integer strings to the same double.
                return compare_numeric_strings(left, a, right, b, limits);
            }
            Ok(compare_numbers(a, b))
        }
        (Some(a), None) => match (left, right) {
            (String(a), String(b)) => text_order(a, b),
            (_, String(b)) => text_order(&php::echo(a), b),
            _ => Ok(None),
        },
        (None, Some(b)) => match (left, right) {
            (String(a), String(b)) => text_order(a, b),
            (String(a), _) => text_order(a, &php::echo(b)),
            _ => Ok(None),
        },
        (None, None) => match (left, right) {
            (String(a), String(b)) => text_order(a, b),
            _ => Ok(None),
        },
    }
}

fn compare_numbers(left: PhpNumber, right: PhpNumber) -> Option<Ordering> {
    match (left, right) {
        (PhpNumber::Int(a), PhpNumber::Int(b)) => Some(a.cmp(&b)),
        _ => left.as_f64().partial_cmp(&right.as_f64()),
    }
}

fn compare_numeric_strings(
    left: &str,
    a: PhpNumber,
    right: &str,
    b: PhpNumber,
    limits: CallLimits<'_>,
) -> Result<Option<Ordering>> {
    use PhpNumber::{Float, Int};

    let overwide_integer = |text: &str| -> Result<bool> {
        limits.charge_work(text.len())?;
        Ok(!text.contains(['.', 'e', 'E']))
    };
    match (a, b) {
        (Int(_), Float(b)) if overwide_integer(right)? => Ok(Some(if b.is_sign_negative() {
            Ordering::Greater
        } else {
            Ordering::Less
        })),
        (Float(a), Int(_)) if overwide_integer(left)? => Ok(Some(if a.is_sign_negative() {
            Ordering::Less
        } else {
            Ordering::Greater
        })),
        (Float(a), Float(b))
            if a == b
                && (!a.is_finite() || (overwide_integer(left)? && overwide_integer(right)?)) =>
        {
            text_work::compare(left.as_bytes(), right.as_bytes(), limits).map(Some)
        }
        _ => Ok(compare_numbers(a, b)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Arg;

    fn call<'a, const N: usize>(name: &str, values: [Value<'a>; N]) -> Result<Value<'a>> {
        arithmetic(name, Args::new(name, &values.map(Arg::Value)))
    }

    #[test]
    fn arithmetic_preserves_numeric_string_kind_and_modulo_conversion() {
        use Value::{Float, Int};
        assert!(matches!(
            call("sub", [Value::string(" \t+02\r"), Int(1)]),
            Ok(Int(1))
        ));
        assert!(matches!(
            call("add", [Value::string("9007199254740993"), Int(1)]),
            Ok(Int(9007199254740994))
        ));
        assert!(matches!(call("mul", [Value::string("2e0"), Int(3)]), Ok(Float(n)) if n == 6.0));
        assert!(matches!(
            call("div", [Value::string("6"), Int(2)]),
            Ok(Int(3))
        ));
        assert!(matches!(call("div", [Value::string("6.0"), Int(2)]), Ok(Float(n)) if n == 3.0));
        assert!(matches!(call("div", [Value::string("7"), Int(2)]), Ok(Float(n)) if n == 3.5));
        assert!(matches!(
            call("rem", [Value::string("-7.9"), Value::string(" 3.1 ")]),
            Ok(Int(-1))
        ));
        assert!(matches!(
            call("rem", [Value::string("1e20"), Int(7)]),
            Ok(Int(0))
        ));
        assert!(matches!(call("rem", [Float(1e20), Int(7)]), Ok(Int(6))));
        assert!(matches!(call("neg", [Value::string("2")]), Ok(Int(-2))));
        assert!(
            matches!(call("neg", [Value::string("0.0")]), Ok(Float(n)) if n.to_bits() == (-0.0_f64).to_bits())
        );
    }

    #[test]
    fn arithmetic_promotes_overflow_and_reports_invalid_operands() {
        use Value::{Float, Int};
        for (op, left, right, expected) in [
            ("add", i64::MAX, 1, -(i64::MIN as f64)),
            ("sub", i64::MIN, 1, i64::MIN as f64),
            ("mul", i64::MAX, 2, -(i64::MIN as f64) * 2.0),
            ("div", i64::MIN, -1, -(i64::MIN as f64)),
        ] {
            assert!(matches!(call(op, [Int(left), Int(right)]), Ok(Float(n)) if n == expected));
        }
        assert!(matches!(call("neg", [Int(i64::MIN)]), Ok(Float(n)) if n == -(i64::MIN as f64)));
        assert!(
            matches!(call("add", [Value::string("9223372036854775808"), Int(0)]), Ok(Float(n)) if n == -(i64::MIN as f64))
        );
        assert!(matches!(call("rem", [Int(i64::MIN), Int(-1)]), Ok(Int(0))));
        for op in ["div", "rem"] {
            assert!(call(op, [Int(1), Value::string("-0.0")]).is_err());
        }
        assert!(call("sub", [Value::string("not numeric"), Int(1)]).is_err());
        assert!(call("mul", [Value::string("2tail"), Int(1)]).is_err());
    }

    #[test]
    fn ordering_uses_php_scalar_comparisons() {
        use Ordering::{Equal, Greater, Less};
        use PhpKind::{Float, Int, String};
        for (a, b, expected) in [
            (Int(2), Float(2.5), Some(Less)),
            (Float(2.0), Int(2), Some(Equal)),
            (Int(2), String(" 2.5 "), Some(Less)),
            (String("10"), String("2"), Some(Greater)),
            (String("01"), String("1.0"), Some(Equal)),
            (
                String("9223372036854775807"),
                String("9223372036854775808"),
                Some(Less),
            ),
            (
                String("-9223372036854775809"),
                String("-9223372036854775808"),
                Some(Less),
            ),
            (
                String("9223372036854775808"),
                String("9223372036854775809"),
                Some(Less),
            ),
            (String("1e999"), String("2e999"), Some(Less)),
            (Int(2), String("10 apples"), Some(Greater)),
            (String("A"), String("B"), Some(Less)),
            (Float(f64::NAN), Int(0), None),
        ] {
            assert_eq!(compare(a, b, CallLimits::default()).unwrap(), expected);
            assert_eq!(
                compare(b, a, CallLimits::default()).unwrap(),
                expected.map(Ordering::reverse)
            );
        }
    }
}
