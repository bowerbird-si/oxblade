use super::arguments::{Args, formatted};
use super::{dispatch, numbers, php_migration, render_error, sprintf, upstream};
use crate::error::{ErrorKind, Result};
use crate::library::{CallLimits, data_depth_error};
use crate::value::{Value, ValueMap};
use laravel_rust_format_core::php::{
    self, AsPhpValue, JsonFlags, PhpArray, PhpKey, PhpKeyRef, PhpKind, PhpValue,
};
use serde_json::Value as Json;
const UNBOUNDED: usize = usize::MAX;

pub(super) fn function<'a>(name: &str, args: Args<'_, 'a, '_>) -> Option<Result<Value<'a>>> {
    if let Some(result) = numbers::php(name, args) {
        return Some(result);
    }
    let mut limits = args.limits;
    let mut view = |index| PhpView::bounded(args.value(index)?, &mut limits);
    let result = dispatch!(name, args, {
        "echo" => 1..=1, {
            let value = args.value(0)?;
            // Keep the registered display adapter and its trust bit. The final
            // echo still escapes ordinary adapter output and charges its bytes.
            if trusted_html(value) || matches!(value, Value::Object(object) if object.underlying().is_some()) {
                Ok(value.clone())
            } else {
                formatted(php::echo(view(0)?))
            }
        };
        "boolval" => 1..=1, Ok(Value::Bool(php_truth(args.value(0)?)));
        "intval" => 1..=1, Ok(Value::Int(php::intval(&view(0)?)));
        "floatval" => 1..=1, Ok(Value::Float(php::floatval(&view(0)?)));
        "strval" => 1..=1, formatted(php::strval(&view(0)?));
        "loose_eq" => 2..=2, Ok(Value::Bool(php::loose_eq(&view(0)?, &view(1)?)));
        "sprintf" | "sprintf_bytes" => 1..=UNBOUNDED, {
            let parameters = (1..args.len()).map(view).collect::<Result<Vec<_>>>()?;
            let mut limits = args.limits;
            if name == "sprintf_bytes" {
                limits.output = limits.output.min(limits.expansion);
            }
            let bytes = sprintf::bounded(args.str(0)?, &parameters, limits)?;
            if name == "sprintf_bytes" {
                return Ok(Value::List(bytes.into_iter().map(|byte| Value::Int(byte.into())).collect()));
            }
            formatted(String::from_utf8(bytes).map_err(|_| render_error("PHP sprintf produced a non-UTF-8 byte string"))?)
        };
        "array_filter" => 1..=1, {
            let entries = array_entries(args)?;
            php_array(entries.into_iter().filter(|(_, value)| php_truth(value)))
        };
        "array_keys" => 1..=1, array_keys(args);
        "collection_entries" => 1..=1, {
            let entries = array_entries(args)?;
            let mut limits = args.limits;
            limits.charge_entries(entries.len().saturating_mul(3))?;
            Ok(Value::List(entries.into_iter().map(|(key, value)| {
                Value::List(vec![normalize_key(key), value])
            }).collect()))
        };
        "collection_chunk" => 2..=3, collection_chunk(args);
        "array_values" => 1..=1, array_result(php::array_values(&view(0)?));
        "json_encode" => 1..=2, {
            let flags = json_flags(args)?;
            match view(0) {
                Ok(value) => formatted(php::json_encode(&value, flags)
                    .map_err(|error| render_error(error.to_string()))?),
                Err(error) if error.kind != ErrorKind::Limit && php_migration::contains_decoded_object(args.value(0)?, args.limits.data_depth() + 1) => {
                    php_migration::encode_decoded(args.value(0)?, args)
                }
                Err(error) => Err(error),
            }
        };
        "ucfirst" => 1..=1, formatted(php::ucfirst(args.str(0)?));
        "lcfirst" => 1..=1, formatted(php::lcfirst(args.str(0)?));
        "ucwords" | "ucwords_with" => 1..=2, formatted(match args.opt_str(1)? {
            Some(separators) => php::ucwords_with(args.str(0)?, separators),
            None => php::ucwords(args.str(0)?),
        });
        "strtolower" => 1..=1, formatted(php::strtolower(args.str(0)?));
        "strtoupper" => 1..=1, formatted(php::strtoupper(args.str(0)?));
    });
    result
        .or_else(|| super::php_migration::function(name, args))
        .or_else(|| super::php_strings::function(name, args))
}

// PHP truthiness of a collection or object needs only its outer shape, not
// conversion of its nested values. Slot objects are true even when empty.
fn php_truth(value: &Value<'_>) -> bool {
    match value {
        Value::Object(_) => true,
        Value::List(items) => !items.is_empty(),
        Value::Map(items) => !items.is_empty(),
        Value::Json(Json::Array(items)) => !items.is_empty(),
        Value::Json(Json::Object(items)) => !items.is_empty(),
        Value::Json(value) => php_truth(&Value::Json(value).scalar()),
        Value::Null => false,
        Value::Bool(value) => php::boolval(value),
        Value::Int(value) => php::boolval(value),
        Value::Float(value) => php::boolval(value),
        Value::Str(value) | Value::Html(value) => php::boolval(value.as_ref()),
    }
}

fn array_keys<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let value = args.value(0)?;
    let len = match value {
        Value::List(items) => items.len(),
        Value::Map(items) => items.len(),
        Value::Json(Json::Array(items)) => items.len(),
        Value::Json(Json::Object(items)) => items.len(),
        _ => return Err(args.invalid(0, "an array")),
    };
    let mut limits = args.limits;
    limits.charge_entries(len)?;
    let keys = match value {
        Value::Map(items) => items
            .keys()
            .map(|key| normalize_key(Value::string(key.clone())))
            .collect(),
        Value::Json(Json::Object(items)) => items
            .keys()
            .map(|key| normalize_key(Value::string(key.as_str())))
            .collect(),
        _ => (0..len).map(|key| Value::Int(key as i64)).collect(),
    };
    Ok(Value::List(keys))
}

fn array_entries<'a>(args: Args<'_, 'a, '_>) -> Result<Vec<(Value<'a>, Value<'a>)>> {
    let value = args.value(0)?;
    if !matches!(
        value,
        Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_))
    ) {
        return Err(args.invalid(0, "an array"));
    }
    if !value.owned_depth_within(args.limits.data_depth()) {
        return Err(data_depth_error());
    }
    value.entries(args.limits.expansion)
}

fn normalize_key(key: Value<'_>) -> Value<'_> {
    if let Some(key) = key.as_str()
        && let PhpKeyRef::Int(key) = PhpKeyRef::from_string(key)
    {
        return Value::Int(key);
    }
    key
}

fn php_array<'a>(entries: impl Iterator<Item = (Value<'a>, Value<'a>)>) -> Result<Value<'a>> {
    let entries: Vec<_> = entries.collect();
    if entries.iter().zip(0..).all(|((key, _), index)| match key {
        Value::Int(key) => *key == index,
        Value::Str(key) => PhpKeyRef::from_string(key) == PhpKeyRef::Int(index),
        _ => false,
    }) {
        Ok(Value::List(
            entries.into_iter().map(|(_, item)| item).collect(),
        ))
    } else {
        entries
            .into_iter()
            .map(|(key, value)| match key {
                Value::Str(key) => Ok((key.into_owned(), value)),
                Value::Int(key) => Ok((key.to_string(), value)),
                _ => Err(render_error("PHP arrays require integer or string keys")),
            })
            .collect::<Result<_>>()
            .map(Value::Map)
    }
}

fn collection_chunk<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let size = args.int(1)?;
    let preserve = args.bool_or(2, true)?;
    if size <= 0 {
        return Ok(Value::List(Vec::new()));
    }
    let entries = array_entries(args)?;
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    let count = entries.len().div_ceil(size);
    let mut limits = args.limits;
    limits.charge_entries(entries.len())?;
    limits.charge_entries(count)?;
    let mut entries = entries.into_iter();
    Ok(Value::List(
        (0..count)
            .map(|_| {
                let group = entries.by_ref().take(size);
                if preserve {
                    php_array(group)
                } else {
                    Ok(Value::List(group.map(|(_, item)| item).collect()))
                }
            })
            .collect::<Result<_>>()?,
    ))
}

pub(super) enum PhpView<'s> {
    Scalar(PhpKind<'s>),
    Array(Vec<(PhpKeyRef<'s>, Self)>),
}

impl<'s> PhpView<'s> {
    pub(super) fn bounded(value: &'s Value<'_>, limits: &mut CallLimits) -> Result<Self> {
        Self::from_value(value, limits.data_depth(), limits)
    }

    fn from_value(value: &'s Value<'_>, remaining: usize, limits: &mut CallLimits) -> Result<Self> {
        let child_depth = || remaining.checked_sub(1).ok_or_else(data_depth_error);
        Ok(match value {
            Value::Null => Self::Scalar(PhpKind::Null),
            Value::Int(value) => Self::Scalar(PhpKind::Int(*value)),
            Value::Float(value) => Self::Scalar(PhpKind::Float(*value)),
            Value::Bool(value) => Self::Scalar(PhpKind::Bool(*value)),
            Value::Str(value) | Value::Html(value) => Self::Scalar(PhpKind::String(value)),
            Value::List(values) => {
                let remaining = child_depth()?;
                limits.charge_entries(values.len())?;
                Self::Array(
                    values
                        .iter()
                        .enumerate()
                        .map(|(index, value)| {
                            Ok((
                                PhpKeyRef::Int(index as i64),
                                Self::from_value(value, remaining, limits)?,
                            ))
                        })
                        .collect::<Result<_>>()?,
                )
            }
            Value::Map(values) => {
                let remaining = child_depth()?;
                limits.charge_entries(values.len())?;
                Self::Array(
                    values
                        .iter()
                        .map(|(key, value)| {
                            Ok((
                                PhpKeyRef::from_string(key),
                                Self::from_value(value, remaining, limits)?,
                            ))
                        })
                        .collect::<Result<_>>()?,
                )
            }
            Value::Json(value) => Self::from_json(value, remaining, limits)?,
            Value::Object(object) => {
                return Err(render_error(format!(
                    "PHP value helpers do not accept {} objects",
                    object.type_name()
                )));
            }
        })
    }

    pub(super) fn into_owned(self) -> Result<PhpValue> {
        Ok(match self {
            Self::Scalar(PhpKind::Null) => PhpValue::Null,
            Self::Scalar(PhpKind::Bool(value)) => PhpValue::Bool(value),
            Self::Scalar(PhpKind::Int(value)) => PhpValue::Int(value),
            Self::Scalar(PhpKind::Float(value)) => PhpValue::Float(value),
            Self::Scalar(PhpKind::String(value)) => PhpValue::String(value.to_owned()),
            Self::Array(entries) => {
                let mut array = PhpArray::default();
                for (key, value) in entries {
                    let key = match key {
                        PhpKeyRef::Int(key) => PhpKey::Int(key),
                        PhpKeyRef::String(key) => PhpKey::String(key.to_owned()),
                    };
                    array.insert(key, value.into_owned()?);
                }
                PhpValue::Array(array)
            }
            Self::Scalar(PhpKind::Array(_)) => return Err(render_error("invalid PHP array value")),
        })
    }

    fn from_json(value: &'s Json, remaining: usize, limits: &mut CallLimits) -> Result<Self> {
        let child_depth = || remaining.checked_sub(1).ok_or_else(data_depth_error);
        Ok(match value {
            Json::Null => Self::Scalar(PhpKind::Null),
            Json::Bool(value) => Self::Scalar(PhpKind::Bool(*value)),
            Json::Number(value) => Self::Scalar(match value.as_i64() {
                Some(value) => PhpKind::Int(value),
                None => PhpKind::Float(value.as_f64().unwrap_or(f64::NAN)),
            }),
            Json::String(value) => Self::Scalar(PhpKind::String(value)),
            Json::Array(values) => {
                let remaining = child_depth()?;
                limits.charge_entries(values.len())?;
                Self::Array(
                    values
                        .iter()
                        .enumerate()
                        .map(|(index, value)| {
                            Ok((
                                PhpKeyRef::Int(index as i64),
                                Self::from_json(value, remaining, limits)?,
                            ))
                        })
                        .collect::<Result<_>>()?,
                )
            }
            Json::Object(values) => {
                let remaining = child_depth()?;
                limits.charge_entries(values.len())?;
                Self::Array(
                    values
                        .iter()
                        .map(|(key, value)| {
                            Ok((
                                PhpKeyRef::from_string(key),
                                Self::from_json(value, remaining, limits)?,
                            ))
                        })
                        .collect::<Result<_>>()?,
                )
            }
        })
    }
}

impl AsPhpValue for PhpView<'_> {
    type Element = Self;

    fn kind(&self) -> PhpKind<'_> {
        match self {
            Self::Scalar(kind) => *kind,
            Self::Array(entries) => PhpKind::Array(entries.len()),
        }
    }

    fn entries(&self) -> impl Iterator<Item = (PhpKeyRef<'_>, &Self)> {
        let entries = match self {
            Self::Scalar(_) => &[][..],
            Self::Array(entries) => entries.as_slice(),
        };
        entries.iter().map(|(key, value)| (*key, value))
    }
}

fn array_result<'a>(result: laravel_rust_format_core::Result<PhpArray>) -> Result<Value<'a>> {
    let array = upstream(result)?;
    Ok(from_php(&array))
}

pub(super) fn from_php<'a>(value: &(impl AsPhpValue + ?Sized)) -> Value<'a> {
    match value.kind() {
        PhpKind::Null => Value::Null,
        PhpKind::Bool(value) => Value::Bool(value),
        PhpKind::Int(value) => Value::Int(value),
        PhpKind::Float(value) => Value::Float(value),
        PhpKind::String(value) => Value::string(value.to_owned()),
        PhpKind::Array(_) => {
            if value
                .entries()
                .enumerate()
                .all(|(index, (key, _))| key == PhpKeyRef::Int(index as i64))
            {
                Value::List(value.entries().map(|(_, value)| from_php(value)).collect())
            } else {
                Value::Map(
                    value
                        .entries()
                        .map(|(key, value)| {
                            let key = match key {
                                PhpKeyRef::Int(key) => key.to_string(),
                                PhpKeyRef::String(key) => key.to_owned(),
                            };
                            (key, from_php(value))
                        })
                        .collect::<ValueMap<'a>>(),
                )
            }
        }
    }
}

fn json_flags(args: Args<'_, '_, '_>) -> Result<JsonFlags> {
    let mut bits = args.int_or(1, 0)?;
    let mut flags = JsonFlags::NONE;
    for (bit, flag) in [
        (1, JsonFlags::HEX_TAG),
        (2, JsonFlags::HEX_AMP),
        (4, JsonFlags::HEX_APOS),
        (8, JsonFlags::HEX_QUOT),
        (64, JsonFlags::UNESCAPED_SLASHES),
        (128, JsonFlags::PRETTY_PRINT),
        (256, JsonFlags::UNESCAPED_UNICODE),
        (1024, JsonFlags::PRESERVE_ZERO_FRACTION),
    ] {
        if bits & bit != 0 {
            bits &= !bit;
            flags |= flag;
        }
    }
    if bits != 0 {
        return Err(args.invalid(1, "supported PHP JSON flags"));
    }
    Ok(flags)
}

/// Whether a value is markup the application marked as trusted.
fn trusted_html(value: &Value<'_>) -> bool {
    match value {
        Value::Html(_) => true,
        Value::Object(object) => object.is_trusted_html(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{formatting, value::Arg};

    #[test]
    fn php_collection_helpers_respect_expansion_limits() {
        let limits = CallLimits {
            expansion: 2,
            ..CallLimits::default()
        };
        for (name, args) in [
            (
                "php::array_keys",
                vec![Arg::Value(Value::List(vec![Value::Null; 3]))],
            ),
            (
                "php::collection_entries",
                vec![Arg::Value(Value::List(vec![Value::Null; 2]))],
            ),
            (
                "php::collection_chunk",
                vec![
                    Arg::Value(Value::List(vec![Value::Null; 2])),
                    Arg::Value(Value::Int(1)),
                ],
            ),
        ] {
            let result = formatting::call(name, args, None, limits);
            assert!(
                matches!(result, Some(Err(error)) if error.kind == ErrorKind::Limit),
                "{name}"
            );
        }
    }
}
