use crate::{
    error::{Error, ErrorKind, Result},
    library::{CallLimits, data_depth_error},
    value::{Arg, Callable, Value, ValueMap},
};
use serde_json::Value as Json;
use std::{borrow::Cow, cmp::Ordering, rc::Rc};

pub(super) type Row<'a> = (Value<'a>, Value<'a>);

pub(super) fn error(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Render, message, None)
}

pub(super) fn normalized<'a>(value: &Value<'a>) -> Value<'a> {
    value.scalar()
}

pub(super) fn is_null(value: &Value<'_>) -> bool {
    value.is_null()
}

pub(super) fn is_map(value: &Value<'_>) -> bool {
    matches!(value, Value::Map(_) | Value::Json(Json::Object(_)))
        || matches!(value, Value::Object(object) if object.is_native_map())
}

pub(crate) fn is_list(value: &Value<'_>) -> bool {
    matches!(value, Value::List(_) | Value::Json(Json::Array(_)))
        || matches!(value, Value::Object(object) if object.native_seq_len().is_some())
}

pub(crate) fn is_collection(value: &Value<'_>) -> bool {
    is_list(value) || is_map(value)
}

pub(crate) fn size(value: &Value<'_>) -> usize {
    match value {
        Value::List(items) => items.len(),
        Value::Map(items) => items.len(),
        Value::Json(Json::Array(items)) => items.len(),
        Value::Json(Json::Object(items)) => items.len(),
        Value::Object(object) => object
            .native_seq_len()
            .or_else(|| object.native_map_len())
            .unwrap_or(0),
        _ => 0,
    }
}

pub(super) fn endpoint<'a>(
    value: &Value<'a>,
    last: bool,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    fn end<T>(mut iter: impl DoubleEndedIterator<Item = T>, last: bool) -> Option<T> {
        if last { iter.next_back() } else { iter.next() }
    }
    let owned = match value {
        Value::List(items) => end(items.iter(), last),
        Value::Map(items) => end(items.values(), last),
        Value::Json(Json::Array(items)) => {
            return Ok(end(items.iter(), last).map(|value| Value::Json(value).scalar()));
        }
        Value::Json(Json::Object(items)) => {
            return Ok(end(items.values(), last).map(|value| Value::Json(value).scalar()));
        }
        Value::Object(object) if let Some(len) = object.native_seq_len() => {
            if len == 0 {
                return Ok(None);
            }
            let index = if last { len - 1 } else { 0 };
            let Some(item) = object.native_seq_get(index) else {
                return Ok(None);
            };
            limits.charge_copy(&item)?;
            return Ok(Some(item.into_scalar()));
        }
        Value::Object(object) if object.is_native_map() => {
            if let Some(item) = object.native_map_endpoint(last) {
                limits.charge_copy(&item)?;
                return Ok(Some(item.into_scalar()));
            }
            if let Some(budget) = limits.work {
                value.charge_entries_work(budget)?;
            }
            let entries = object.entries(limits.expansion)?;
            let Some((_, item)) = (if last {
                entries.into_iter().next_back()
            } else {
                entries.into_iter().next()
            }) else {
                return Ok(None);
            };
            limits.charge_copy(&item)?;
            return Ok(Some(item.into_scalar()));
        }
        _ => None,
    };
    owned
        .map(|value| {
            limits.charge_copy(value)?;
            Ok(if matches!(value, Value::Json(_)) {
                value.scalar()
            } else {
                value.clone()
            })
        })
        .transpose()
}

pub(super) fn index<'a>(n: usize) -> Value<'a> {
    Value::Int(n as i64)
}

pub(super) fn rows<'a>(value: &Value<'a>, limits: CallLimits<'_>) -> Result<Vec<Row<'a>>> {
    if !is_collection(value) {
        return Err(error("expected a list or map"));
    }
    if let Some(budget) = limits.work {
        value.charge_entries_work(budget)?;
    }
    let mut entries = value.entries(usize::MAX)?;
    for (_, value) in &mut entries {
        if matches!(value, Value::Json(_)) {
            *value = value.scalar();
        }
    }
    Ok(entries)
}

pub(super) fn values<'a>(value: &Value<'a>, limits: CallLimits<'_>) -> Result<Vec<Value<'a>>> {
    Ok(rows(value, limits)?.into_iter().map(|(_, v)| v).collect())
}

pub(super) fn collection<'a>(keyed: bool, rows: impl IntoIterator<Item = Row<'a>>) -> Value<'a> {
    if keyed {
        Value::Map(
            rows.into_iter()
                .map(|(k, v)| {
                    // Row keys originate from a collection or were validated before insertion.
                    let k = match k {
                        Value::Str(k) => k.into_owned(),
                        Value::Int(k) => k.to_string(),
                        _ => unreachable!("collection row keys are strings or integers"),
                    };
                    (k, v)
                })
                .collect(),
        )
    } else {
        Value::List(rows.into_iter().map(|(_, value)| value).collect())
    }
}

#[inline]
pub(super) fn json_scalar<'a>(value: &'a Json) -> Value<'a> {
    match value {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => n.as_i64().map_or_else(
            || Value::Float(n.as_f64().unwrap_or(f64::INFINITY)),
            Value::Int,
        ),
        Json::String(s) => Value::Str(Cow::Borrowed(s.as_str())),
        other => Value::Json(other),
    }
}

#[inline]
pub(super) fn clone_list_item<'a>(item: &Value<'a>) -> Value<'a> {
    match item {
        Value::Json(json) => json_scalar(json),
        other => other.clone(),
    }
}

pub(super) fn key_cow<'v>(value: &'v Value<'_>) -> Result<Cow<'v, str>> {
    match value {
        Value::Str(s) => Ok(Cow::Borrowed(s.as_ref())),
        Value::Json(Json::String(s)) => Ok(Cow::Borrowed(s.as_str())),
        Value::Int(n) => Ok(Cow::Owned(n.to_string())),
        Value::Json(Json::Number(n)) if n.is_i64() => {
            Ok(Cow::Owned(n.as_i64().unwrap_or_default().to_string()))
        }
        Value::Object(_) => match normalized(value) {
            Value::Str(s) => Ok(Cow::Owned(s.into_owned())),
            Value::Int(n) => Ok(Cow::Owned(n.to_string())),
            _ => Err(error("collection keys must be strings or integers")),
        },
        _ => Err(error("collection keys must be strings or integers")),
    }
}

pub(crate) fn key(value: &Value<'_>) -> Result<String> {
    key_cow(value).map(Cow::into_owned)
}

pub(super) fn keys(value: &Value<'_>, limits: CallLimits<'_>) -> Result<Vec<String>> {
    if is_collection(value) {
        values(value, limits)?.iter().map(key).collect()
    } else {
        Ok(vec![key(value)?])
    }
}

#[inline]
pub(super) fn integer(value: &Value<'_>) -> Result<i64> {
    match value {
        Value::Int(n) => Ok(*n),
        Value::Json(Json::Number(n)) if n.is_i64() => Ok(n.as_i64().unwrap_or_default()),
        Value::Object(_) => match normalized(value) {
            Value::Int(n) => Ok(n),
            _ => Err(error("expected an integer")),
        },
        _ => Err(error("expected an integer")),
    }
}

pub(super) fn string<'a>(value: &Value<'a>) -> Result<std::borrow::Cow<'a, str>> {
    match value {
        Value::Str(s) => Ok(s.clone()),
        Value::Json(Json::String(s)) => Ok(Cow::Borrowed(s.as_str())),
        Value::Object(_) => match normalized(value) {
            Value::Str(s) => Ok(s),
            _ => Err(error("expected a string")),
        },
        _ => Err(error("expected a string")),
    }
}

#[inline]
pub(crate) fn boolean(value: &Value<'_>) -> Result<bool> {
    match value {
        Value::Bool(b) | Value::Json(Json::Bool(b)) => Ok(*b),
        Value::Object(_) => match normalized(value) {
            Value::Bool(b) => Ok(b),
            _ => Err(error("collection predicates must return a bool")),
        },
        _ => Err(error("collection predicates must return a bool")),
    }
}

pub(super) fn signed_offset(len: usize, offset: i64) -> usize {
    if offset < 0 {
        len.saturating_sub(magnitude(offset))
    } else {
        len.min(magnitude(offset))
    }
}

pub(super) fn magnitude(n: i64) -> usize {
    usize::try_from(n.unsigned_abs()).unwrap_or(usize::MAX)
}

fn key_ref<'v, 'a>(value: &'v Value<'a>, key: &str) -> Option<Cow<'v, Value<'a>>> {
    if is_list(value) {
        let index = key.parse::<usize>().ok().filter(|n| n.to_string() == key)?;
        list_item(value, index)
    } else if is_map(value) {
        map_item(value, key)
    } else {
        value.field(key).map(Cow::Owned)
    }
}

pub(super) fn get_key<'a>(
    value: &Value<'a>,
    key: &str,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    limits.charge_work(1 + key.len())?;
    #[cfg(feature = "format")]
    if let Some(handle) = value.php_collection() {
        return handle.get_key(key, limits);
    }
    let owned_list = matches!(value, Value::List(_));
    key_ref(value, key)
        .map(|value| {
            limits.charge_copy(&value)?;
            Ok(if owned_list {
                value.into_owned()
            } else {
                value.scalar()
            })
        })
        .transpose()
}

pub(super) enum CompiledPath<'p> {
    SimpleField(&'p str),
    Segments(Vec<&'p str>),
}

impl<'p> CompiledPath<'p> {
    pub(super) fn compile(path: &'p str) -> Self {
        if !path.contains('.')
            && !matches!(
                path,
                "*" | "{first}" | "{last}" | "\\*" | "\\{first}" | "\\{last}"
            )
        {
            Self::SimpleField(path)
        } else {
            Self::Segments(path.split('.').collect())
        }
    }

    #[inline]
    pub(super) fn get<'a>(
        &self,
        value: &Value<'a>,
        depth: usize,
        limits: CallLimits<'_>,
    ) -> Result<Option<Value<'a>>> {
        match self {
            Self::SimpleField(field) if !limits.has_work_limit() => {
                get_simple_field(value, field, limits)
            }
            Self::SimpleField(field) => {
                limits.charge_work(field.len())?;
                data_get_path(value, &[*field], depth, limits, false)
            }
            Self::Segments(segments) => {
                if limits.has_work_limit() {
                    let path_len = segments
                        .iter()
                        .fold(segments.len().saturating_sub(1), |acc, seg| {
                            acc.saturating_add(seg.len())
                        });
                    limits.charge_work(path_len)?;
                }
                data_get_path(value, segments, depth, limits, false)
            }
        }
    }
}

#[inline]
pub(super) fn get_simple_field<'a>(
    value: &Value<'a>,
    field: &str,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    let tracked = limits.has_work_limit();
    match value {
        Value::Json(Json::Object(fields)) => {
            if tracked {
                limits.charge_work(1 + field.len().saturating_mul(2))?;
            }
            Ok(fields.get(field).map(json_scalar))
        }
        Value::Map(fields) => {
            if tracked {
                limits.charge_work(1 + field.len().saturating_mul(2))?;
            }
            let Some(found) = fields.get(field) else {
                return Ok(None);
            };
            limits.charge_copy(unwrapped(found))?;
            Ok(Some(found.scalar()))
        }
        Value::Object(object) if object.is_native_map() => {
            if tracked {
                limits.charge_work(1 + field.len().saturating_mul(2))?;
            }
            let Some(found) = object.field(field) else {
                return Ok(None);
            };
            limits.charge_copy(&found)?;
            Ok(Some(found.into_scalar()))
        }
        _ => {
            if tracked {
                limits.charge_work(field.len())?;
            }
            Ok(get_key(value, field, limits)?.map(|v| v.scalar()))
        }
    }
}

/// Laravel's data_get descends each path segment and does not prefer a literal dotted key.
pub(crate) fn data_get<'a>(
    value: &Value<'a>,
    path: &str,
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    CompiledPath::compile(path).get(value, depth, limits)
}

#[cfg(feature = "format")]
pub(crate) fn data_get_segments<'a>(
    value: &Value<'a>,
    path: &[&str],
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    data_get_path(value, path, depth, limits, true)
}

fn data_get_path<'a>(
    value: &Value<'a>,
    path: &[&str],
    depth: usize,
    limits: CallLimits<'_>,
    strict_endpoints: bool,
) -> Result<Option<Value<'a>>> {
    fn descend<'a>(
        value: &Value<'a>,
        path: &[&str],
        depth: usize,
        limits: CallLimits<'_>,
        strict_endpoints: bool,
    ) -> Result<Option<Value<'a>>> {
        let mut current = Cow::Borrowed(value);
        for (i, segment) in path.iter().enumerate() {
            let is_php_collection = |v: &Value<'a>| -> bool {
                #[cfg(feature = "format")]
                {
                    v.php_collection().is_some()
                }
                #[cfg(not(feature = "format"))]
                {
                    let _ = v;
                    false
                }
            };
            let next = match *segment {
                "*" if is_collection(&current) || is_php_collection(&current) => {
                    let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
                    let rest = &path[i + 1..];
                    let flatten = rest.contains(&"*");
                    let mut found = Vec::new();
                    let children = if is_php_collection(&current) {
                        if let Some(budget) = limits.work {
                            current.charge_entries_work(budget)?;
                        }
                        current
                            .entries(limits.expansion)?
                            .into_iter()
                            .map(|(_, v)| v)
                            .collect()
                    } else {
                        values(&current, limits)?
                    };
                    for child in children {
                        let hit = descend(&child, rest, depth, limits, strict_endpoints)?
                            .unwrap_or(Value::Null);
                        if !flatten {
                            if found.len() >= limits.expansion {
                                return Err(crate::value::expansion_error());
                            }
                            found.push(hit);
                        } else if is_collection(&hit) {
                            let items = values(&hit, limits)?;
                            if found.len().saturating_add(items.len()) > limits.expansion {
                                return Err(crate::value::expansion_error());
                            }
                            found.extend(items);
                        } else if is_php_collection(&hit) {
                            if let Some(budget) = limits.work {
                                hit.charge_entries_work(budget)?;
                            }
                            let entries = hit.entries(limits.expansion)?;
                            if found.len().saturating_add(entries.len()) > limits.expansion {
                                return Err(crate::value::expansion_error());
                            }
                            found.extend(entries.into_iter().map(|(_, v)| v));
                        }
                    }
                    return Ok(Some(Value::List(found)));
                }
                "*" => return Ok(None),
                "{first}" | "{last}"
                    if strict_endpoints
                        && !is_collection(&current)
                        && !is_php_collection(&current) =>
                {
                    // Laravel's Arr::from rejects a scalar when resolving
                    // these selectors, even when a default was supplied.
                    return Err(error("data_get endpoint selectors require an array"));
                }
                #[cfg(feature = "format")]
                "{first}" | "{last}" if current.php_collection().is_some() => {
                    let Some(handle) = current.php_collection() else {
                        unreachable!()
                    };
                    handle.endpoint(*segment == "{last}", limits)?
                }
                "{first}" | "{last}" => endpoint(&current, *segment == "{last}", limits)?,
                "\\*" | "\\{first}" | "\\{last}" => get_key(&current, &segment[1..], limits)?,
                segment => get_key(&current, segment, limits)?,
            };
            let Some(next) = next else {
                return Ok(None);
            };
            current = Cow::Owned(next);
        }
        limits.charge_copy(&current)?;
        Ok(Some(current.scalar()))
    }
    descend(value, path, depth, limits, strict_endpoints)
}

pub(super) fn get_path<'a>(
    value: &Value<'a>,
    path: &str,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    if let Some(value) = get_key(value, path, limits)? {
        return Ok(Some(value));
    }
    let Some((first, rest)) = path.split_once('.') else {
        return Ok(None);
    };
    let Some(mut current) = get_key(value, first, limits)? else {
        return Ok(None);
    };
    for segment in rest.split('.') {
        let Some(next) = get_key(&current, segment, limits)? else {
            return Ok(None);
        };
        current = next;
    }
    Ok(Some(current))
}

fn list_item<'v, 'a>(value: &'v Value<'a>, index: usize) -> Option<Cow<'v, Value<'a>>> {
    match value {
        Value::List(items) => items.get(index).map(Cow::Borrowed),
        Value::Json(Json::Array(items)) => {
            items.get(index).map(|item| Cow::Owned(Value::Json(item)))
        }
        Value::Object(object) => object.native_seq_get(index).map(Cow::Owned),
        _ => None,
    }
}

fn map_item<'v, 'a>(value: &'v Value<'a>, key: &str) -> Option<Cow<'v, Value<'a>>> {
    match value {
        Value::Map(fields) => fields.get(key).map(Cow::Borrowed),
        Value::Json(Json::Object(fields)) => {
            fields.get(key).map(|item| Cow::Owned(Value::Json(item)))
        }
        Value::Object(object) if object.is_native_map() => object.field(key).map(Cow::Owned),
        _ => None,
    }
}

pub(crate) fn equal_collection<'a, 'b>(
    a: &Value<'a>,
    b: &Value<'b>,
    limits: CallLimits<'_>,
    mut compare: impl FnMut(&Value<'a>, &Value<'b>) -> Result<bool>,
) -> Result<bool> {
    if size(a) != size(b) {
        return Ok(false);
    }
    if is_list(a) && is_list(b) {
        for index in 0..size(a) {
            let (Some(a), Some(b)) = (list_item(a, index), list_item(b, index)) else {
                return Ok(false);
            };
            if !compare(&a, &b)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }

    let mut field = |key: &str, value: &Value<'a>| {
        // Lookup hashes or compares the key. It does not copy the mapped value.
        limits.charge_work(1 + key.len())?;
        map_item(b, key).map_or(Ok(false), |other| compare(value, &other))
    };
    match a {
        Value::Map(fields) if is_map(b) => {
            for (key, value) in fields {
                if !field(key, value)? {
                    return Ok(false);
                }
            }
        }
        Value::Json(Json::Object(fields)) if is_map(b) => {
            for (key, value) in fields {
                if !field(key, &Value::Json(value))? {
                    return Ok(false);
                }
            }
        }
        Value::Object(object) if object.is_native_map() && is_map(b) => {
            if let Some(budget) = limits.work {
                a.charge_entries_work(budget)?;
            }
            for (key, value) in object.entries(limits.expansion)? {
                let Some(key) = key.as_str() else {
                    return Ok(false);
                };
                if !field(key, &value)? {
                    return Ok(false);
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn equal<'a>(
    a: &Value<'a>,
    b: &Value<'a>,
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<bool> {
    limits.charge_work(1)?;
    if is_map(a) && is_map(b) || is_list(a) && is_list(b) {
        if size(a) != size(b) {
            return Ok(false);
        }
        let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
        return equal_collection(a, b, limits, |a, b| equal(a, b, depth, limits));
    }
    if is_collection(a) || is_collection(b) {
        return Ok(false);
    }
    if let (Some(a), Some(b)) = (a.as_str(), b.as_str()) {
        return limits.equal_text(a, b);
    }
    if let (Some(a), Some(b)) = (a.html_str(), b.html_str()) {
        return limits.equal_text(a, b);
    }
    limits.charge_copy(a)?;
    limits.charge_copy(b)?;
    Ok(match (normalized(a), normalized(b)) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Int(a), Value::Int(b)) => a == b,
        (Value::Float(a), Value::Float(b)) => a == b,
        (Value::Str(a), Value::Str(b)) | (Value::Html(a), Value::Html(b)) => {
            limits.equal_text(&a, &b)?
        }
        (Value::Object(a), Value::Object(b)) => Rc::ptr_eq(&a, &b),
        _ => false,
    })
}

pub(super) fn any_match<T>(
    items: impl IntoIterator<Item = T>,
    mut test: impl FnMut(T) -> Result<bool>,
) -> Result<bool> {
    for item in items {
        if test(item)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn unwrapped<'v, 'a>(mut value: &'v Value<'a>) -> &'v Value<'a> {
    while let Value::Object(object) = value {
        let Some(inner) = object.underlying() else {
            break;
        };
        value = inner;
    }
    value
}

pub(super) fn compare(
    a: &Value<'_>,
    b: &Value<'_>,
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<Ordering> {
    limits.charge_work(1)?;
    let (a, b) = (unwrapped(a), unwrapped(b));
    if is_list(a) && is_list(b) {
        let depth = depth.checked_sub(1).ok_or_else(data_depth_error)?;
        for index in 0..size(a).min(size(b)) {
            let (Some(a), Some(b)) = (list_item(a, index), list_item(b, index)) else {
                break;
            };
            let order = compare(&a, &b, depth, limits)?;
            if order != Ordering::Equal {
                return Ok(order);
            }
        }
        return Ok(size(a).cmp(&size(b)));
    }
    let incompatible = || error("collection ordering requires values of the same ordered type");
    if is_collection(a) || is_collection(b) {
        return Err(incompatible());
    }
    if let (Some(a), Some(b)) = (a.as_str(), b.as_str()) {
        return crate::library::text_work::compare(a.as_bytes(), b.as_bytes(), limits);
    }
    limits.charge_copy(a)?;
    limits.charge_copy(b)?;
    match (normalized(a), normalized(b)) {
        (Value::Null, Value::Null) => Ok(Ordering::Equal),
        (Value::Int(a), Value::Int(b)) => Ok(a.cmp(&b)),
        (Value::Float(a), Value::Float(b)) => {
            a.partial_cmp(&b).ok_or_else(|| error("cannot order NaN"))
        }
        (Value::Bool(a), Value::Bool(b)) => Ok(a.cmp(&b)),
        (Value::Str(a), Value::Str(b)) | (Value::Html(a), Value::Html(b)) => {
            crate::library::text_work::compare(a.as_bytes(), b.as_bytes(), limits)
        }
        _ => Err(incompatible()),
    }
}

pub(super) struct Args<'a, 'c, 'b>(pub(super) Vec<Arg<'a, 'c>>, pub(super) CallLimits<'b>);

impl<'a, 'c> Args<'a, 'c, '_> {
    pub(super) fn count(&self, name: &str, min: usize, max: usize) -> Result<()> {
        if (min..=max).contains(&self.0.len()) {
            Ok(())
        } else {
            Err(error(format!(
                "{name} expects {min}..={max} arguments, got {}",
                self.0.len()
            )))
        }
    }

    pub(super) fn value(&self, i: usize) -> Result<Value<'a>> {
        match self.0.get(i) {
            Some(Arg::Value(v)) => {
                self.1.charge_copy(v)?;
                Ok(normalized(v))
            }
            Some(Arg::Closure(_)) => Err(error("expected a value, received a closure")),
            None => Ok(Value::Null),
        }
    }

    pub(super) fn int(&self, i: usize, default: i64) -> Result<i64> {
        let value = self.value(i)?;
        if is_null(&value) {
            Ok(default)
        } else {
            integer(&value)
        }
    }

    pub(super) fn bool(&self, i: usize, default: bool) -> Result<bool> {
        let value = self.value(i)?;
        if is_null(&value) {
            Ok(default)
        } else {
            boolean(&value)
        }
    }

    pub(super) fn closure(&mut self, i: usize) -> Result<&mut dyn Callable<'a>> {
        match self.0.get_mut(i) {
            Some(Arg::Closure(call)) => Ok(&mut **call),
            _ => Err(error("expected a closure argument")),
        }
    }

    pub(super) fn has_closure(&self, i: usize) -> bool {
        matches!(self.0.get(i), Some(Arg::Closure(_)))
    }

    pub(super) fn call(&mut self, i: usize, args: &[Value<'a>]) -> Result<Value<'a>> {
        self.closure(i)?.call(args)
    }

    pub(super) fn call_pair(
        &mut self,
        i: usize,
        a: &Value<'a>,
        b: &Value<'a>,
    ) -> Result<Value<'a>> {
        self.1.charge_copy(a)?;
        self.1.charge_copy(b)?;
        self.call(i, &[a.clone(), b.clone()])
    }

    pub(super) fn default(&mut self, i: usize) -> Result<Value<'a>> {
        if self.has_closure(i) {
            self.call(i, &[])
        } else {
            self.value(i)
        }
    }

    pub(super) fn is_list_arg(&self, i: usize) -> Result<bool> {
        if self.1.has_work_limit() {
            Ok(is_list(&self.value(i)?))
        } else {
            Ok(matches!(self.0.get(i), Some(Arg::Value(v)) if is_list(unwrapped(v))))
        }
    }

    pub(super) fn selector_key(&self, i: usize) -> Result<Option<Cow<'_, str>>> {
        match self.0.get(i) {
            None => Ok(None),
            Some(Arg::Value(v)) => {
                if is_null(v) {
                    return Ok(None);
                }
                self.1.charge_copy(v)?;
                key_cow(v).map(Some)
            }
            Some(Arg::Closure(_)) => Err(error("expected a value, received a closure")),
        }
    }

    pub(super) fn selector(&mut self, i: usize, (k, v): &Row<'a>) -> Result<Value<'a>> {
        if self.has_closure(i) {
            return self.call_pair(i, v, k);
        }
        let selector = self.value(i)?;
        if is_null(&selector) {
            self.1.charge_copy(v)?;
            Ok(normalized(v))
        } else {
            Ok(data_get(v, &key(&selector)?, self.1.data_depth(), self.1)?.unwrap_or(Value::Null))
        }
    }
}

pub(super) fn json(value: &Value<'_>, depth: usize, limits: CallLimits<'_>) -> Result<Json> {
    limits.charge_work(1)?;
    if let Some(text) = value.as_str() {
        limits.charge_work(text.len())?;
    } else if let Some(text) = value.html_str() {
        limits.charge_work(text.len())?;
    }
    let child_depth = || depth.checked_sub(1).ok_or_else(data_depth_error);
    match value {
        Value::Json(Json::Array(values)) => {
            let depth = child_depth()?;
            Ok(Json::Array(
                values
                    .iter()
                    .map(|value| json(&Value::Json(value), depth, limits))
                    .collect::<Result<_>>()?,
            ))
        }
        Value::Json(Json::Object(values)) => {
            let depth = child_depth()?;
            Ok(Json::Object(
                values
                    .iter()
                    .map(|(key, value)| {
                        limits.charge_work(key.len())?;
                        Ok((key.clone(), json(&Value::Json(value), depth, limits)?))
                    })
                    .collect::<Result<_>>()?,
            ))
        }
        Value::Json(v) => Ok((*v).clone()),
        Value::Null => Ok(Json::Null),
        Value::Bool(v) => Ok(Json::Bool(*v)),
        Value::Int(v) => Ok(Json::from(*v)),
        Value::Float(v) => serde_json::Number::from_f64(*v)
            .map(Json::Number)
            .ok_or_else(|| error("cannot encode non-finite float")),
        Value::Str(v) | Value::Html(v) => Ok(Json::String(v.to_string())),
        Value::List(v) => {
            let depth = child_depth()?;
            Ok(Json::Array(
                v.iter()
                    .map(|v| json(v, depth, limits))
                    .collect::<Result<_>>()?,
            ))
        }
        Value::Map(v) => {
            let depth = child_depth()?;
            Ok(Json::Object(
                v.iter()
                    .map(|(k, v)| {
                        limits.charge_work(k.len())?;
                        Ok((k.clone(), json(v, depth, limits)?))
                    })
                    .collect::<Result<_>>()?,
            ))
        }
        Value::Object(object) => {
            if let Some(text) = value.html_str() {
                return Ok(Json::String(text.to_owned()));
            }
            if object.native_seq_len().is_some() {
                let depth = child_depth()?;
                if let Some(budget) = limits.work {
                    value.charge_entries_work(budget)?;
                }
                let entries = object.entries(limits.expansion)?;
                return Ok(Json::Array(
                    entries
                        .iter()
                        .map(|(_, item)| json(item, depth, limits))
                        .collect::<Result<_>>()?,
                ));
            }
            if object.is_native_map() {
                let depth = child_depth()?;
                if let Some(budget) = limits.work {
                    value.charge_entries_work(budget)?;
                }
                let entries = object.entries(limits.expansion)?;
                return Ok(Json::Object(
                    entries
                        .iter()
                        .map(|(k, v)| {
                            let k = key(k)?;
                            limits.charge_work(k.len())?;
                            Ok((k, json(v, depth, limits)?))
                        })
                        .collect::<Result<_>>()?,
                ));
            }
            Err(error("cannot serialize a render object as collection data"))
        }
    }
}

pub(super) fn from_json<'a>(value: Json) -> Value<'a> {
    match value {
        Json::Null => Value::Null,
        Json::Bool(v) => Value::Bool(v),
        Json::Number(v) => v
            .as_i64()
            .map(Value::Int)
            .unwrap_or_else(|| Value::Float(v.as_f64().unwrap_or_default())),
        Json::String(v) => Value::string(v),
        Json::Array(v) => Value::List(v.into_iter().map(from_json).collect()),
        Json::Object(v) => Value::Map(v.into_iter().map(|(k, v)| (k, from_json(v))).collect()),
    }
}

pub(super) fn map<'a>() -> ValueMap<'a> {
    ValueMap::new()
}
