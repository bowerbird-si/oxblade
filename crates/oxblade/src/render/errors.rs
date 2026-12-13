use std::{borrow::Cow, rc::Rc};

use crate::{
    error::Result,
    library::{CallLimits, fault, string},
    value::{Arg, Object, Value, ValueMap, expansion_error},
};

const MAX_ENTRIES: usize = 100_000;

#[derive(Debug)]
struct Errors<'a> {
    bags: Rc<ValueMap<'a>>,
    current: String,
}

pub(crate) fn error_bag<'a>(bags: Rc<ValueMap<'a>>, name: &str) -> Value<'a> {
    Value::object(Errors {
        bags,
        current: name.to_owned(),
    })
}

fn field<'s, 'a>(bag: &'s Value<'a>, name: &str) -> Option<Cow<'s, Value<'a>>> {
    match bag {
        Value::Map(fields) => fields.get(name).map(Cow::Borrowed),
        _ => bag.field(name).map(Cow::Owned),
    }
}

// Built-in containers expose their entries without cloning owned messages or
// materializing borrowed ones. Keep custom objects on their existing protocol.
fn visit<'a>(value: &Value<'a>, mut visit: impl FnMut(&Value<'a>) -> Result<()>) -> Result<()> {
    match value {
        Value::List(items) => {
            bounded(items.len())?;
            items.iter().try_for_each(visit)
        }
        Value::Map(items) => {
            bounded(items.len())?;
            items.values().try_for_each(visit)
        }
        Value::Json(serde_json::Value::Array(items)) => {
            bounded(items.len())?;
            items.iter().try_for_each(|item| visit(&Value::Json(item)))
        }
        Value::Json(serde_json::Value::Object(items)) => {
            bounded(items.len())?;
            items
                .values()
                .try_for_each(|item| visit(&Value::Json(item)))
        }
        value => value
            .entries(MAX_ENTRIES)?
            .iter()
            .try_for_each(|(_, item)| visit(item)),
    }
}

fn find_entry<'a, T>(
    bag: &Value<'a>,
    limits: CallLimits<'_>,
    mut check: impl FnMut(&str, &Value<'a>) -> Result<Option<T>>,
) -> Result<Option<T>> {
    match bag {
        Value::Map(items) => {
            bounded(items.len())?;
            for (key, value) in items {
                if let Some(found) = check(key, value)? {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        }
        Value::Json(serde_json::Value::Object(items)) => {
            bounded(items.len())?;
            for (key, value) in items {
                let value = Value::Json(value);
                if let Some(found) = check(key, &value)? {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        }
        Value::List(items) => {
            bounded(items.len())?;
            for (index, value) in items.iter().enumerate() {
                let key = index.to_string();
                if let Some(found) = check(&key, value)? {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        }
        Value::Json(serde_json::Value::Array(items)) => {
            bounded(items.len())?;
            for (index, value) in items.iter().enumerate() {
                let key = index.to_string();
                let value = Value::Json(value);
                if let Some(found) = check(&key, &value)? {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        }
        value => {
            if let Some(budget) = limits.work {
                value.charge_entries_work(budget)?;
            }
            for (key, item) in value.entries(MAX_ENTRIES)? {
                let key_text = match key.scalar() {
                    Value::Str(text) => text,
                    Value::Int(number) => Cow::Owned(number.to_string()),
                    _ => {
                        limits.charge_work(1)?;
                        continue;
                    }
                };
                if let Some(found) = check(&key_text, &item)? {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        }
    }
}

fn bounded(len: usize) -> Result<()> {
    if len > MAX_ENTRIES {
        return Err(expansion_error());
    }
    Ok(())
}

fn count(value: &Value<'_>) -> Result<usize> {
    let len = match value {
        Value::List(items) => items.len(),
        Value::Map(items) => items.len(),
        Value::Json(serde_json::Value::Array(items)) => items.len(),
        Value::Json(serde_json::Value::Object(items)) => items.len(),
        value => return Ok(value.entries(MAX_ENTRIES)?.len()),
    };
    bounded(len)?;
    Ok(len)
}

fn is_empty_message(value: &Value<'_>) -> bool {
    let mut current = value;
    for _ in 0..64 {
        match current {
            Value::Str(text) | Value::Html(text) => return text.is_empty(),
            Value::Json(serde_json::Value::String(text)) => return text.is_empty(),
            Value::Object(object) => {
                if let Some(inner) = object.underlying() {
                    current = inner;
                } else {
                    return object.display_text().is_some_and(str::is_empty);
                }
            }
            _ => return false,
        }
    }
    false
}

// Inspects the first message without cloning it: `None` means the field has no
// messages, `Some(false)` means its first message is `""`, and `Some(true)`
// means its first message is non-empty.
fn first_status(value: &Value<'_>, limits: CallLimits<'_>) -> Result<Option<bool>> {
    Ok(match value {
        Value::List(items) => {
            bounded(items.len())?;
            items.first().map(|item| !is_empty_message(item))
        }
        Value::Map(items) => {
            bounded(items.len())?;
            items.values().next().map(|item| !is_empty_message(item))
        }
        Value::Json(serde_json::Value::Array(items)) => {
            bounded(items.len())?;
            items
                .first()
                .map(|item| !is_empty_message(&Value::Json(item)))
        }
        Value::Json(serde_json::Value::Object(items)) => {
            bounded(items.len())?;
            items
                .values()
                .next()
                .map(|item| !is_empty_message(&Value::Json(item)))
        }
        Value::Object(object) if let Some(len) = object.native_seq_len() => {
            bounded(len)?;
            if len == 0 {
                None
            } else if let Some(item) = object.native_seq_get(0) {
                item.check_rejected_owned()?;
                Some(!is_empty_message(&item))
            } else {
                None
            }
        }
        value => {
            if let Some(budget) = limits.work {
                value.charge_entries_work(budget)?;
            }
            value
                .entries(MAX_ENTRIES)?
                .into_iter()
                .next()
                .map(|(_, item)| !is_empty_message(&item))
        }
    })
}

fn first<'a>(value: &Value<'a>, limits: CallLimits<'_>) -> Result<Option<Value<'a>>> {
    let item = match value {
        Value::List(items) => {
            bounded(items.len())?;
            items.first()
        }
        Value::Map(items) => {
            bounded(items.len())?;
            items.values().next()
        }
        Value::Json(serde_json::Value::Array(items)) => {
            bounded(items.len())?;
            return Ok(items.first().map(Value::Json));
        }
        Value::Json(serde_json::Value::Object(items)) => {
            bounded(items.len())?;
            return Ok(items.values().next().map(Value::Json));
        }
        value => {
            return Ok(value
                .entries(MAX_ENTRIES)?
                .into_iter()
                .next()
                .map(|(_, item)| item));
        }
    };
    if let Some(item) = item {
        limits.charge_copy(item)?;
    }
    Ok(item.cloned())
}

// Case-sensitive `Str::is` wildcard matching (`*` matches any zero or more bytes,
// including newlines) in O(|pattern| + |value|) time without backtracking.
fn wildcard_match(pattern: &str, value: &str) -> bool {
    if pattern == "*" || pattern == value {
        return true;
    }
    let Some((prefix, rest)) = pattern.split_once('*') else {
        return false;
    };
    let Some(rest_value) = value.strip_prefix(prefix) else {
        return false;
    };
    let (middle, suffix) = match rest.rsplit_once('*') {
        Some((middle, suffix)) => (Some(middle), suffix),
        None => (None, rest),
    };
    let Some(mut remaining) = rest_value.strip_suffix(suffix) else {
        return false;
    };
    if let Some(middle) = middle {
        for part in middle.split('*') {
            if part.is_empty() {
                continue;
            }
            let Some((_, tail)) = remaining.split_once(part) else {
                return false;
            };
            remaining = tail;
        }
    }
    true
}

fn bag_any(bag: Option<&Value<'_>>, limits: CallLimits<'_>) -> Result<bool> {
    let mut any = false;
    if let Some(bag) = bag {
        visit(bag, |field| {
            limits.charge_work(1)?;
            // Check even later fields for legacy type and limit errors,
            // but never iterate their individual messages.
            any |= count(field)? != 0;
            Ok(())
        })?;
    }
    Ok(any)
}

fn has_key(bag: &Value<'_>, key: Option<&str>, limits: CallLimits<'_>) -> Result<bool> {
    let Some(name) = key else {
        return Ok(find_entry(bag, limits, |_, field_value| {
            limits.charge_work(1)?;
            first_status(field_value, limits)
        })?
        .unwrap_or(false));
    };
    if let Some(field) = field(bag, name) {
        return Ok(first_status(&field, limits)?.unwrap_or(false));
    }
    if !name.contains('*') {
        return Ok(false);
    }
    Ok(find_entry(bag, limits, |field_key, field_value| {
        limits.charge_work(
            1usize
                .saturating_add(name.len())
                .saturating_add(field_key.len()),
        )?;
        if wildcard_match(name, field_key) {
            first_status(field_value, limits)
        } else {
            Ok(None)
        }
    })?
    .unwrap_or(false))
}

fn first_for_key<'a>(
    bag: &Value<'a>,
    key: Option<&str>,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    let Some(name) = key else {
        return find_entry(bag, limits, |_, field_value| {
            limits.charge_work(1)?;
            first(field_value, limits)
        });
    };
    if let Some(field) = field(bag, name) {
        return first(&field, limits);
    }
    if !name.contains('*') {
        return Ok(None);
    }
    find_entry(bag, limits, |field_key, field_value| {
        limits.charge_work(
            1usize
                .saturating_add(name.len())
                .saturating_add(field_key.len()),
        )?;
        if wildcard_match(name, field_key) {
            first(field_value, limits)
        } else {
            Ok(None)
        }
    })
}

fn unwrap_underlying<'s, 'a>(value: &'s Value<'a>) -> &'s Value<'a> {
    let mut current = value;
    for _ in 0..64 {
        if let Value::Object(object) = current
            && let Some(inner) = object.underlying()
        {
            current = inner;
        } else {
            break;
        }
    }
    current
}

fn is_key_list(value: &Value<'_>) -> bool {
    match unwrap_underlying(value) {
        Value::List(_) | Value::Json(serde_json::Value::Array(_)) => true,
        Value::Object(object) => object.native_seq_len().is_some(),
        _ => false,
    }
}

fn collect_list_keys<'s, 'a>(
    list: &'s Value<'a>,
    limits: CallLimits<'_>,
) -> Result<Vec<Option<Cow<'s, str>>>> {
    let mut keys = Vec::new();
    match unwrap_underlying(list) {
        Value::List(items) => {
            bounded(items.len())?;
            for item in items {
                limits.charge_work(1)?;
                if item.is_null() {
                    keys.push(None);
                } else {
                    let text = string(item)?;
                    limits.charge_work(text.len())?;
                    keys.push(Some(Cow::Borrowed(text)));
                }
            }
        }
        Value::Json(serde_json::Value::Array(items)) => {
            bounded(items.len())?;
            for item in items {
                limits.charge_work(1)?;
                if item.is_null() {
                    keys.push(None);
                } else if let Some(text) = item.as_str() {
                    limits.charge_work(text.len())?;
                    keys.push(Some(Cow::Borrowed(text)));
                } else {
                    let value = Value::Json(item);
                    return Err(fault(format!("expected string, got {}", value.type_name())));
                }
            }
        }
        Value::Object(object) if let Some(len) = object.native_seq_len() => {
            bounded(len)?;
            for index in 0..len {
                limits.charge_work(1)?;
                let Some(item) = object.native_seq_get(index) else {
                    break;
                };
                item.check_rejected_owned()?;
                if item.is_null() {
                    keys.push(None);
                } else {
                    let text = string(&item)?;
                    limits.charge_work(text.len())?;
                    keys.push(Some(Cow::Owned(text.to_owned())));
                }
            }
        }
        value => {
            if let Some(budget) = limits.work {
                value.charge_entries_work(budget)?;
            }
            for (_, item) in value.entries(MAX_ENTRIES)? {
                limits.charge_work(1)?;
                if item.is_null() {
                    keys.push(None);
                } else {
                    let text = string(&item)?;
                    limits.charge_work(text.len())?;
                    keys.push(Some(Cow::Owned(text.to_owned())));
                }
            }
        }
    }
    Ok(keys)
}

pub(super) fn first_message<'a>(
    bags: &ValueMap<'a>,
    bag: &str,
    name: &str,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    let Some(bag) = bags.get(bag) else {
        return Ok(None);
    };
    Ok(first_for_key(bag, Some(name), limits)?.filter(|message| !is_empty_message(message)))
}

impl<'a> Object<'a> for Errors<'a> {
    fn type_name(&self) -> &'static str {
        "errors"
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        self.method_with_limits(name, args, CallLimits::default())
    }

    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        Some((|| {
            let bag = self.bags.get(&self.current);
            let mut messages = Vec::new();
            let mut collect = |item: &Value<'a>| {
                limits.charge_work(1)?;
                limits.charge_copy(item)?;
                messages.push(item.clone());
                Ok(())
            };
            Ok(match (name, args.as_slice()) {
                ("bag", [Arg::Value(bag)]) => {
                    let bag = string(bag)?;
                    limits.charge_work(bag.len())?;
                    error_bag(Rc::clone(&self.bags), bag)
                }
                ("has", [Arg::Value(first_arg)]) => {
                    if first_arg.is_null() {
                        Value::Bool(bag_any(bag, limits)?)
                    } else if is_key_list(first_arg) {
                        let keys = collect_list_keys(first_arg, limits)?;
                        if keys.is_empty() {
                            Value::Bool(bag_any(bag, limits)?)
                        } else if let Some(bag) = bag {
                            let mut all = true;
                            for key in &keys {
                                if !has_key(bag, key.as_deref(), limits)? {
                                    all = false;
                                    break;
                                }
                            }
                            Value::Bool(all)
                        } else {
                            Value::Bool(false)
                        }
                    } else {
                        let name_arg = string(first_arg)?;
                        limits.charge_work(name_arg.len())?;
                        Value::Bool(match bag {
                            Some(bag) => has_key(bag, Some(name_arg), limits)?,
                            None => false,
                        })
                    }
                }
                ("has", [Arg::Value(first_arg), rest @ ..]) if !rest.is_empty() => {
                    let mut keys = Vec::with_capacity(1 + rest.len());
                    if first_arg.is_null() {
                        keys.push(None);
                    } else {
                        let text = string(first_arg)?;
                        limits.charge_work(text.len())?;
                        keys.push(Some(text));
                    }
                    for arg in rest {
                        let Arg::Value(value) = arg else {
                            return Err(fault("expected a value"));
                        };
                        if value.is_null() {
                            keys.push(None);
                        } else {
                            let text = string(value)?;
                            limits.charge_work(text.len())?;
                            keys.push(Some(text));
                        }
                    }
                    if first_arg.is_null() {
                        Value::Bool(bag_any(bag, limits)?)
                    } else if let Some(bag) = bag {
                        let mut all = true;
                        for key in keys {
                            if !has_key(bag, key, limits)? {
                                all = false;
                                break;
                            }
                        }
                        Value::Bool(all)
                    } else {
                        Value::Bool(false)
                    }
                }
                ("first", []) => bag
                    .map_or(Ok(None), |bag| first_for_key(bag, None, limits))?
                    .unwrap_or_else(|| Value::string("")),
                ("first", [Arg::Value(name_arg)]) => {
                    let key = if name_arg.is_null() {
                        None
                    } else {
                        let text = string(name_arg)?;
                        limits.charge_work(text.len())?;
                        Some(text)
                    };
                    bag.map_or(Ok(None), |bag| first_for_key(bag, key, limits))?
                        .unwrap_or_else(|| Value::string(""))
                }
                ("get", [Arg::Value(name_arg)]) => {
                    let name_arg = string(name_arg)?;
                    limits.charge_work(name_arg.len())?;
                    if let Some(field) = bag.and_then(|bag| field(bag, name_arg)) {
                        visit(&field, collect)?;
                    }
                    Value::List(messages)
                }
                ("any", []) => Value::Bool(bag_any(bag, limits)?),
                ("all", []) => {
                    if let Some(bag) = bag {
                        visit(bag, |field| {
                            limits.charge_work(1)?;
                            visit(field, &mut collect)
                        })?;
                    }
                    Value::List(messages)
                }
                _ => return Err(fault(format!("invalid errors method: {name}"))),
            })
        })())
    }
}
