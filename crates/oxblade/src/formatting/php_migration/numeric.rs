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
        "abs" => {
            return Ok(match left {
                PhpNumber::Int(n) => n
                    .checked_abs()
                    .map_or_else(|| Value::Float(-(n as f64)), Value::Int),
                PhpNumber::Float(n) => Value::Float(n.abs()),
            });
        }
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

/// Advance a converted PHP increment/decrement without treating strings as addition.
pub(super) fn advance<'a>(increment: bool, args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let kind = operand(args, 0)?;
    let delta = if increment { 1 } else { -1 };
    if let Some(number) = number(kind, args.limits)? {
        return Ok(match number {
            PhpNumber::Int(n) => n
                .checked_add(delta)
                .map_or_else(|| Value::Float(n as f64 + delta as f64), Value::Int),
            PhpNumber::Float(n) => Value::Float(n + delta as f64),
        });
    }
    match (kind, increment) {
        (PhpKind::Null, true) => Ok(Value::Int(1)),
        (PhpKind::String(text), true) => increment_alphanumeric(text, args.limits),
        _ => Err(args.invalid(0, "a value that can be advanced without a PHP diagnostic")),
    }
}

fn increment_alphanumeric<'a>(text: &str, limits: CallLimits<'_>) -> Result<Value<'a>> {
    limits.charge_work(text.len())?;
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(render_error(
            "PHP increment requires a numeric or ASCII alphanumeric string",
        ));
    }
    limits.check_bytes(Some(text.len()))?;
    let mut bytes = text.as_bytes().to_vec();
    let mut carry = b'1';
    for byte in bytes.iter_mut().rev() {
        (*byte, carry) = match *byte {
            b'9' => (b'0', b'1'),
            b'z' => (b'a', b'a'),
            b'Z' => (b'A', b'A'),
            n => (n + 1, 0),
        };
        if carry == 0 {
            break;
        }
    }
    if carry != 0 {
        limits.check_bytes(bytes.len().checked_add(1))?;
        bytes.insert(0, carry);
    }
    String::from_utf8(bytes)
        .map(Value::string)
        .map_err(|_| render_error("PHP increment produced invalid UTF-8"))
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
            Value::Object(_) => return None,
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

/// Return PHP's three-way comparison result for scalar operands.
pub(super) fn spaceship<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let order = compare(operand(args, 0)?, operand(args, 1)?, args.limits)?;
    // PHP's spaceship evaluates to 1 for an unordered comparison with NaN.
    Ok(Value::Int(order.unwrap_or(Ordering::Greater) as i64))
}

/// Compare PHP strings, preserving the original bytes for overflow tie-breaks.
pub(in crate::formatting) fn compare_strings(
    left: &str,
    right: &str,
    limits: CallLimits<'_>,
) -> Result<Ordering> {
    let numeric = || -> Result<Option<Ordering>> {
        let Some(a) = numeric_work::number(left, limits)? else {
            return Ok(None);
        };
        let Some(b) = numeric_work::number(right, limits)? else {
            return Ok(None);
        };
        use PhpNumber::{Float, Int};
        Ok(match (a, b) {
            (Int(a), Int(b)) => Some(a.cmp(&b)),
            (Int(a), Float(b)) => match overflow_direction(right, limits)? {
                Some(direction) => Some(direction.reverse()),
                None => (a as f64).partial_cmp(&b),
            },
            (Float(a), Int(b)) => match overflow_direction(left, limits)? {
                Some(direction) => Some(direction),
                None => a.partial_cmp(&(b as f64)),
            },
            (Float(a), Float(b)) => {
                let order = a.partial_cmp(&b);
                if order == Some(Ordering::Equal) {
                    if !a.is_finite() {
                        return Ok(None);
                    }
                    if let Some(direction) = overflow_direction(left, limits)?
                        && overflow_direction(right, limits)? == Some(direction)
                    {
                        return Ok(None);
                    }
                }
                order
            }
        })
    };
    match numeric()? {
        Some(order) => Ok(order),
        None => text_work::compare(left.as_bytes(), right.as_bytes(), limits),
    }
}

// For a string already classified as a float, PHP retains integer overflow
// metadata if it saw 20 significant integer digits before any decimal point
// or exponent. A 19-digit float also carries it if it used integer syntax,
// including the signed minimum with trailing whitespace.
fn overflow_direction(text: &str, limits: CallLimits<'_>) -> Result<Option<Ordering>> {
    limits.charge_work(text.len())?;
    let token = text.trim_matches(|c| matches!(c, ' ' | '\t'..='\r'));
    let magnitude = token.strip_prefix(['-', '+']).unwrap_or(token);
    let significant = magnitude.trim_start_matches('0');
    let digits = significant
        .bytes()
        .take(20)
        .take_while(u8::is_ascii_digit)
        .count();
    Ok(
        (digits == 20 || (digits == 19 && significant.len() == 19)).then_some({
            if token.starts_with('-') {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }),
    )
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
        (String(a), String(b)) => return compare_strings(a, b, limits).map(Some),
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
        (Some(a), Some(b)) => Ok(compare_numbers(a, b)),
        (Some(a), None) => match right {
            String(b) => text_order(&php::echo(a), b),
            _ => Ok(None),
        },
        (None, Some(b)) => match left {
            String(a) => text_order(a, &php::echo(b)),
            _ => Ok(None),
        },
        (None, None) => Ok(None),
    }
}

fn compare_numbers(left: PhpNumber, right: PhpNumber) -> Option<Ordering> {
    match (left, right) {
        (PhpNumber::Int(a), PhpNumber::Int(b)) => Some(a.cmp(&b)),
        _ => left.as_f64().partial_cmp(&right.as_f64()),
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
        assert!(matches!(call("abs", [Int(-3)]), Ok(Int(3))));
        assert!(matches!(call("abs", [Int(i64::MIN)]), Ok(Float(n)) if n == -(i64::MIN as f64)));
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
    fn new_numeric_helpers_reject_object_and_collection_representations() {
        #[derive(Debug)]
        struct Model(Value<'static>);

        impl crate::value::Object<'static> for Model {
            fn type_name(&self) -> &'static str {
                "Model"
            }

            fn underlying(&self) -> Option<&Value<'static>> {
                Some(&self.0)
            }
        }

        for operand in [
            Value::List(Vec::new()),
            Value::List(vec![Value::Int(1)]),
            Value::object(Model(Value::Int(3))),
        ] {
            assert!(call("pos", [operand.clone()]).is_err());
            assert!(call("add", [operand.clone(), Value::Int(1)]).is_err());
            let update = [Arg::Value(operand.clone())];
            assert!(advance(true, Args::new("inc", &update)).is_err());
            let cmp = [Arg::Value(operand), Arg::Value(Value::Int(1))];
            assert!(spaceship(Args::new("spaceship", &cmp)).is_err());
        }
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
