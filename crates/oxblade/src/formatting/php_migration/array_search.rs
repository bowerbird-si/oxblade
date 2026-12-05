use laravel_rust_format_core::php::{self, AsPhpValue, PhpKeyRef, PhpKind};

use super::{Args, Result, Value, fill_value_cost, is_array, weak_bool};
use crate::formatting::{php_values::PhpView, upstream};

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
