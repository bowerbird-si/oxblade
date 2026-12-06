use std::collections::HashSet;

use super::{
    arrange::{expansion, slice_range},
    support::*,
};
use crate::library::{CallLimits, data_depth_error};
use crate::{
    error::Result,
    value::{Value, ValueMap, expansion_error},
};

pub(super) fn run<'a>(
    name: &str,
    receiver: &Value<'a>,
    args: &mut Args<'a, '_, '_>,
) -> Result<Value<'a>> {
    let limits = args.1;
    let mut input = rows(receiver, limits)?;
    let keyed = is_map(receiver);
    let len = input.len();

    Ok(match name {
        "push" | "add" | "unshift" | "prepend" => {
            let item_key = if name == "prepend" {
                args.value(1)?
            } else {
                Value::Null
            };
            let mut out = collection(keyed, input);
            if !is_null(&item_key) {
                let item_key = key(&item_key)?;
                let item = args.value(0)?;
                let mut mapped = map();
                mapped.insert(item_key, item);
                for (k, v) in rows(&out, limits)? {
                    mapped.entry(key(&k)?).or_insert(v);
                }
                Value::Map(mapped)
            } else {
                let n = if name == "prepend" { 1 } else { args.0.len() };
                let append = matches!(name, "push" | "add");
                let pending = (0..n).map(|i| args.value(i)).collect::<Result<Vec<_>>>()?;
                append_values(&mut out, pending, append, limits)?;
                out
            }
        }
        "put" | "set" | "get_or_put" => {
            let key_value = args.value(0)?;
            if name == "set" && is_null(&key_value) {
                return args.value(1);
            }
            let key = key(&key_value)?;
            let mut out = collection(keyed, input);
            if name == "set" {
                set_path(&mut out, &key, args.value(1)?, limits)?;
            } else if name == "put" || get_key(&out, &key, limits)?.is_none() {
                set_key(&mut out, &key, args.default(1)?, limits)?;
            }
            out
        }
        "forget" | "pull" => {
            let removed: std::collections::HashSet<_> =
                keys(&args.value(0)?, limits)?.into_iter().collect();
            input.retain(|(k, _)| key(k).is_ok_and(|k| !removed.contains(&k)));
            collection(keyed, input)
        }
        "pop" | "shift" => {
            let count = args.int(0, 1)?;
            if count < 0 {
                return Err(error("removal count must be nonnegative"));
            }
            let count = magnitude(count).min(len);
            if name == "pop" {
                input.truncate(len - count);
            } else {
                input.drain(..count);
            }
            collection(keyed, input)
        }
        "splice" => {
            let offset = args.int(0, 0)?;
            let length = if is_null(&args.value(1)?) {
                None
            } else {
                Some(args.int(1, 0)?)
            };
            let replacement = args.value(2)?;
            let replacement = if is_null(&replacement) {
                vec![]
            } else {
                values(&replacement, limits)?
            };
            let range = slice_range(len, offset, length);
            let mut working = collection(keyed, input);
            let new_rows = match &mut working {
                Value::List(items) => {
                    items.splice(range, replacement);
                    return Ok(working);
                }
                Value::Map(items) => {
                    let mut next = next_index(items)?;
                    replacement
                        .into_iter()
                        .map(|v| {
                            let current = next;
                            next = next
                                .checked_add(1)
                                .ok_or_else(|| error("collection key overflow"))?;
                            Ok((Value::Int(current), v))
                        })
                        .collect::<Result<Vec<_>>>()?
                }
                _ => return Err(error("expected a collection")),
            };
            let mut rows = rows(&working, limits)?;
            rows.splice(range, new_rows);
            collection(keyed, rows)
        }
        "merge" | "merge_recursive" => merge(
            collection(keyed, input),
            args.value(0)?,
            name == "merge_recursive",
            args.1,
        )?,
        "replace" | "replace_recursive" => replace(
            collection(keyed, input),
            args.value(0)?,
            name == "replace_recursive",
            args.1,
        )?,
        "concat" => {
            let mut out = collection(keyed, input);
            append_values(&mut out, values(&args.value(0)?, limits)?, true, limits)?;
            out
        }
        "union" => {
            let right = args.value(0)?;
            if !keyed && is_list(&right) {
                let mut out = collection(false, input);
                let mut right = values(&right, limits)?;
                if right.len() > len {
                    append_values(&mut out, right.split_off(len), true, limits)?;
                }
                out
            } else {
                let Value::Map(mut left) = collection(true, input) else {
                    return Err(error("expected a map"));
                };
                for (k, v) in rows(&right, limits)? {
                    left.entry(key(&k)?).or_insert(v);
                }
                Value::Map(left)
            }
        }
        "combine" => {
            let other = values(&args.value(0)?, limits)?;
            if len != other.len() {
                return Err(error("combine requires equal lengths"));
            }
            Value::Map(
                input
                    .into_iter()
                    .zip(other)
                    .map(|((_, k), v)| Ok((key(&k)?, v)))
                    .collect::<Result<_>>()?,
            )
        }
        "multiply" => {
            let multiplier = args.int(0, 0)?.max(0);
            let repeats = magnitude(multiplier);
            expansion(len, repeats)?;
            if len == 0 || repeats == 0 {
                Value::List(vec![])
            } else {
                for _ in 0..repeats {
                    for (_, value) in &input {
                        limits.charge_copy(value)?;
                    }
                }
                collection(false, (0..repeats).flat_map(|_| input.iter().cloned()))
            }
        }
        "pad" => {
            let size = args.int(0, 0)?;
            let pad = magnitude(size).saturating_sub(len);
            expansion(pad, 1)?;
            let value = args.value(1)?;
            let mut out = collection(keyed, input);
            for _ in 0..pad {
                limits.charge_copy(&value)?;
            }
            append_values(&mut out, std::iter::repeat_n(value, pad), size >= 0, limits)?;
            out
        }
        "prepend_keys_with" => {
            let prefix = string(&args.value(0)?)?;
            Value::Map(
                input
                    .into_iter()
                    .map(|(k, v)| {
                        let key = key(&k)?;
                        limits.charge_work(prefix.len().saturating_add(key.len()))?;
                        Ok((format!("{prefix}{key}"), v))
                    })
                    .collect::<Result<_>>()?,
            )
        }
        _ => return Err(error("unknown collection update")),
    })
}

pub(super) fn append_values<'a>(
    out: &mut Value<'a>,
    pending: impl IntoIterator<Item = Value<'a>>,
    append: bool,
    limits: CallLimits<'_>,
) -> Result<()> {
    let pending = pending.into_iter();
    if let Some(len) = pending.size_hint().1 {
        limits.charge_work(len)?;
    }
    match out {
        Value::List(items) if append => items.extend(pending),
        Value::List(items) => {
            items.splice(..0, pending);
        }
        Value::Map(items) => {
            let mut pending = pending.into_iter().peekable();
            if pending.peek().is_none() {
                return Ok(());
            }
            limits.charge_work(items.len())?;
            let start = next_index(items)?;
            let new = pending.enumerate().map(|(i, v)| {
                let k = start
                    .checked_add(i as i64)
                    .ok_or_else(|| error("collection key overflow"))?;
                Ok((k.to_string(), v))
            });
            if append {
                for entry in new {
                    let (k, v) = entry?;
                    items.insert(k, v);
                }
            } else {
                let mut first: ValueMap<'a> = new.collect::<Result<_>>()?;
                first.extend(std::mem::take(items));
                *items = first;
            }
        }
        _ => return Err(error("expected a list or map")),
    }
    Ok(())
}

fn next_index(items: &ValueMap<'_>) -> Result<i64> {
    let highest = items
        .keys()
        .filter_map(|k| k.parse::<i64>().ok().filter(|n| n.to_string() == *k))
        .max();
    match highest {
        Some(n) => n
            .checked_add(1)
            .ok_or_else(|| error("collection key overflow")),
        None => Ok(0),
    }
}

pub(super) fn set_key<'a>(
    out: &mut Value<'a>,
    k: &str,
    item: Value<'a>,
    limits: CallLimits<'_>,
) -> Result<()> {
    if !matches!(out, Value::List(_) | Value::Map(_)) {
        *out = if is_collection(out) {
            collection(is_map(out), rows(out, limits)?)
        } else {
            Value::Map(map())
        };
    }
    match out {
        Value::Map(map) => {
            map.insert(k.into(), item);
        }
        Value::List(list) => {
            let i = k.parse::<usize>().ok().filter(|n| n.to_string() == k);
            match i {
                Some(i) if i < list.len() => list[i] = item,
                Some(i) if i == list.len() => list.push(item),
                _ => {
                    let mut keyed: ValueMap<'a> = std::mem::take(list)
                        .into_iter()
                        .enumerate()
                        .map(|(i, v)| (i.to_string(), v))
                        .collect();
                    keyed.insert(k.into(), item);
                    *out = Value::Map(keyed);
                }
            }
        }
        _ => return Err(error("expected a list or map")),
    }
    Ok(())
}

pub(super) fn set_path<'a>(
    out: &mut Value<'a>,
    path: &str,
    item: Value<'a>,
    limits: CallLimits<'_>,
) -> Result<()> {
    fn set<'a>(
        out: &mut Value<'a>,
        segments: &[&str],
        item: Value<'a>,
        limits: CallLimits<'_>,
    ) -> Result<()> {
        let Some((segment, rest)) = segments.split_first() else {
            return Ok(());
        };
        if rest.is_empty() {
            set_key(out, segment, item, limits)
        } else {
            let mut child = get_key(out, segment, limits)?.unwrap_or_else(|| Value::List(vec![]));
            set(&mut child, rest, item, limits)?;
            set_key(out, segment, child, limits)
        }
    }

    let segments: Vec<_> = path.split('.').take(129).collect();
    if segments.len() > 128 {
        return Err(error("collection path exceeds 128 segments"));
    }
    limits.charge_work(path.len())?;
    set(out, &segments, item, limits)
}

pub(super) fn remove_key(out: &mut Value<'_>, k: &str, limits: CallLimits<'_>) -> Result<()> {
    if !matches!(out, Value::List(_) | Value::Map(_)) && is_collection(out) {
        *out = collection(is_map(out), rows(out, limits)?);
    }
    match out {
        Value::Map(items) => {
            limits.charge_work(1 + k.len())?;
            if let Some(index) = items.get_index_of(k) {
                limits.charge_work(items.len() - index)?;
                items.shift_remove_index(index);
            }
        }
        Value::List(items) => {
            limits.charge_work(1 + k.len())?;
            if let Some(i) = k
                .parse::<usize>()
                .ok()
                .filter(|n| *n < items.len() && n.to_string() == k)
            {
                limits.charge_work(items.len() - i)?;
                items.remove(i);
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn forget_paths(
    out: &mut Value<'_>,
    paths: &[String],
    limits: CallLimits<'_>,
) -> Result<()> {
    if is_list(out) {
        let mut entries = rows(out, limits)?;
        // Original list indices never change until the final compaction.
        for path in paths {
            limits.charge_work(1 + path.len())?;
            let (first, rest) = path
                .split_once('.')
                .map_or((path.as_str(), None), |(first, rest)| (first, Some(rest)));
            if let Some(index) = first
                .parse::<usize>()
                .ok()
                .filter(|n| n.to_string() == first)
                && let Some((key, item)) = entries.get_mut(index)
                && !key.is_null()
            {
                if let Some(rest) = rest {
                    remove_path(item, rest, limits)?;
                } else {
                    *key = Value::Null;
                }
            }
        }
        limits.charge_work(entries.len())?;
        let mut kept = Vec::new();
        for (key, item) in entries {
            if !key.is_null() {
                limits.charge_work(1)?;
                kept.push(item);
            }
        }
        *out = Value::List(kept);
    } else if is_map(out) {
        // Keep removed keys invisible to later paths, including literal dotted
        // keys, without repeatedly shifting the ordered map's other entries.
        let mut removed = HashSet::new();
        for path in paths {
            let path = path.as_str();
            limits.charge_work(1 + path.len())?;
            let direct = match out {
                Value::Map(map) => map.contains_key(path),
                Value::Json(serde_json::Value::Object(map)) => map.contains_key(path),
                _ => false,
            };
            if direct && removed.insert(path) {
                continue;
            }
            if let Some((first, rest)) = path.split_once('.')
                && !removed.contains(first)
                && let Some(mut item) = get_key(out, first, limits)?
                && is_collection(&item)
            {
                remove_segments(&mut item, rest, limits)?;
                set_key(out, first, item, limits)?;
            }
        }
        if !removed.is_empty() {
            if !matches!(out, Value::Map(_)) {
                *out = collection(true, rows(out, limits)?);
            }
            if let Value::Map(items) = out {
                for key in items.keys() {
                    limits.charge_work(1 + key.len())?;
                }
                items.retain(|key, _| !removed.contains(key.as_str()));
            }
        }
    } else {
        for path in paths {
            remove_path(out, path, limits)?;
        }
    }
    Ok(())
}

fn remove_path(out: &mut Value<'_>, path: &str, limits: CallLimits<'_>) -> Result<()> {
    if get_key(out, path, limits)?.is_some() {
        remove_key(out, path, limits)
    } else if let Some((first, rest)) = path.split_once('.')
        && let Some(mut item) = get_key(out, first, limits)?
        && is_collection(&item)
    {
        remove_segments(&mut item, rest, limits)?;
        set_key(out, first, item, limits)
    } else {
        Ok(())
    }
}

fn remove_segments(out: &mut Value<'_>, path: &str, limits: CallLimits<'_>) -> Result<()> {
    if let Some((first, rest)) = path.split_once('.') {
        if let Some(mut item) = get_key(out, first, limits)?
            && is_collection(&item)
        {
            remove_segments(&mut item, rest, limits)?;
            set_key(out, first, item, limits)?;
        }
        Ok(())
    } else {
        remove_key(out, path, limits)
    }
}

pub(super) fn merge<'a>(
    left: Value<'a>,
    right: Value<'a>,
    recursive: bool,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    merge_many([Ok(left), Ok(right)], recursive, limits)
}

pub(super) fn merge_many<'a>(
    inputs: impl IntoIterator<Item = Result<Value<'a>>>,
    recursive: bool,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let mut out = Value::List(vec![]);
    let mut next = 0i64;
    for input in inputs {
        let input = input?;
        if !is_collection(&input) {
            return Err(error("expected a list or map"));
        }
        let len = size(&input);
        if len > limits.expansion || (is_list(&input) && len > limits.expansion - size(&out)) {
            return Err(expansion_error());
        }
        for (k, v) in rows(&input, limits)? {
            if matches!(k, Value::Int(_)) {
                if let Value::List(list) = &mut out {
                    list.push(v);
                } else {
                    while get_key(&out, &next.to_string(), limits)?.is_some() {
                        next = next
                            .checked_add(1)
                            .ok_or_else(|| error("collection key overflow"))?;
                    }
                    set_key(&mut out, &next.to_string(), v, limits)?;
                }
                next = next
                    .checked_add(1)
                    .ok_or_else(|| error("collection key overflow"))?;
            } else {
                let k = key(&k)?;
                let item = if recursive {
                    if let Some(previous) = get_key(&out, &k, limits)? {
                        merge(wrap(previous), wrap(v), true, descend(limits)?)?
                    } else {
                        v
                    }
                } else {
                    v
                };
                if !is_map(&out) {
                    out = collection(true, rows(&out, limits)?);
                }
                if size(&out) >= limits.expansion
                    && let Value::Map(fields) = &out
                    && !fields.contains_key(&k)
                {
                    return Err(expansion_error());
                }
                set_key(&mut out, &k, item, limits)?;
            }
        }
        if is_map(&input) && !is_map(&out) {
            out = collection(true, rows(&out, limits)?);
        }
    }
    Ok(out)
}

pub(super) fn replace<'a>(
    left: Value<'a>,
    right: Value<'a>,
    recursive: bool,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    replace_many([left, right], recursive, limits)
}

pub(super) fn replace_many<'a>(
    inputs: impl IntoIterator<Item = Value<'a>>,
    recursive: bool,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let mut out = Value::List(vec![]);
    for input in inputs {
        if is_map(&input) && !is_map(&out) {
            out = collection(true, rows(&out, limits)?);
        }
        for (k, v) in rows(&input, limits)? {
            let k = key(&k)?;
            let item = if recursive && is_collection(&v) {
                if let Some(previous) = get_key(&out, &k, limits)?.filter(is_collection) {
                    replace(previous, v, true, descend(limits)?)?
                } else {
                    v
                }
            } else {
                v
            };
            set_key(&mut out, &k, item, limits)?;
        }
    }
    Ok(out)
}

fn descend(limits: CallLimits<'_>) -> Result<CallLimits<'_>> {
    let depth = limits
        .data_depth()
        .checked_sub(1)
        .ok_or_else(data_depth_error)?;
    Ok(CallLimits { depth, ..limits })
}

pub(super) fn wrap(value: Value<'_>) -> Value<'_> {
    if is_collection(&value) {
        value
    } else if is_null(&value) {
        Value::List(vec![])
    } else {
        Value::List(vec![value])
    }
}
