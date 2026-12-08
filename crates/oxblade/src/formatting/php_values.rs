use super::arguments::{Args, formatted};
use super::{dispatch, numbers, php_migration, render_error, sprintf, upstream};
use crate::error::{ErrorKind, Result};
use crate::library::{CallLimits, data_depth_error};
use crate::value::{Arg, Value, ValueMap};
use laravel_rust_format_core::php::{
    self, AsPhpValue, JsonFlags, PhpArray, PhpKey, PhpKeyRef, PhpKind, PhpValue,
};
use serde_json::Value as Json;
use std::borrow::Cow;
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
            } else if value.php_collection().is_some() {
                formatted(php_migration::PhpCollection::display_with_limits(
                    value,
                    crate::encode::JsonFlags::default(),
                    args.limits,
                )?)
            } else {
                formatted(php::echo(view(0)?))
            }
        };
        "boolval" => 1..=1, Ok(Value::Bool(php_truth(args.value(0)?)));
        "intval" => 1..=1, {
            let value = view(0)?;
            charge_numeric_cast(&value, args.limits)?;
            Ok(Value::Int(php::intval(&value)))
        };
        "floatval" => 1..=1, {
            let value = view(0)?;
            charge_numeric_cast(&value, args.limits)?;
            Ok(Value::Float(php::floatval(&value)))
        };
        "strval" => 1..=1, {
            let value = args.value(0)?;
            if value.php_collection().is_some() {
                formatted(php_migration::PhpCollection::display_with_limits(
                    value,
                    crate::encode::JsonFlags::default(),
                    args.limits,
                )?)
            } else {
                formatted(php::strval(&view(0)?))
            }
        };
        "loose_eq" => 2..=2, {
            let left = args.value(0)?;
            let right = args.value(1)?;
            if left.php_collection().is_some() || right.php_collection().is_some() {
                php_migration::loose_eq_with_collections(left, right, args.limits).map(Value::Bool)
            } else {
                match (view(0), view(1)) {
                    (Ok(l), Ok(r)) => loose_eq(&l, &r, args.limits).map(Value::Bool),
                    (Err(error), _) | (_, Err(error))
                        if error.kind != ErrorKind::Limit
                            && (php_migration::contains_php_collection(
                                left,
                                args.limits.data_depth() + 1,
                                args.limits,
                            )? || php_migration::contains_php_collection(
                                right,
                                args.limits.data_depth() + 1,
                                args.limits,
                            )?) =>
                    {
                        php_migration::loose_eq_with_collections(left, right, args.limits)
                            .map(Value::Bool)
                    }
                    (Err(error), _) | (_, Err(error)) => Err(error),
                }
            }
        };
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
            let entries = collection_or_array_entries(args)?;
            php_array(entries.into_iter().filter(|(_, value)| php_truth(value)))
        };
        "data_get" => 2..=3, php_data_get(args);
        "offset_get" | "offset_coalesce" | "offset_isset" | "offset_empty" | "destructure_get" => 2..=2, {
            let mode = match name {
                "offset_get" => Offset::Read,
                "offset_coalesce" => Offset::Coalesce,
                "offset_isset" => Offset::Isset,
                "destructure_get" => Offset::Destructure,
                _ => Offset::Empty,
            };
            offset(args.value(0)?, args.value(1)?, mode, args.limits)
        };
        "array_key" => 1..=1, {
            let key = offset_array_key(args.value(0)?, args.limits)?;
            Ok(normalize_key(Value::string(key.into_owned())))
        };
        "collection_join" | "collection_implode" => 2..=3, collection_join(args, name == "collection_implode");
        "collection_pluck" => 2..=3, collection_pluck(args);
        "array_keys" => 1..=1, array_keys(args);
        "array_reverse" => 1..=1, {
            let entries = array_entries(args)?;
            let mut limits = args.limits;
            limits.charge_entries(entries.len())?;
            let mut next = 0i64;
            php_array(entries.into_iter().rev().map(|(key, value)| {
                let key = match normalize_key(key) {
                    Value::Int(_) => {
                        let key = next;
                        next += 1;
                        Value::Int(key)
                    }
                    key => key,
                };
                (key, value)
            }))
        };
        "collection_entries" => 1..=1, {
            let entries = collection_or_array_entries(args)?;
            let mut limits = args.limits;
            limits.charge_entries(entries.len().saturating_mul(3))?;
            Ok(Value::List(entries.into_iter().map(|(key, value)| {
                Value::List(vec![normalize_key(key), value])
            }).collect()))
        };
        "collection_chunk" => 2..=3, collection_chunk(args);
        "array_values" => 1..=1, {
            match view(0) {
                Ok(value) => {
                    let array = upstream(php::array_values(&value))?;
                    Ok(from_php(&array))
                }
                Err(error)
                    if error.kind != ErrorKind::Limit
                        && php_migration::contains_php_collection(
                            args.value(0)?,
                            args.limits.data_depth() + 1,
                            args.limits,
                        )? =>
                {
                    let entries = array_entries(args)?;
                    let mut limits = args.limits;
                    limits.charge_entries(entries.len())?;
                    Ok(Value::List(entries.into_iter().map(|(_, value)| value).collect()))
                }
                Err(error) => Err(error),
            }
        };
        "json_encode" => 1..=2, {
            let flags = json_flags(args)?;
            match view(0) {
                Ok(value) => {
                    value.charge_text_tree(args.limits)?;
                    formatted(php::json_encode(&value, flags)
                        .map_err(|error| render_error(error.to_string()))?)
                },
                Err(error)
                    if error.kind != ErrorKind::Limit
                        && (php_migration::contains_decoded_object(
                            args.value(0)?,
                            args.limits.data_depth() + 1,
                        ) || php_migration::contains_native_container(
                            args.value(0)?,
                            args.limits.data_depth() + 1,
                        ) || php_migration::contains_php_collection(
                            args.value(0)?,
                            args.limits.data_depth() + 1,
                            args.limits,
                        )?) =>
                {
                    php_migration::encode_decoded(args.value(0)?, args)
                }
                Err(error) => Err(error),
            }
        };
        "ucfirst" => 1..=1, formatted(php::ucfirst(args.scan(0)?));
        "lcfirst" => 1..=1, formatted(php::lcfirst(args.scan(0)?));
        "ucwords" | "ucwords_with" => 1..=2, formatted(match args.opt_str(1)? {
            Some(separators) => {
                let text = args.scan(0)?;
                args.limits.charge_work(separators.len())?;
                php::ucwords_with(text, separators)
            }
            None => php::ucwords(args.scan(0)?),
        });
        "strtolower" => 1..=1, formatted(php::strtolower(args.scan(0)?));
        "strtoupper" => 1..=1, formatted(php::strtoupper(args.scan(0)?));
    });
    result
        .or_else(|| super::php_migration::function(name, args))
        .or_else(|| super::php_strings::function(name, args))
}

pub(super) fn charge_numeric_cast(value: &PhpView<'_>, limits: CallLimits<'_>) -> Result<()> {
    if let PhpKind::String(text) = value.kind() {
        crate::library::numeric_work::charge(text, false, limits)?;
    }
    Ok(())
}

pub(super) fn loose_eq_plain(
    left: &Value<'_>,
    right: &Value<'_>,
    mut limits: CallLimits<'_>,
) -> Result<bool> {
    let left_view = PhpView::bounded(left, &mut limits)?;
    let right_view = PhpView::bounded(right, &mut limits)?;
    loose_eq(&left_view, &right_view, limits)
}

fn loose_eq(left: &PhpView<'_>, right: &PhpView<'_>, limits: CallLimits<'_>) -> Result<bool> {
    use crate::library::numeric_work;
    use PhpKind::{Array, Float, Int, String};

    match (left.kind(), right.kind()) {
        (Array(a), Array(b)) if a == b => {
            limits.charge_work(b)?;
            let mut fields = std::collections::HashMap::with_capacity(b);
            for (key, value) in right.entries() {
                if let PhpKeyRef::String(key) = key {
                    limits.charge_work(key.len())?;
                }
                fields.insert(key, value);
            }
            for (key, value) in left.entries() {
                limits.charge_work(1)?;
                if let PhpKeyRef::String(key) = key {
                    limits.charge_work(key.len())?;
                }
                let Some(other) = fields.get(&key) else {
                    return Ok(false);
                };
                if !loose_eq(value, other, limits)? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        (String(a), String(b)) => {
            if limits.equal_text(a, b)? {
                return Ok(true);
            }
            return php_migration::numeric::compare_strings(a, b, limits)
                .map(std::cmp::Ordering::is_eq);
        }
        (Int(_), String(text)) | (String(text), Int(_)) => {
            numeric_work::charge(text, true, limits)?
        }
        (Float(number), String(text)) | (String(text), Float(number)) if !number.is_nan() => {
            numeric_work::charge(text, true, limits)?;
        }
        _ => {}
    }
    Ok(php::loose_eq(left, right))
}

// PHP truthiness of a collection or object needs only its outer shape, not
// conversion of its nested values. Slot objects are true even when empty.
pub(super) fn php_truth(value: &Value<'_>) -> bool {
    match value {
        Value::Object(object) => {
            if let Some(len) = object.native_seq_len().or_else(|| object.native_map_len()) {
                return len != 0;
            }
            object
                .as_any()
                .and_then(|any| any.downcast_ref::<crate::render::marked::MarkedHtmlObject>())
                .is_none_or(|marked| php::boolval(marked.clean_str()))
        }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Offset {
    Read,
    Destructure,
    Coalesce,
    Isset,
    Empty,
}

impl Offset {
    fn result<'a>(
        self,
        found: Option<&Value<'a>>,
        mut limits: CallLimits<'_>,
    ) -> Result<Value<'a>> {
        Ok(match self {
            Self::Isset => Value::Bool(found.is_some_and(|v| !v.is_null())),
            Self::Empty => Value::Bool(!found.is_some_and(php_truth)),
            Self::Read | Self::Coalesce | Self::Destructure => {
                let Some(value) = found else {
                    if self == Self::Destructure {
                        return Err(render_error("missing PHP destructuring key"));
                    }
                    return Ok(Value::Null);
                };
                let mut bytes = 0;
                let depth = limits.data_depth();
                bound_owned(value, &mut limits, &mut bytes, depth)?;
                value.clone()
            }
        })
    }
}

// Borrowed JSON does not copy its contents. Check the owned part of a result
// before cloning so a single offset cannot duplicate an unbounded subtree.
fn bound_owned(
    value: &Value<'_>,
    limits: &mut CallLimits<'_>,
    bytes: &mut usize,
    depth: usize,
) -> Result<()> {
    match value {
        Value::Str(Cow::Owned(text)) | Value::Html(Cow::Owned(text)) => {
            charge_offset_bytes(limits, bytes, text.len())
        }
        value if value.is_marked_html() => {
            charge_offset_bytes(limits, bytes, value.html_str().map_or(0, str::len))
        }
        Value::List(items) => {
            let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
            limits.charge_entries(items.len())?;
            for item in items {
                bound_owned(item, limits, bytes, depth)?;
            }
            Ok(())
        }
        Value::Map(items) => {
            let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
            limits.charge_entries(items.len())?;
            for (key, item) in items {
                charge_offset_bytes(limits, bytes, key.len())?;
                bound_owned(item, limits, bytes, depth)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn charge_offset_bytes(limits: &CallLimits<'_>, bytes: &mut usize, size: usize) -> Result<()> {
    let total = bytes.checked_add(size);
    limits.check_bytes(total)?;
    *bytes = total.unwrap_or(usize::MAX);
    Ok(())
}

fn offset<'a>(
    mut receiver: &Value<'a>,
    index: &Value<'a>,
    mode: Offset,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let mut remaining = limits.data_depth();
    while let Value::Object(object) = receiver
        && !receiver.is_marked_html()
    {
        if mode != Offset::Destructure
            && let Some(value) = object.underlying()
        {
            remaining = remaining.checked_sub(1).ok_or_else(data_depth_error)?;
            receiver = value;
            continue;
        }
        if let Some(handle) = object.php_collection() {
            limits.charge_text(index)?;
            if let Some(text) = index.as_str() {
                limits.check_bytes(Some(text.len()))?;
            }
            let key = php_migration::array_key_pub(index)?;
            return match mode {
                Offset::Isset => Ok(Value::Bool(handle.offset_exists(&key)?)),
                Offset::Empty => Ok(Value::Bool(handle.offset_is_empty(&key)?)),
                Offset::Destructure => {
                    if !handle.contains_key(&key)? {
                        return Err(render_error("missing PHP destructuring key"));
                    }
                    let value = handle.get_key(&key, limits)?.unwrap_or(Value::Null);
                    mode.result(Some(&value), limits)
                }
                Offset::Read | Offset::Coalesce => {
                    let value = handle.get_key(&key, limits)?;
                    mode.result(value.as_ref(), limits)
                }
            };
        }
        let mut key_limits = limits;
        bound_owned(index, &mut key_limits, &mut 0, limits.data_depth())?;
        let argument = || vec![Arg::Value(index.clone())];
        if matches!(mode, Offset::Coalesce | Offset::Isset | Offset::Empty)
            && let Some(exists) = object.method_with_limits("offset_exists", argument(), limits)
        {
            let exists = php_truth(&exists?);
            if mode == Offset::Isset {
                return Ok(Value::Bool(exists));
            }
            if !exists {
                return mode.result(None, limits);
            }
        }
        if let Some(value) = object.method_with_limits("offset_get", argument(), limits) {
            return mode.result(Some(&value?), limits);
        }
        if let Some(len) = object.native_seq_len() {
            let key = offset_array_key(index, limits)?;
            let value = match PhpKeyRef::from_string(&key) {
                PhpKeyRef::Int(idx) => usize::try_from(idx)
                    .ok()
                    .filter(|&i| i < len)
                    .and_then(|i| object.native_seq_get(i)),
                PhpKeyRef::String(_) => None,
            };
            return mode.result(value.as_ref(), limits);
        }
        if object.native_map_len().is_some() {
            let value = object.field(&offset_array_key(index, limits)?);
            return mode.result(value.as_ref(), limits);
        }
        if mode == Offset::Destructure {
            return Err(render_error(
                "PHP destructuring requires an array or ArrayAccess",
            ));
        }
        let value = object.field(&offset_array_key(index, limits)?);
        return mode.result(value.as_ref(), limits);
    }
    // PHP assigns null when destructuring a scalar, including a string.
    // The string byte-read behavior belongs only to ordinary offsets.
    if mode == Offset::Destructure
        && !matches!(
            receiver,
            Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_))
        )
    {
        return Ok(Value::Null);
    }
    let text = receiver.html_str().or_else(|| receiver.as_str());
    if let Some(text) = text {
        return string_offset(text, index, mode, limits);
    }
    let found = match receiver {
        Value::List(items) => {
            let key = offset_array_key(index, limits)?;
            let index = PhpKeyRef::from_string(&key);
            match index {
                PhpKeyRef::Int(index) => usize::try_from(index).ok().and_then(|i| items.get(i)),
                PhpKeyRef::String(_) => None,
            }
        }
        Value::Map(items) => items.get(offset_array_key(index, limits)?.as_ref()),
        Value::Json(Json::Array(items)) => {
            let key = offset_array_key(index, limits)?;
            let found = match PhpKeyRef::from_string(&key) {
                PhpKeyRef::Int(index) => usize::try_from(index).ok().and_then(|i| items.get(i)),
                PhpKeyRef::String(_) => None,
            }
            .map(Value::Json);
            return mode.result(found.as_ref(), limits);
        }
        Value::Json(Json::Object(items)) => {
            let found = items
                .get(offset_array_key(index, limits)?.as_ref())
                .map(Value::Json);
            return mode.result(found.as_ref(), limits);
        }
        _ => None,
    };
    mode.result(found, limits)
}

fn offset_array_key<'s>(index: &'s Value<'_>, limits: CallLimits<'_>) -> Result<Cow<'s, str>> {
    if let Some(text) = index.as_str() {
        limits.check_bytes(Some(text.len()))?;
        return Ok(Cow::Borrowed(text));
    }
    if let Some(text) = index.html_str() {
        limits.check_bytes(Some(text.len()))?;
        return Ok(Cow::Borrowed(text));
    }
    Ok(match index {
        Value::Int(_)
        | Value::Float(_)
        | Value::Bool(_)
        | Value::Json(Json::Number(_) | Json::Bool(_)) => {
            Cow::Owned(offset_integer(index, limits)?.to_string())
        }
        value if value.is_null() => Cow::Borrowed(""),
        _ => return Err(render_error("PHP array offset requires a scalar key")),
    })
}

fn offset_integer(index: &Value<'_>, mut limits: CallLimits<'_>) -> Result<i64> {
    let index = PhpView::bounded(index, &mut limits)?;
    charge_numeric_cast(&index, limits)?;
    Ok(php::intval(&index))
}

fn string_offset<'a>(
    text: &str,
    index: &Value<'_>,
    mode: Offset,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let key = index.html_str().or_else(|| index.as_str());
    let position = if let Some(key) = key {
        limits.check_bytes(Some(key.len()))?;
        string_offset_position(key, mode, limits)?
    } else {
        match index {
            Value::Int(_)
            | Value::Float(_)
            | Value::Bool(_)
            | Value::Null
            | Value::Json(Json::Number(_) | Json::Bool(_) | Json::Null) => {
                Some(offset_integer(index, limits)?)
            }
            _ if matches!(mode, Offset::Isset | Offset::Empty) => None,
            _ => return Err(render_error("PHP string offset requires a scalar key")),
        }
    };
    if position.is_none() && mode == Offset::Read {
        return Err(render_error("invalid PHP string offset"));
    }
    let byte = position.and_then(|position| {
        let index = if position < 0 {
            text.len()
                .checked_sub(usize::try_from(position.unsigned_abs()).ok()?)?
        } else {
            usize::try_from(position).ok()?
        };
        text.as_bytes().get(index).copied()
    });
    match (mode, byte) {
        (Offset::Isset, byte) => Ok(Value::Bool(byte.is_some())),
        (Offset::Empty, byte) => Ok(Value::Bool(byte.is_none_or(|b| b == b'0'))),
        (Offset::Read, None) => Ok(Value::string("")),
        (Offset::Coalesce, None) => Ok(Value::Null),
        (_, Some(b)) if b.is_ascii() => {
            limits.check_bytes(Some(1))?;
            Ok(Value::string(char::from(b).to_string()))
        }
        _ => Err(render_error(
            "PHP string offset selected a non-UTF-8 byte; select or decode it in the view model",
        )),
    }
}

fn string_offset_position(key: &str, mode: Offset, limits: CallLimits<'_>) -> Result<Option<i64>> {
    let space = |byte: u8| matches!(byte, b' ' | b'\t'..=b'\r');
    let mut start = 0;
    for byte in key.bytes() {
        limits.charge_work(1)?;
        if !space(byte) {
            break;
        }
        start += 1;
    }
    let mut end = key.len();
    for byte in key[start..].bytes().rev() {
        limits.charge_work(1)?;
        if !space(byte) {
            break;
        }
        end -= 1;
    }
    let key = &key[start..end];
    let sign = usize::from(key.starts_with(['+', '-']));
    let mut digits = 0;
    for &byte in &key.as_bytes()[sign..] {
        limits.charge_work(1)?;
        if !byte.is_ascii_digit() {
            break;
        }
        digits += 1;
    }
    let (number, suffix) = key.split_at(sign + digits);
    if digits == 0 || !suffix.is_empty() && matches!(mode, Offset::Isset | Offset::Empty) {
        return Ok(None);
    }
    // A numeric prefix can be used by a read (with a PHP warning), but a
    // decimal or exponent denotes a float rather than an integer offset.
    let exponent = suffix
        .strip_prefix(['e', 'E'])
        .map(|s| s.strip_prefix(['+', '-']).unwrap_or(s));
    if suffix.starts_with('.')
        || exponent.is_some_and(|s| s.as_bytes().first().is_some_and(u8::is_ascii_digit))
    {
        return Ok(None);
    }
    limits.charge_work(number.len())?;
    Ok(number.parse().ok())
}

fn collection_pluck<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let path = args.value(1)?;
    let path = (!path.is_null())
        .then(|| offset_array_key(path, args.limits))
        .transpose()?;
    let key = args.opt_str(2)?;
    let input = collection_or_array_entries(args)?;
    let mut limits = args.limits;
    limits.charge_entries(input.len())?;
    if let Some(key) = key {
        let mut output = ValueMap::new();
        for (_, value) in input {
            let item_key = project(&value, key, limits)?;
            let projected = if let Some(path) = &path {
                project(&value, path, limits)?
            } else {
                value
            };
            output.insert(offset_array_key(&item_key, limits)?.into_owned(), projected);
        }
        php_array(
            output
                .into_iter()
                .map(|(key, value)| (normalize_key(Value::string(key)), value)),
        )
    } else {
        Ok(Value::List(
            input
                .into_iter()
                .map(|(_, value)| {
                    if let Some(path) = &path {
                        project(&value, path, limits)
                    } else {
                        Ok(value)
                    }
                })
                .collect::<Result<_>>()?,
        ))
    }
}

fn php_data_get<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let source = args.value(0)?;
    let limits = args.limits;
    let depth = limits.data_depth();
    let path = args.value(1)?;
    let found = if path.is_null() {
        limits.charge_copy(source)?;
        return Ok(source.clone());
    } else if let Some(path) = path.as_str() {
        limits.check_bytes(Some(path.len()))?;
        limits.charge_work(path.len())?;
        crate::collections::data_get_segments(
            source,
            &path.split('.').collect::<Vec<_>>(),
            depth,
            limits,
        )?
    } else if matches!(
        path,
        Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_))
    ) || matches!(
        path,
        Value::Object(object)
            if object.native_seq_len().is_some() || object.native_map_len().is_some()
    ) {
        if let Some(work) = limits.work {
            path.charge_entries_work(work)?;
        }
        let entries = path.entries(limits.expansion)?;
        let keys = entries
            .iter()
            .map(|(_, value)| match value.scalar() {
                Value::Int(index) => Ok(index.to_string()),
                value => value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| args.invalid(1, "an array of string or integer keys")),
            })
            .collect::<Result<Vec<_>>>()?;
        let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
        crate::collections::data_get_segments(source, &keys, depth, limits)?
    } else {
        let path = match path.scalar() {
            Value::Int(index) => index.to_string(),
            _ => return Err(args.invalid(1, "a string, integer, null or array of keys")),
        };
        crate::collections::data_get_segments(source, &[&path], depth, limits)?
    };
    if let Some(value) = found {
        return Ok(value);
    }
    if args.len() == 3 {
        let fallback = args.value(2)?;
        limits.charge_copy(fallback)?;
        return Ok(fallback.clone());
    }
    Ok(Value::Null)
}

fn project<'a>(value: &Value<'a>, path: &str, limits: CallLimits<'_>) -> Result<Value<'a>> {
    limits.check_bytes(Some(path.len()))?;
    Ok(
        crate::collections::data_get(value, path, limits.data_depth(), limits)?
            .unwrap_or(Value::Null),
    )
}

fn collection_join<'a>(args: Args<'_, 'a, '_>, implode: bool) -> Result<Value<'a>> {
    let field_or_glue = args.opt_str(1)?.unwrap_or("");
    let glue_or_final = args.opt_str(2)?.unwrap_or("");
    let mut parts = collection_or_array_entries(args)?;
    let mut limits = args.limits;
    limits.charge_entries(parts.len())?;
    let mut output = String::new();
    let custom_final =
        !implode && args.len() == 3 && (args.value(2)?.is_null() || !glue_or_final.is_empty());
    let tail = if custom_final {
        let tail = parts.pop();
        if parts.is_empty() {
            return Ok(tail.map_or_else(|| Value::string(""), |(_, value)| value));
        }
        tail
    } else {
        None
    };
    // Matches Laravel 13 `Collection::implode`: arrays and non-`Illuminate\Support\Stringable`
    // objects (including nested `Collection`s) project the field/key argument rather than joining.
    let project_items = parts.first().is_some_and(|(_, item)| match item {
        Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_)) => true,
        Value::Object(object) => object.underlying().is_none() && object.display_text().is_none(),
        _ => false,
    });
    let glue = if project_items {
        if implode { glue_or_final } else { "" }
    } else {
        field_or_glue
    };
    for (index, (_, value)) in parts.into_iter().enumerate() {
        if index != 0 {
            append_text(&mut output, glue, limits)?;
        }
        let value = if project_items {
            project(&value, field_or_glue, limits)?
        } else {
            value
        };
        append_join_value(&mut output, &value, limits)?;
    }
    if let Some((_, tail)) = tail {
        append_text(&mut output, glue_or_final, limits)?;
        append_join_value(&mut output, &tail, limits)?;
    }
    Ok(Value::string(output))
}

fn append_join_value(
    output: &mut String,
    value: &Value<'_>,
    mut limits: CallLimits<'_>,
) -> Result<()> {
    match value {
        Value::Str(text) | Value::Html(text) => append_text(output, text, limits),
        Value::Json(Json::String(text)) => append_text(output, text, limits),
        Value::Object(_) => append_text(output, &value.display_with_limits(limits)?, limits),
        value => append_text(
            output,
            &php::strval(&PhpView::bounded(value, &mut limits)?),
            limits,
        ),
    }
}

fn append_text(output: &mut String, fragment: &str, limits: CallLimits<'_>) -> Result<()> {
    limits.check_bytes(output.len().checked_add(fragment.len()))?;
    limits.charge_work(fragment.len())?;
    output.push_str(fragment);
    Ok(())
}

fn array_keys<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let value = args.value(0)?;
    if let Some(handle) = value.php_collection() {
        return Ok(Value::List(handle.keys(args.limits)?));
    }
    let len = match value {
        Value::List(items) => items.len(),
        Value::Map(items) => items.len(),
        Value::Json(Json::Array(items)) => items.len(),
        Value::Json(Json::Object(items)) => items.len(),
        Value::Object(object)
            if let Some(len) = object.native_seq_len().or_else(|| object.native_map_len()) =>
        {
            len
        }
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
        Value::Object(object) if object.native_map_len().is_some() => {
            if let Some(names) = object.native_field_names() {
                names
                    .into_iter()
                    .map(|key| normalize_key(Value::string(key.into_owned())))
                    .collect()
            } else {
                object
                    .entries(args.limits.expansion)?
                    .into_iter()
                    .map(|(key, _)| normalize_key(key))
                    .collect()
            }
        }
        _ => (0..len).map(|key| Value::Int(key as i64)).collect(),
    };
    Ok(Value::List(keys))
}

fn array_entries<'a>(args: Args<'_, 'a, '_>) -> Result<Vec<(Value<'a>, Value<'a>)>> {
    let value = args.value(0)?;
    if !matches!(
        value,
        Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_))
    ) && !matches!(
        value,
        Value::Object(object)
            if object.native_seq_len().is_some() || object.native_map_len().is_some()
    ) {
        return Err(args.invalid(0, "an array"));
    }
    if let Some(budget) = args.limits.work {
        value.charge_entries_work(budget)?;
    }
    if !value.owned_depth_within(args.limits.data_depth()) {
        return Err(data_depth_error());
    }
    value.entries(args.limits.expansion)
}

fn collection_or_array_entries<'a>(args: Args<'_, 'a, '_>) -> Result<Vec<(Value<'a>, Value<'a>)>> {
    let value = args.value(0)?;
    if value.php_collection().is_some() {
        if let Some(budget) = args.limits.work {
            value.charge_entries_work(budget)?;
        }
        return value.entries(args.limits.expansion);
    }
    array_entries(args)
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
    let entries = collection_or_array_entries(args)?;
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
    pub(super) fn bounded(value: &'s Value<'_>, limits: &mut CallLimits<'_>) -> Result<Self> {
        Self::from_value(value, limits.data_depth(), limits)
    }

    fn from_value(
        value: &'s Value<'_>,
        remaining: usize,
        limits: &mut CallLimits<'_>,
    ) -> Result<Self> {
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
                if let Some(text) = value.html_str() {
                    Self::Scalar(PhpKind::String(text))
                } else {
                    return Err(render_error(format!(
                        "PHP value helpers do not accept {} objects",
                        object.type_name()
                    )));
                }
            }
        })
    }

    pub(super) fn charge_text_tree(&self, limits: CallLimits<'_>) -> Result<()> {
        match self {
            Self::Scalar(PhpKind::String(text)) => limits.charge_work(text.len())?,
            Self::Array(entries) => {
                for (key, value) in entries {
                    if let PhpKeyRef::String(key) = key {
                        limits.charge_work(key.len())?;
                    }
                    value.charge_text_tree(limits)?;
                }
            }
            _ => {}
        }
        Ok(())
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

    fn from_json(value: &'s Json, remaining: usize, limits: &mut CallLimits<'_>) -> Result<Self> {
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
    fn php_offset_checks_byte_and_owned_result_limits() {
        let limits = CallLimits {
            output: 3,
            expansion: 1,
            ..CallLimits::default()
        };
        for (receiver, key) in [
            (Value::string("abc"), Value::string("0001")),
            (
                Value::List(vec![Value::List(vec![Value::Null; 2])]),
                Value::Int(0),
            ),
            (
                Value::List(vec![Value::string(String::from("large"))]),
                Value::Int(0),
            ),
        ] {
            let result = formatting::call(
                "php::offset_get",
                vec![Arg::Value(receiver), Arg::Value(key)],
                None,
                limits,
            );
            assert!(matches!(result, Some(Err(error)) if error.kind == ErrorKind::Limit));
        }
    }

    #[test]
    fn php_collection_join_checks_bytes_before_appending() {
        let result = formatting::call(
            "php::collection_join",
            vec![
                Arg::Value(Value::List(vec![Value::string("ab"), Value::string("cd")])),
                Arg::Value(Value::string(",")),
            ],
            None,
            CallLimits {
                output: 4,
                ..CallLimits::default()
            },
        );
        assert!(matches!(result, Some(Err(error)) if error.kind == ErrorKind::Limit));
    }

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
