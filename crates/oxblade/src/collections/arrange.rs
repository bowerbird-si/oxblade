use super::{mutate, select, support::*};
use crate::{
    error::Result,
    library::{CallLimits, data_depth_error},
    value::{Value, expansion_error},
};
use std::cmp::Ordering;

pub(super) fn stable_sort<T>(
    items: &mut [T],
    mut compare: impl FnMut(&T, &T) -> Result<Ordering>,
) -> Result<()> {
    fn merge_sort(
        order: &mut [usize],
        scratch: &mut [usize],
        compare: &mut impl FnMut(usize, usize) -> Result<Ordering>,
    ) -> Result<()> {
        if order.len() < 2 {
            return Ok(());
        }
        let mid = order.len() / 2;
        let (left, right) = order.split_at_mut(mid);
        merge_sort(left, scratch, compare)?;
        merge_sort(right, scratch, compare)?;
        let mut i = 0;
        let mut j = mid;
        for slot in &mut scratch[..order.len()] {
            if j == order.len() || i < mid && compare(order[i], order[j])?.is_le() {
                *slot = order[i];
                i += 1;
            } else {
                *slot = order[j];
                j += 1;
            }
        }
        order.copy_from_slice(&scratch[..order.len()]);
        Ok(())
    }

    let mut order: Vec<_> = (0..items.len()).collect();
    let mut scratch = vec![0; items.len()];
    let len = items.len();
    merge_sort(&mut order, &mut scratch, &mut |a, b| {
        compare(&items[a], &items[b])
    })?;
    for (new, old) in order.into_iter().enumerate() {
        scratch[old] = new;
    }
    for i in 0..len {
        while scratch[i] != i {
            let j = scratch[i];
            items.swap(i, j);
            scratch.swap(i, j);
        }
    }
    Ok(())
}

pub(super) fn slice_range(len: usize, offset: i64, length: Option<i64>) -> std::ops::Range<usize> {
    let start = signed_offset(len, offset);
    let end = match length {
        Some(n) if n < 0 => len.saturating_sub(magnitude(n)).max(start),
        Some(n) => start.saturating_add(magnitude(n)).min(len),
        None => len,
    };
    start..end
}

fn positive(value: i64, label: &str) -> Result<usize> {
    if value > 0 {
        Ok(magnitude(value))
    } else {
        Err(error(format!("{label} must be positive")))
    }
}

pub(super) fn run<'a>(
    name: &str,
    receiver: &Value<'a>,
    args: &mut Args<'a, '_, '_>,
) -> Result<Value<'a>> {
    let mut input = rows(receiver, args.1)?;
    let keyed = is_map(receiver);
    let len = input.len();
    let limits = args.1;

    Ok(match name {
        "rev" => collection(keyed, input.into_iter().rev()),
        n if n.starts_with("sort") => sort(name, receiver, input, args)?,
        "unique" | "unique_strict" | "duplicates" | "duplicates_strict" => {
            args.bool(1, true)?;
            let duplicates = name.starts_with("duplicates");
            let mut seen: Vec<Value<'a>> = Vec::new();
            let mut out = Vec::new();
            for row in input {
                let item = args.selector(0, &row)?;
                let exists = any_match(&seen, |v| equal(v, &item, limits.data_depth(), limits))?;
                if !exists {
                    limits.charge_copy(&item)?;
                    seen.push(item.clone());
                }
                if exists == duplicates {
                    out.push(if duplicates { (row.0, item) } else { row });
                }
            }
            collection(keyed, out)
        }
        "take" | "skip" | "slice" | "for_page" => {
            let n = args.int(0, 0)?;
            let range = match name {
                "take" if n < 0 => signed_offset(len, n)..len,
                "take" => 0..magnitude(n).min(len),
                "for_page" => {
                    let count = positive(args.int(1, 0)?, "page size")?;
                    let offset = magnitude(n.saturating_sub(1).max(0))
                        .saturating_mul(count)
                        .min(len);
                    offset..offset.saturating_add(count).min(len)
                }
                _ => slice_range(
                    len,
                    n,
                    if is_null(&args.value(1)?) {
                        None
                    } else {
                        Some(args.int(1, 0)?)
                    },
                ),
            };
            collection(keyed, input.drain(range))
        }
        "take_until" | "take_while" | "skip_until" | "skip_while" => {
            let until = name.ends_with("until");
            let mut boundary = len;
            for (i, row) in input.iter().enumerate() {
                if select::matches(name, args, row)? == until {
                    boundary = i;
                    break;
                }
            }
            if name.starts_with("take") {
                collection(keyed, input.drain(..boundary))
            } else {
                collection(keyed, input.drain(boundary..))
            }
        }
        "nth" => {
            let step = positive(args.int(0, 0)?, "step")?;
            let offset = args.int(1, 0)?.max(0);
            collection(
                false,
                input.into_iter().skip(magnitude(offset)).step_by(step),
            )
        }
        "chunk" | "split_in" | "sliding" => {
            let amount = args.int(0, 2)?;
            let mut result = Vec::new();
            if name == "chunk" && amount <= 0 {
                return Ok(Value::List(result));
            }
            let size = positive(amount, "group size")?;
            if name == "sliding" {
                let step = positive(args.int(1, 1)?, "step")?;
                if size <= len {
                    expansion((len - size) / step + 1, size)?;
                    for window in input.windows(size).step_by(step) {
                        for (key, value) in window {
                            limits.charge_copy(key)?;
                            limits.charge_copy(value)?;
                        }
                        result.push(collection(keyed, window.iter().cloned()));
                    }
                }
            } else {
                let size = if name == "split_in" {
                    len.div_ceil(size).max(1)
                } else {
                    size
                };
                let preserve = name != "chunk" || args.bool(1, true)?;
                result.extend(
                    input
                        .chunks(size)
                        .map(|c| collection(keyed && preserve, c.iter().cloned())),
                );
            }
            Value::List(result)
        }
        "split" => {
            let groups = positive(args.int(0, 0)?, "group count")?;
            let (size, larger) = (len / groups, len % groups);
            let mut input = input.into_iter();
            Value::List(
                (0..groups.min(len))
                    .map(|i| collection(keyed, input.by_ref().take(size + usize::from(i < larger))))
                    .collect(),
            )
        }
        "chunk_by" | "chunk_while" => {
            if name == "chunk_while" {
                args.closure(0)?;
            }
            let mut result = Vec::new();
            let mut chunk = Vec::new();
            let mut previous = Value::Null;
            for row in input {
                let selected = if name == "chunk_by" {
                    args.selector(0, &row)?
                } else {
                    Value::Null
                };
                if !chunk.is_empty() {
                    let same = if name == "chunk_by" {
                        equal(&selected, &previous, limits.data_depth(), limits)?
                    } else {
                        for (key, value) in &chunk {
                            limits.charge_copy(key)?;
                            limits.charge_copy(value)?;
                        }
                        limits.charge_copy(&row.1)?;
                        limits.charge_copy(&row.0)?;
                        let group = collection(keyed, chunk.iter().cloned());
                        boolean(&args.call(0, &[row.1.clone(), row.0.clone(), group])?)?
                    };
                    if !same {
                        result.push(collection(keyed, std::mem::take(&mut chunk)));
                    }
                }
                previous = selected;
                chunk.push(row);
            }
            if !chunk.is_empty() {
                result.push(collection(keyed, chunk));
            }
            Value::List(result)
        }
        "flatten" => {
            let mut result = Vec::new();
            let depth = args.int(0, i64::MAX)?.max(1);
            for (_, v) in input {
                flatten(v, depth, limits.data_depth(), limits, &mut result)?;
            }
            Value::List(result)
        }
        "collapse" | "collapse_with_keys" => {
            let nested = input.into_iter().map(|(_, v)| v).filter(is_collection);
            if name == "collapse" {
                mutate::merge_many(nested.map(Ok), false, limits)?
            } else {
                mutate::replace_many(nested, false, limits)?
            }
        }
        "dot" => Value::Map(dot(receiver, "", args.int(0, i64::MAX)?, limits)?),
        "undot" => {
            let mut out = Value::Map(map());
            for (k, v) in input {
                mutate::set_path(&mut out, &key(&k)?, v, limits)?;
            }
            out
        }
        "zip" | "cross_join" => {
            let inputs = std::iter::once(Ok(input.into_iter().map(|(_, v)| v).collect()))
                .chain((0..args.0.len()).map(|i| values(&args.value(i)?, limits)))
                .collect::<Result<Vec<_>>>()?;
            if name == "zip" {
                let height = inputs.iter().map(Vec::len).max().unwrap_or_default();
                expansion(height, inputs.len())?;
                let mut output = Vec::with_capacity(height);
                for i in 0..height {
                    let mut row = Vec::with_capacity(inputs.len());
                    for column in &inputs {
                        let value = column.get(i).unwrap_or(&Value::Null);
                        limits.charge_copy(value)?;
                        row.push(value.clone());
                    }
                    output.push(Value::List(row));
                }
                Value::List(output)
            } else {
                if inputs.iter().any(Vec::is_empty) {
                    return Ok(Value::List(vec![]));
                }
                let height = inputs
                    .iter()
                    .try_fold(1, |height, column| expansion(height, column.len()))?;
                expansion(height, inputs.len())?;
                let mut out = vec![Vec::new()];
                for column in inputs {
                    let mut next = Vec::new();
                    for row in out {
                        for item in &column {
                            for value in &row {
                                limits.charge_copy(value)?;
                            }
                            limits.charge_copy(item)?;
                            let mut row = row.clone();
                            row.push(item.clone());
                            next.push(row);
                        }
                    }
                    out = next;
                }
                Value::List(out.into_iter().map(Value::List).collect())
            }
        }
        _ => return Err(error("unknown collection ordering operation")),
    })
}

pub(super) fn expansion(length: usize, width: usize) -> Result<usize> {
    const MAX_EXPANSION: usize = 100_000;
    length
        .checked_mul(width)
        .filter(|n| *n <= MAX_EXPANSION)
        .ok_or_else(crate::value::expansion_error)
}

fn flatten<'a>(
    item: Value<'a>,
    depth: i64,
    remaining_depth: usize,
    limits: CallLimits<'_>,
    output: &mut Vec<Value<'a>>,
) -> Result<()> {
    if depth > 0 && is_collection(&item) {
        let remaining_depth = remaining_depth
            .checked_sub(1)
            .ok_or_else(data_depth_error)?;
        if let Some(budget) = limits.work {
            item.charge_entries_work(budget)?;
        }
        for (_, child) in item.entries(limits.expansion)? {
            limits.charge_copy(&child)?;
            flatten(child.scalar(), depth - 1, remaining_depth, limits, output)?;
        }
    } else {
        if output.len() >= limits.expansion {
            return Err(expansion_error());
        }
        output.push(item);
    }
    Ok(())
}

pub(super) fn dot<'a>(
    receiver: &Value<'a>,
    prefix: &str,
    depth: i64,
    limits: CallLimits<'_>,
) -> Result<crate::value::ValueMap<'a>> {
    fn add<'a>(
        receiver: &Value<'a>,
        prefix: &str,
        depth: i64,
        limits: CallLimits<'_>,
        out: &mut crate::value::ValueMap<'a>,
    ) -> Result<()> {
        if size(receiver) > limits.expansion {
            return Err(expansion_error());
        }
        for (k, v) in rows(receiver, limits)? {
            let v = if matches!(v, Value::Json(_)) {
                v.scalar()
            } else {
                v
            };
            let k = key(&k)?;
            limits.build_text(prefix.len().checked_add(k.len()))?;
            let path = format!("{prefix}{k}");
            if depth > 0 && is_collection(&v) && size(&v) != 0 {
                let depth_left = limits.depth.checked_sub(1).ok_or_else(data_depth_error)?;
                add(
                    &v,
                    &format!("{path}."),
                    depth - 1,
                    CallLimits {
                        depth: depth_left,
                        ..limits
                    },
                    out,
                )?;
            } else {
                if out.len() >= limits.expansion && !out.contains_key(&path) {
                    return Err(expansion_error());
                }
                out.insert(path, v);
            }
        }
        Ok(())
    }
    if !is_collection(receiver) {
        return Err(error("expected a list or map"));
    }
    let mut out = map();
    add(
        receiver,
        prefix,
        depth,
        CallLimits {
            depth: limits.data_depth(),
            ..limits
        },
        &mut out,
    )?;
    Ok(out)
}

fn compare_direction(
    a: &Value<'_>,
    b: &Value<'_>,
    desc: bool,
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<Ordering> {
    if desc {
        compare(b, a, depth, limits)
    } else {
        compare(a, b, depth, limits)
    }
}

fn sort<'a>(
    name: &str,
    receiver: &Value<'a>,
    mut input: Vec<Row<'a>>,
    args: &mut Args<'a, '_, '_>,
) -> Result<Value<'a>> {
    let keyed = is_map(receiver);
    let descending = name.ends_with("_desc");
    let limits = args.1;
    let depth = limits.data_depth();
    match name {
        "sort_by" | "sort_by_desc" => {
            regular(args, 1)?;
            let descending = descending || args.bool(2, false)?;
            let selectors = if !args.has_closure(0) && is_list(&args.value(0)?) {
                Some(sort_selectors(&args.value(0)?, descending, limits)?)
            } else {
                None
            };
            input = match selectors.as_deref() {
                None => sort_selected(
                    input,
                    |row| args.selector(0, row),
                    |a, b| compare_direction(a, b, descending, depth, limits),
                )?,
                Some([(path, descending)]) => sort_selected(
                    input,
                    |row| {
                        data_get(&row.1, path, depth, limits)
                            .map(|value| value.unwrap_or(Value::Null))
                    },
                    |a, b| compare_direction(a, b, *descending, depth, limits),
                )?,
                Some(selectors) => sort_selected(
                    input,
                    |row| {
                        selectors
                            .iter()
                            .map(|(path, _)| {
                                data_get(&row.1, path, depth, limits)
                                    .map(|value| value.unwrap_or(Value::Null))
                            })
                            .collect::<Result<Vec<_>>>()
                    },
                    |a, b| {
                        for ((a, b), (_, descending)) in a.iter().zip(b).zip(selectors) {
                            let order = compare_direction(a, b, *descending, depth, limits)?;
                            if !order.is_eq() {
                                return Ok(order);
                            }
                        }
                        Ok(Ordering::Equal)
                    },
                )?,
            };
        }
        "sort_keys_using" => stable_sort(&mut input, |(a, _), (b, _)| {
            Ok(integer(&args.call_pair(0, a, b)?)?.cmp(&0))
        })?,
        "sort_keys" | "sort_keys_desc" => {
            regular(args, 0)?;
            let desc = descending || args.bool(1, false)?;
            stable_sort(&mut input, |(a, _), (b, _)| {
                compare_direction(a, b, desc, depth, limits)
            })?;
        }
        "sort_recursive" | "sort_recursive_desc" => {
            regular(args, 0)?;
            let descending = descending || args.bool(1, false)?;
            return recursive_sort(receiver, descending, depth, limits);
        }
        "sort" if args.has_closure(0) => {
            stable_sort(&mut input, |(_, a), (_, b)| {
                Ok(integer(&args.call_pair(0, a, b)?)?.cmp(&0))
            })?;
        }
        _ => {
            regular(args, 0)?;
            stable_sort(&mut input, |(_, a), (_, b)| {
                compare_direction(a, b, descending, depth, limits)
            })?;
        }
    }
    Ok(collection(keyed, input))
}

fn sort_selected<'a, K>(
    rows: Vec<Row<'a>>,
    mut select: impl FnMut(&Row<'a>) -> Result<K>,
    mut compare: impl FnMut(&K, &K) -> Result<Ordering>,
) -> Result<Vec<Row<'a>>> {
    let mut decorated = rows
        .into_iter()
        .map(|row| Ok((select(&row)?, row)))
        .collect::<Result<Vec<_>>>()?;
    stable_sort(&mut decorated, |(a, _), (b, _)| compare(a, b))?;
    Ok(decorated.into_iter().map(|(_, row)| row).collect())
}

fn regular(args: &Args<'_, '_, '_>, index: usize) -> Result<()> {
    if args.int(index, 0)? == 0 {
        Ok(())
    } else {
        Err(error("PHP sort flags require an explicit Rust closure"))
    }
}

fn recursive_sort<'a>(
    receiver: &Value<'a>,
    descending: bool,
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let mut input = rows(receiver, limits)?;
    let keyed = is_map(receiver);
    for (_, value) in &mut input {
        if is_collection(value) {
            *value = recursive_sort(
                value,
                descending,
                depth.checked_sub(1).ok_or_else(data_depth_error)?,
                limits,
            )?;
        }
    }
    stable_sort(&mut input, |(ak, av), (bk, bv)| {
        let (a, b) = if keyed { (ak, bk) } else { (av, bv) };
        compare_direction(a, b, descending, depth, limits)
    })?;
    Ok(collection(keyed, input))
}

fn sort_selectors(
    value: &Value<'_>,
    descending: bool,
    limits: CallLimits<'_>,
) -> Result<Vec<(String, bool)>> {
    values(value, limits)?
        .into_iter()
        .map(|v| {
            if !is_list(&v) {
                return Ok((key(&v)?, descending));
            }
            let fields = values(&v, limits)?;
            match fields.as_slice() {
                [path] => Ok((key(path)?, descending)),
                [path, direction] => {
                    let desc = match string(direction)?.as_ref() {
                        "asc" => false,
                        "desc" => true,
                        _ => return Err(error("sort direction must be asc or desc")),
                    };
                    Ok((key(path)?, desc))
                }
                _ => Err(error(
                    "sort selector must contain a path and optional direction",
                )),
            }
        })
        .collect()
}
