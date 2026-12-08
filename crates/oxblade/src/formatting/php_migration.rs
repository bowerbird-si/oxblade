use super::{arguments::Args, dispatch, render_error};
use crate::{
    error::{LimitDiagnostic, Result},
    library::{CallLimits, data_depth_error},
    value::{Arg, Value, ValueMap, expansion_error},
};
use laravel_rust_format_core::{
    ErrorKind as FormatErrorKind, PhpNumber,
    php::PhpKeyRef,
    str::{Pattern, RegexLimits},
};
use serde_json::Value as Json;

mod array_search;
pub(crate) mod collection;
mod decode;
pub(super) mod numeric;
#[doc(hidden)]
pub use collection::PhpCollection;
pub(crate) use collection::{HandleArena, contains_php_collection, loose_eq_with_collections};
pub(super) use decode::{contains_decoded_object, contains_native_container, encode_decoded};

pub(super) fn function<'a>(name: &str, args: Args<'_, 'a, '_>) -> Option<Result<Value<'a>>> {
    dispatch!(name, args, {
        "is_array" => 1..=1, Ok(Value::Bool(is_array(args.value(0)?)));
        "is_string" => 1..=1, Ok(Value::Bool(args.value(0)?.as_str().is_some()));
        "is_null" => 1..=1, Ok(Value::Bool(args.value(0)?.is_null()));
        "numeric_bound" => 1..=1, numeric_bound(args);
        "descending_range" => 2..=2, descending_range(args);
        "numeric_cmp" => 2..=2, numeric_cmp(args);
        "pos" | "neg" | "abs" => 1..=1, numeric::arithmetic(name, args);
        "add" | "sub" | "mul" | "div" | "rem" => 2..=2, numeric::arithmetic(name, args);
        "inc" | "dec" => 1..=1, numeric::advance(name == "inc", args);
        "rel" => 3..=3, numeric::relation(args);
        "spaceship" => 2..=2, numeric::spaceship(args);
        "array_search" => 2..=3, array_search::array_search(args);
        "is_numeric" => 1..=1, is_numeric(args.value(0)?, args.limits).map(Value::Bool);
        "array_key_exists" => 2..=2, array_key_exists(args);
        "array_slice" => 2..=4, array_slice(args);
        "array_fill" => 3..=3, array_fill(args);
        "array_set" | "array_append" => 3..=3, array_write(name == "array_append", args);
        "array_column" => 2..=3, array_column(args);
        "json_decode" => 1..=4, decode::json_decode(args);
        "preg_match" => 2..=2, preg_match(args);
        "collect" => 0..=1, collect_handle(args, None);
        "collection_empty" => 0..=0, Ok(Value::Object(PhpCollection::new(ValueMap::new(), None)));
        "collection_wrap" => 0..=1, collect_handle(args, None);
    })
}

pub(crate) fn collect_with_arena<'a>(
    name: &str,
    args: &[Arg<'a, '_>],
    limits: CallLimits<'_>,
    arena: &HandleArena<'a>,
) -> Option<Result<Value<'a>>> {
    let args = Args::new(name, args).with_limits(limits);
    match name {
        "collect" | "collection_wrap" => Some((|| {
            args.check(0, 1)?;
            collect_handle(args, Some(arena))
        })()),
        "collection_empty" => Some((|| {
            args.check(0, 0)?;
            Ok(Value::Object(PhpCollection::new(
                ValueMap::new(),
                Some(arena),
            )))
        })()),
        "collection_chunk" => {
            if args.len() >= 1
                && args
                    .value(0)
                    .ok()
                    .is_some_and(|v| v.php_collection().is_some())
            {
                return Some(collection_chunk_handles(args, arena));
            }
            None
        }
        _ => None,
    }
}

fn collection_chunk_handles<'a>(
    args: Args<'_, 'a, '_>,
    arena: &HandleArena<'a>,
) -> Result<Value<'a>> {
    args.check(2, 3)?;
    let size = args.int(1)?;
    let preserve = args.bool_or(2, true)?;
    if size <= 0 {
        return Ok(Value::Object(PhpCollection::new(
            ValueMap::new(),
            Some(arena),
        )));
    }
    let receiver = args.value(0)?;
    if let Some(budget) = args.limits.work {
        receiver.charge_entries_work(budget)?;
    }
    let entries = receiver.entries(args.limits.expansion)?;
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    let count = entries.len().div_ceil(size);
    let mut limits = args.limits;
    limits.charge_entries(entries.len())?;
    limits.charge_entries(count)?;
    let mut iter = entries.into_iter();
    let mut outer = ValueMap::with_capacity(count);
    for idx in 0..count {
        let mut inner = ValueMap::new();
        for (pos, (k, v)) in iter.by_ref().take(size).enumerate() {
            let key = if preserve {
                array_key(&k)?
            } else {
                pos.to_string()
            };
            inner.insert(key, v);
        }
        outer.insert(
            idx.to_string(),
            Value::Object(PhpCollection::new(inner, Some(arena))),
        );
    }
    Ok(Value::Object(PhpCollection::new(outer, Some(arena))))
}

fn collect_handle<'a>(
    args: Args<'_, 'a, '_>,
    arena: Option<&HandleArena<'a>>,
) -> Result<Value<'a>> {
    if args.len() == 0 {
        return Ok(Value::Object(PhpCollection::new(ValueMap::new(), arena)));
    }
    let handle = PhpCollection::from_value(args.value(0)?, args.limits, arena)?;
    Ok(Value::Object(handle))
}

fn numeric_bound<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    Ok(
        match crate::eval::range::bound(args.value(0)?, args.limits, true)? {
            PhpNumber::Int(value) => Value::Int(value),
            PhpNumber::Float(value) if value.is_nan() => {
                return Err(render_error("NaN cannot be used as a numeric range bound"));
            }
            // Keep the exponent even for integral floats. Parsing it as an integer
            // would lose PHP's float comparison near the ends of the i64 domain.
            PhpNumber::Float(value) if value == f64::INFINITY => Value::string("1e9999"),
            PhpNumber::Float(value) if value == f64::NEG_INFINITY => Value::string("-1e9999"),
            PhpNumber::Float(value) => Value::string(format!("{value:e}")),
        },
    )
}

fn descending_range<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    use crate::eval::range::{bound, descending};
    Ok(descending(
        bound(args.value(0)?, args.limits, false)?,
        bound(args.value(1)?, args.limits, false)?,
    ))
}

fn numeric_cmp<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    use crate::eval::range::bound;
    let lhs = bound(args.value(0)?, args.limits, true)?;
    let rhs = bound(args.value(1)?, args.limits, true)?;
    let order = match (lhs, rhs) {
        (PhpNumber::Int(lhs), PhpNumber::Int(rhs)) => Some(lhs.cmp(&rhs)),
        _ => lhs.as_f64().partial_cmp(&rhs.as_f64()),
    };
    Ok(Value::Int(
        order.ok_or_else(|| render_error("NaN cannot be used as a numeric loop bound"))? as i64,
    ))
}

fn is_numeric(value: &Value<'_>, limits: CallLimits<'_>) -> Result<bool> {
    if let Some(text) = value.as_str() {
        return Ok(crate::library::numeric_work::number(text, limits)?.is_some());
    }
    match value {
        Value::Object(object) => object
            .underlying()
            .map_or(Ok(false), |v| is_numeric(v, limits)),
        _ => Ok(matches!(
            value,
            Value::Int(_) | Value::Float(_) | Value::Json(Json::Number(_))
        )),
    }
}

fn is_array(value: &Value<'_>) -> bool {
    matches!(
        value,
        Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_))
    ) || matches!(
        value,
        Value::Object(object)
            if object.native_seq_len().is_some() || object.native_map_len().is_some()
    )
}

fn preg_match<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let limits = RegexLimits {
        max_subject_bytes: RegexLimits::default()
            .max_subject_bytes
            .min(args.limits.output),
        max_matches: 1,
        ..RegexLimits::default()
    };
    let pattern = scalar_string(args, 0)?;
    let subject = scalar_string(args, 1)?;
    args.limits.charge_work(
        1usize
            .saturating_add(pattern.len())
            .saturating_add(subject.len()),
    )?;
    match Pattern::with_limits(&pattern, limits).and_then(|pattern| pattern.is_match(&subject)) {
        Ok(matched) => Ok(Value::Int(i64::from(matched))),
        Err(error) if error.kind() == FormatErrorKind::LimitExceeded => Err(
            LimitDiagnostic::from_pcre_message(error.message()).map_or_else(
                || render_error(error.message()),
                |diagnostic| diagnostic.error(None),
            ),
        ),
        Err(error) if error.kind() == FormatErrorKind::Unsupported => {
            Err(render_error(error.to_string()))
        }
        Err(_) => Ok(Value::Bool(false)),
    }
}

fn scalar_string<'s>(args: Args<'s, '_, '_>, index: usize) -> Result<std::borrow::Cow<'s, str>> {
    use laravel_rust_format_core::php::{self, PhpKind};
    let value = args.value(index)?;
    if let Some(text) = value.as_str() {
        return Ok(text.into());
    }
    let kind = match value.scalar() {
        Value::Null => PhpKind::Null,
        Value::Bool(v) => PhpKind::Bool(v),
        Value::Int(v) => PhpKind::Int(v),
        Value::Float(v) => PhpKind::Float(v),
        _ => return Err(args.invalid(index, "a string")),
    };
    Ok(php::strval(&super::php_values::PhpView::Scalar(kind)).into())
}

fn array_key(value: &Value<'_>) -> Result<String> {
    Ok(match value.scalar() {
        Value::Null => String::new(),
        Value::Bool(value) => i64::from(value).to_string(),
        Value::Int(value) => value.to_string(),
        Value::Float(value) => float_key(value).to_string(),
        Value::Str(value) => value.into_owned(),
        _ => return Err(render_error("PHP array keys must be scalar or null")),
    })
}

fn float_key(value: f64) -> i64 {
    if !value.is_finite() {
        return 0;
    }
    let value = value.trunc();
    if (i64::MIN as f64..-(i64::MIN as f64)).contains(&value) {
        return value as i64;
    }
    let modulus = -(i64::MIN as f64) * 2.0;
    ((value % modulus) as i128) as i64
}

fn array_key_exists<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let key = array_key(args.value(0)?)?;
    let array = args.value(1)?;
    let numeric_key = match PhpKeyRef::from_string(&key) {
        PhpKeyRef::Int(key) => usize::try_from(key).ok(),
        PhpKeyRef::String(_) => None,
    };
    Ok(Value::Bool(match array {
        Value::List(values) => numeric_key.is_some_and(|key| key < values.len()),
        Value::Json(Json::Array(values)) => numeric_key.is_some_and(|key| key < values.len()),
        Value::Map(values) => values.contains_key(&key),
        Value::Json(Json::Object(values)) => values.contains_key(&key),
        Value::Object(object) if let Some(len) = object.native_seq_len() => {
            numeric_key.is_some_and(|key| key < len)
        }
        Value::Object(object) if object.native_map_len().is_some() => object.field(&key).is_some(),
        _ => return Err(args.invalid(1, "an array")),
    }))
}

fn array_entries<'a>(args: Args<'_, 'a, '_>) -> Result<Vec<(Value<'a>, Value<'a>)>> {
    let input = args.value(0)?;
    if input.php_collection().is_some() {
        if let Some(budget) = args.limits.work {
            input.charge_entries_work(budget)?;
        }
        return input.entries(args.limits.expansion);
    }
    if !is_array(input) {
        return Err(args.invalid(0, "an array"));
    }
    if !input.owned_depth_within(args.limits.data_depth()) {
        return Err(data_depth_error());
    }
    input.entries(args.limits.expansion)
}

/// Write an array path with PHP's ordered key and list-shape rules.
fn array_write<'a>(append: bool, args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let root = args.value(0)?;
    let value = args.value(2)?;
    let mut limits = args.limits;
    let Value::List(path) = args.value(1)? else {
        return Err(args.invalid(1, "an array path"));
    };
    if !append && path.is_empty() {
        return Err(args.invalid(1, "a nonempty array path"));
    }
    let depth = limits.data_depth();
    if path.len() > depth || !root.owned_depth_within(depth) || !value.owned_depth_within(depth) {
        return Err(data_depth_error());
    }
    let keys = path
        .iter()
        .map(|key| {
            limits.charge_copy(key)?;
            limits.charge_text(key)?;
            array_key(key)
        })
        .collect::<Result<Vec<_>>>()?;
    limits.charge_copy(root)?;
    limits.charge_copy(value)?;
    let updated = set_array_path(root.clone(), &keys, append, value.clone(), &mut limits)?;
    if !updated.owned_depth_within(depth) {
        return Err(data_depth_error());
    }
    Ok(updated)
}

fn set_array_path<'a>(
    input: Value<'a>,
    keys: &[String],
    append: bool,
    value: Value<'a>,
    limits: &mut CallLimits<'_>,
) -> Result<Value<'a>> {
    let path = keys.split_first();
    if path.is_none() && !append {
        return Ok(value);
    }
    if !append
        && let Some((key, [])) = path
        && let Some(text) = input.as_str()
    {
        return write_string_offset(text, key, &value, *limits);
    }
    if let Some(handle) = input.php_collection() {
        handle.set_path(keys, append, value, limits)?;
        return Ok(input);
    }
    let mut fields: ValueMap<'a> = match input {
        Value::List(items) => {
            if items.len() > limits.expansion {
                return Err(expansion_error());
            }
            items
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect()
        }
        Value::Map(fields) => fields,
        input @ Value::Json(Json::Array(_) | Json::Object(_)) => {
            if let Some(budget) = limits.work {
                input.charge_entries_work(budget)?;
            }
            input
                .entries(limits.expansion)?
                .into_iter()
                .map(|(key, value)| Ok((array_key(&key)?, value)))
                .collect::<Result<_>>()?
        }
        // PHP 8.4 still auto-vivifies false (with a deprecation). True
        // and the other scalar types are not empty array receivers.
        Value::Null | Value::Bool(false) | Value::Json(Json::Null | Json::Bool(false)) => {
            ValueMap::new()
        }
        _ => return Err(render_error("PHP array writes require an array or null")),
    };
    if let Some((key, rest)) = path {
        let exists = fields.contains_key(key);
        limits.charge_entries(fields.len().saturating_add(usize::from(!exists)))?;
        let previous = fields
            .get_mut(key)
            .map(|child| std::mem::replace(child, Value::Null));
        let child = set_array_path(previous.unwrap_or(Value::Null), rest, append, value, limits)?;
        fields.insert(key.clone(), child);
    } else {
        limits.charge_entries(fields.len().saturating_add(1))?;
        let highest = fields
            .keys()
            .filter_map(|key| match PhpKeyRef::from_string(key) {
                PhpKeyRef::Int(key) => Some(key),
                PhpKeyRef::String(_) => None,
            })
            .max();
        let key = highest
            .map_or(Some(0), |key| key.checked_add(1))
            .ok_or_else(|| render_error("PHP array append key overflow"))?;
        fields.insert(key.to_string(), value);
    }
    if fields
        .keys()
        .zip(0i64..)
        .all(|(key, i)| PhpKeyRef::from_string(key) == PhpKeyRef::Int(i))
    {
        Ok(Value::List(fields.into_values().collect()))
    } else {
        Ok(Value::Map(fields))
    }
}

/// The migrator only emits nested string writes for an integer key and
/// a literal ASCII byte. Preserve PHP's byte index and space padding.
fn write_string_offset<'a>(
    text: &str,
    key: &str,
    value: &Value<'_>,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let byte = match value.scalar() {
        Value::Int(digit) if (0..=9).contains(&digit) => b'0' + digit as u8,
        Value::Str(byte) if byte.len() == 1 && byte.is_ascii() => byte.as_bytes()[0],
        _ => {
            return Err(render_error(
                "PHP string offset writes require one ASCII byte",
            ));
        }
    };
    let offset = key
        .parse::<i64>()
        .map_err(|_| render_error("PHP string offset must be an integer"))?;
    let index = if offset < 0 {
        usize::try_from(offset.unsigned_abs())
            .ok()
            .and_then(|offset| text.len().checked_sub(offset))
    } else {
        usize::try_from(offset).ok()
    }
    .ok_or_else(|| render_error("invalid PHP string offset"))?;
    let size = index.checked_add(1).map(|size| size.max(text.len()));
    limits.build_text(size)?;
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(size.ok_or_else(data_depth_error)?, b' ');
    bytes[index] = byte;
    String::from_utf8(bytes)
        .map(Value::string)
        .map_err(|_| render_error("PHP string offset write produced invalid UTF-8"))
}

fn array_slice<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let entries = array_entries(args)?;
    let offset = weak_int(args, 1)?;
    let available = entries.len();
    let start = if offset < 0 {
        available.saturating_sub(usize::try_from(offset.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        index(offset).min(available)
    };
    let count = if args.is_null(2) {
        available - start
    } else {
        let length = weak_int(args, 2)?;
        if length < 0 {
            (available - start)
                .saturating_sub(usize::try_from(length.unsigned_abs()).unwrap_or(usize::MAX))
        } else {
            index(length).min(available - start)
        }
    };
    let preserve = args.len() > 3 && weak_bool(args, 3)?;
    let mut next = 0;
    let mut fields = ValueMap::with_capacity(count);
    for (key, value) in entries.into_iter().skip(start).take(count) {
        let key = array_key(&key)?;
        if !preserve && matches!(PhpKeyRef::from_string(&key), PhpKeyRef::Int(_)) {
            fields.insert(next.to_string(), value);
            next += 1;
        } else {
            fields.insert(key, value);
        }
    }
    Ok(array_value(fields))
}

fn index(value: i64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

fn array_fill<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let start = weak_int(args, 0)?;
    let count = weak_int(args, 1)?;
    if !(0..=i64::from(i32::MAX)).contains(&count) {
        return Err(args.invalid(1, "a count between 0 and 2147483647"));
    }
    if count == 0 {
        return Ok(Value::List(Vec::new()));
    }
    start
        .checked_add(count - 1)
        .ok_or_else(|| render_error("PHP array index overflow"))?;
    let value = args.value(2)?;
    let count = index(count);
    if count > args.limits.expansion {
        return Err(expansion_error());
    }
    let mut limits = CallLimits {
        work: args.limits.work,
        shared_budget: args.limits.shared_budget,
        output: args.limits.output / count,
        expansion: args.limits.expansion / count - 1,
        depth: args
            .limits
            .data_depth()
            .checked_sub(1)
            .ok_or_else(data_depth_error)?,
    };
    let depth = limits.depth;
    fill_value_cost(value, &mut limits, depth)?;
    args.limits.charge_work(count)?;
    if let Some(budget) = args.limits.work {
        for _ in 0..count {
            value.charge_copy(budget)?;
        }
    }
    Ok(if start == 0 {
        Value::List(vec![value.clone(); count])
    } else {
        Value::Map(
            (0..count)
                .map(|offset| ((start + offset as i64).to_string(), value.clone()))
                .collect(),
        )
    })
}

fn fill_value_cost(value: &Value<'_>, limits: &mut CallLimits<'_>, depth: usize) -> Result<()> {
    let mut charge_text = |text: &str| {
        limits.check_bytes(Some(text.len()))?;
        limits.output -= text.len();
        Ok(())
    };
    match value {
        Value::Str(text) | Value::Html(text) => charge_text(text),
        value if value.is_marked_html() => charge_text(value.html_str().unwrap_or_default()),
        Value::Json(Json::String(text)) => charge_text(text),
        Value::List(values) => {
            let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
            limits.charge_entries(values.len())?;
            for item in values {
                fill_value_cost(item, limits, depth)?;
            }
            Ok(())
        }
        Value::Map(fields) => {
            let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
            limits.charge_entries(fields.len())?;
            for (key, item) in fields {
                limits.check_bytes(Some(key.len()))?;
                limits.output -= key.len();
                fill_value_cost(item, limits, depth)?;
            }
            Ok(())
        }
        Value::Json(Json::Array(values)) => {
            let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
            limits.charge_entries(values.len())?;
            for item in values {
                fill_value_cost(&Value::Json(item), limits, depth)?;
            }
            Ok(())
        }
        Value::Json(Json::Object(fields)) => {
            let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
            limits.charge_entries(fields.len())?;
            for (key, item) in fields {
                limits.check_bytes(Some(key.len()))?;
                limits.output -= key.len();
                fill_value_cost(&Value::Json(item), limits, depth)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn column_key(args: Args<'_, '_, '_>, index: usize) -> Result<Option<String>> {
    if args.is_null(index) {
        return Ok(None);
    }
    let value = args.value(index)?;
    Ok(Some(match value.as_str() {
        Some(text) => text.to_owned(),
        None => weak_int(args, index)?.to_string(),
    }))
}

fn column_value<'a>(row: &Value<'a>, field: &str) -> Option<Value<'a>> {
    if let PhpKeyRef::Int(key) = PhpKeyRef::from_string(field)
        && let Ok(index) = usize::try_from(key)
    {
        match row {
            Value::List(values) => return values.get(index).cloned(),
            Value::Json(Json::Array(values)) => return values.get(index).map(Value::Json),
            Value::Object(object) if object.native_seq_len().is_some() => {
                return object.native_seq_get(index);
            }
            _ => {}
        }
    }
    row.field(field)
}

fn array_column<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let entries = array_entries(args)?;
    let column = column_key(args, 1)?;
    let index = column_key(args, 2)?;
    let mut fields = ValueMap::new();
    let mut latest = None;
    for (_, row) in entries {
        let Some(value) = (match &column {
            Some(field) => column_value(&row, field),
            None => Some(row.clone()),
        }) else {
            continue;
        };
        if let Some(error) = value.rejected_owned_error() {
            return Err(error);
        }
        let key = if let Some(key) = index.as_deref().and_then(|field| column_value(&row, field)) {
            if let Some(error) = key.rejected_owned_error() {
                return Err(error);
            }
            array_key(&key)?
        } else if let Some(latest) = latest {
            let Some(next) = i64::checked_add(latest, 1) else {
                continue;
            };
            next.to_string()
        } else {
            "0".into()
        };
        if let PhpKeyRef::Int(number) = PhpKeyRef::from_string(&key) {
            latest = Some(latest.map_or(number, |latest: i64| latest.max(number)));
        }
        fields.insert(key, value);
    }
    Ok(array_value(fields))
}

pub(crate) fn array_key_pub(value: &Value<'_>) -> Result<String> {
    array_key(value)
}

fn array_value<'a>(fields: ValueMap<'a>) -> Value<'a> {
    if fields
        .keys()
        .zip(0..)
        .all(|(key, index)| PhpKeyRef::from_string(key) == PhpKeyRef::Int(index))
    {
        Value::List(fields.into_values().collect())
    } else {
        Value::Map(fields)
    }
}

fn weak_int(args: Args<'_, '_, '_>, index: usize) -> Result<i64> {
    use laravel_rust_format_core::PhpNumber;

    let value = args.value(index)?;
    if is_array(value) {
        return Err(args.invalid(index, "an integer"));
    }
    let number = match value.scalar() {
        Value::Int(value) => return Ok(value),
        Value::Bool(value) => return Ok(i64::from(value)),
        Value::Null => return Ok(0),
        Value::Float(value) => Some(PhpNumber::Float(value)),
        _ => value.as_str().map_or(Ok(None), |text| {
            crate::library::numeric_work::number(text, args.limits)
        })?,
    };
    match number {
        Some(PhpNumber::Int(value)) => Ok(value),
        Some(PhpNumber::Float(value)) if (i64::MIN as f64..-(i64::MIN as f64)).contains(&value) => {
            Ok(value as i64)
        }
        _ => Err(args.invalid(index, "an integer")),
    }
}

fn weak_bool(mut args: Args<'_, '_, '_>, index: usize) -> Result<bool> {
    let value = args.value(index)?;
    if is_array(value) || (matches!(value, Value::Object(_)) && !value.is_marked_html()) {
        return Err(args.invalid(index, "a boolean"));
    }
    use laravel_rust_format_core::php;
    Ok(php::boolval(&super::php_values::PhpView::bounded(
        value,
        &mut args.limits,
    )?))
}
