use std::collections::HashSet;

use laravel_rust_format_core::{
    PhpNumber,
    php::{self, AsPhpValue, PhpKeyRef, PhpKind},
};

use super::{
    Args, Result, Value, ValueMap, array_key, array_value, fill_value_cost, is_array, weak_bool,
    weak_int,
};
use crate::formatting::{php_values::PhpView, upstream};

pub(super) fn pow<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let number = |index| {
        let value = args.value(index)?;
        if is_array(value) {
            return Err(args.invalid(index, "a number or numeric string"));
        }
        let number = if let Some(text) = value.as_str() {
            args.limits.check_bytes(Some(text.len()))?;
            PhpNumber::from_numeric_str(text)
        } else {
            let mut limits = args.limits;
            match PhpView::bounded(value, &mut limits)?.kind() {
                PhpKind::Null => Some(PhpNumber::Int(0)),
                PhpKind::Bool(value) => Some(PhpNumber::Int(i64::from(value))),
                PhpKind::Int(value) => Some(PhpNumber::Int(value)),
                PhpKind::Float(value) => Some(PhpNumber::Float(value)),
                _ => None,
            }
        };
        number.ok_or_else(|| args.invalid(index, "a number or numeric string"))
    };
    let (base, exponent) = (number(0)?, number(1)?);
    if let (PhpNumber::Int(base), PhpNumber::Int(exponent)) = (base, exponent)
        && exponent >= 0
    {
        let exact = match base {
            0 => Some(i64::from(exponent == 0)),
            1 => Some(1),
            -1 => Some(if exponent % 2 == 0 { 1 } else { -1 }),
            _ => u32::try_from(exponent)
                .ok()
                .and_then(|exponent| base.checked_pow(exponent)),
        };
        if let Some(exact) = exact {
            return Ok(Value::Int(exact));
        }
    }
    Ok(Value::Float(base.as_f64().powf(exponent.as_f64())))
}

pub(super) fn array_merge<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let mut limits = args.limits;
    let depth = limits.data_depth();
    let mut fields = ValueMap::new();
    let mut next = 0_i64;
    for index in 0..args.len() {
        let array = args.value(index)?;
        if !is_array(array) {
            return Err(args.invalid(index, "an array"));
        }
        let remaining = limits.expansion;
        fill_value_cost(array, &mut limits, depth)?;
        for (key, value) in array.entries(remaining)? {
            let key = array_key(&key)?;
            let key = if matches!(PhpKeyRef::from_string(&key), PhpKeyRef::Int(_)) {
                let key = next.to_string();
                next += 1;
                key
            } else {
                key
            };
            fields.insert(key, value);
        }
    }
    Ok(array_value(fields))
}

pub(super) fn array_unique<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    // PHP's default SORT_STRING comparison keeps the first key for each text.
    if args.len() > 1 && weak_int(args, 1)? != 2 {
        return Err(args.invalid(1, "SORT_STRING (2)"));
    }
    let input = args.value(0)?;
    if !is_array(input) {
        return Err(args.invalid(0, "an array"));
    }
    let mut limits = args.limits;
    let depth = limits.data_depth();
    fill_value_cost(input, &mut limits, depth)?;
    let mut seen = HashSet::new();
    let mut fields = ValueMap::new();
    let mut text_limits = args.limits;
    for (key, value) in input.entries(args.limits.expansion)? {
        let text = if let Some(text) = value.as_str() {
            text.to_owned()
        } else {
            if is_array(&value) {
                return Err(args.invalid(0, "an array of string-convertible scalars"));
            }
            php::strval(&PhpView::bounded(&value, &mut limits)?)
        };
        text_limits.check_bytes(Some(text.len()))?;
        text_limits.output -= text.len();
        if seen.insert(text) {
            fields.insert(array_key(&key)?, value);
        }
    }
    Ok(array_value(fields))
}

pub(super) fn array_search<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let haystack = args.value(1)?;
    if !is_array(haystack) {
        return Err(args.invalid(1, "an array"));
    }
    let needle = args.value(0)?;
    let mut text_limits = args.limits;
    let depth = text_limits.data_depth();
    fill_value_cost(needle, &mut text_limits, depth)?;
    fill_value_cost(haystack, &mut text_limits, depth)?;

    let strict = args.len() > 2 && weak_bool(args, 2)?;
    let mut limits = args.limits;
    let needle = PhpView::bounded(needle, &mut limits)?;
    let haystack = PhpView::bounded(haystack, &mut limits)?;
    for (key, item) in haystack.entries() {
        let found = if strict {
            identical(&needle, item)
        } else {
            upstream(php::try_loose_eq(&needle, item))?
        };
        if found {
            return Ok(match key {
                PhpKeyRef::Int(key) => Value::Int(key),
                PhpKeyRef::String(key) => Value::string(key.to_owned()),
            });
        }
    }
    Ok(Value::Bool(false))
}

fn identical(left: &PhpView<'_>, right: &PhpView<'_>) -> bool {
    match (left, right) {
        (PhpView::Scalar(lhs), PhpView::Scalar(rhs)) => match (lhs, rhs) {
            (PhpKind::Null, PhpKind::Null) => true,
            (PhpKind::Bool(lhs), PhpKind::Bool(rhs)) => lhs == rhs,
            (PhpKind::Int(lhs), PhpKind::Int(rhs)) => lhs == rhs,
            (PhpKind::Float(lhs), PhpKind::Float(rhs)) => lhs == rhs,
            (PhpKind::String(lhs), PhpKind::String(rhs)) => lhs == rhs,
            _ => false,
        },
        (PhpView::Array(lhs), PhpView::Array(rhs)) => {
            lhs.len() == rhs.len()
                && lhs
                    .iter()
                    .zip(rhs)
                    .all(|((key, lhs), (other, rhs))| key == other && identical(lhs, rhs))
        }
        _ => false,
    }
}
