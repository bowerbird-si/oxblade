use super::{mutate, support::*};
use crate::{error::Result, library::CallLimits, value::Value};

pub(super) fn run<'a>(
    name: &str,
    receiver: &Value<'a>,
    args: &mut Args<'a, '_, '_>,
) -> Result<Value<'a>> {
    match name {
        "map" | "transform" | "map_spread" | "map_with_keys" | "map_to_dictionary"
        | "map_to_groups" | "flat_map" | "reduce" | "reduce_with_keys" | "reduce_spread" => {
            args.closure(0)?;
        }
        _ => {}
    }
    let limits = args.1;
    let input = rows(receiver, limits)?;
    let keyed = is_map(receiver);
    Ok(match name {
        "all" | "collect" | "to_base" | "to_array" | "json_serialize" => collection(keyed, input),
        "to_json" | "to_pretty_json" => {
            let json = json(receiver, args.1.data_depth(), limits)?;
            let encoded = if name == "to_json" {
                serde_json::to_string(&json).map_err(|e| error(e.to_string()))?
            } else {
                let mut bytes = Vec::new();
                let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
                let mut serializer = serde_json::Serializer::with_formatter(&mut bytes, formatter);
                serde::Serialize::serialize(&json, &mut serializer)
                    .map_err(|e| error(e.to_string()))?;
                String::from_utf8(bytes).map_err(|e| error(e.to_string()))?
            };
            Value::string(encoded)
        }
        "map" | "transform" | "map_spread" => {
            let mut out = Vec::with_capacity(input.len());
            for (k, v) in input {
                let item = if name == "map_spread" {
                    let mut spread = values(&v, limits)?;
                    limits.charge_copy(&k)?;
                    spread.push(k.clone());
                    args.call(0, &spread)?
                } else {
                    limits.charge_copy(&k)?;
                    args.call(0, &[v, k.clone()])?
                };
                out.push((k, item));
            }
            collection(keyed, out)
        }
        "map_with_keys" | "map_to_dictionary" | "map_to_groups" => {
            let mut out = map();
            for (k, v) in input {
                let mapped = args.call(0, &[v, k])?;
                let mut entries = rows(&mapped, limits)?.into_iter();
                if name == "map_with_keys" {
                    for (k, v) in entries {
                        out.insert(key(&k)?, v);
                    }
                } else if let Some((k, v)) = entries.next() {
                    append(&mut out, key(&k)?, v);
                }
            }
            Value::Map(out)
        }
        "flat_map" => {
            let nested = input
                .into_iter()
                .filter_map(|(k, v)| match args.call(0, &[v, k]) {
                    Ok(mapped) if !is_collection(&mapped) => None,
                    result => Some(result),
                });
            mutate::merge_many(nested, false, limits)?
        }
        "pluck" => {
            let path = key(&args.value(0)?)?;
            let key_path = args.value(1)?;
            let depth = args.1.data_depth();
            if is_null(&key_path) {
                Value::List(
                    input
                        .into_iter()
                        .map(|(_, value)| {
                            data_get(&value, &path, depth, limits)
                                .map(|value| value.unwrap_or(Value::Null))
                        })
                        .collect::<Result<_>>()?,
                )
            } else {
                let key_path = key(&key_path)?;
                let mut out = map();
                for (_, v) in input {
                    let item_key = data_get(&v, &key_path, depth, limits)?.unwrap_or(Value::Null);
                    out.insert(
                        group_key(&item_key)?,
                        data_get(&v, &path, depth, limits)?.unwrap_or(Value::Null),
                    );
                }
                Value::Map(out)
            }
        }
        "key_by" => {
            let mut out = map();
            for row in input {
                let selected = args.selector(0, &row)?;
                out.insert(group_key(&selected)?, row.1);
            }
            Value::Map(out)
        }
        "group_by" => {
            let preserve = args.bool(1, false)?;
            if !args.has_closure(0) && is_list(&args.value(0)?) {
                group_paths(
                    &input,
                    &values(&args.value(0)?, limits)?,
                    keyed && preserve,
                    args.1.data_depth(),
                    limits,
                )?
            } else {
                group(
                    &input,
                    keyed && preserve,
                    |row| args.selector(0, row),
                    limits,
                )?
            }
        }
        "count_by" => {
            let mut counts = indexmap::IndexMap::<String, usize>::new();
            for row in input {
                let selected = args.selector(0, &row)?;
                *counts.entry(group_key(&selected)?).or_default() += 1;
            }
            Value::Map(counts.into_iter().map(|(k, n)| (k, index(n))).collect())
        }
        "keys" => Value::List(input.into_iter().map(|(k, _)| k).collect()),
        "values" => collection(false, input),
        "divide" => {
            let (keys, values) = input.into_iter().unzip();
            Value::List(vec![Value::List(keys), Value::List(values)])
        }
        "flip" => {
            let mut out = map();
            for (k, v) in input {
                out.insert(key(&v)?, k);
            }
            Value::Map(out)
        }
        "select" => {
            let fields = keys(&args.value(0)?, limits)?;
            let mut rows = Vec::with_capacity(input.len());
            for (key, value) in input {
                let mut selected = map();
                for field in &fields {
                    if let Some(value) = get_key(&value, field, limits)? {
                        limits.charge_work(field.len())?;
                        selected.insert(field.clone(), value);
                    }
                }
                rows.push((key, Value::Map(selected)));
            }
            collection(keyed, rows)
        }
        "sum" | "avg" | "average" | "min" | "max" | "median" | "mode" => {
            aggregate(name, input, args)?
        }
        "reduce" | "reduce_with_keys" => {
            let mut acc = args.value(1)?;
            for (k, v) in input {
                acc = args.call(0, &[acc, v, k])?;
            }
            acc
        }
        "reduce_spread" => {
            let mut acc = (1..args.0.len())
                .map(|i| args.value(i))
                .collect::<Result<Vec<_>>>()?;
            for (k, v) in input {
                acc.extend([v, k]);
                let next = args.call(0, &acc)?;
                if !is_list(&next) {
                    return Err(error("reduce_spread expects a list from its reducer"));
                }
                acc = values(&next, limits)?;
            }
            Value::List(acc)
        }
        "pipe" => args.call(0, std::slice::from_ref(receiver))?,
        "pipe_through" => {
            limits.charge_copy(receiver)?;
            let mut value = receiver.clone();
            for callback in values(&args.value(0)?, limits)? {
                let Value::Object(object) = callback else {
                    return Err(error("pipe_through expects a list of closures"));
                };
                value = object
                    .call(&[value])
                    .ok_or_else(|| error("pipe_through expects a list of closures"))??;
            }
            value
        }
        "when" | "unless" | "when_empty" | "when_not_empty" | "unless_empty"
        | "unless_not_empty" => {
            let (test, invert, start) = match name {
                "when" | "unless" => {
                    let value = if args.has_closure(0) {
                        args.call(0, std::slice::from_ref(receiver))?
                    } else {
                        args.value(0)?
                    };
                    (boolean(&value)?, name == "unless", 1)
                }
                _ => (
                    input.is_empty(),
                    matches!(name, "when_not_empty" | "unless_empty"),
                    0,
                ),
            };
            let condition = test != invert;
            let chosen = start + usize::from(!condition);
            limits.charge_copy(receiver)?;
            if chosen < args.0.len() && (args.has_closure(chosen) || !is_null(&args.value(chosen)?))
            {
                let result = args.call(
                    chosen,
                    &[
                        receiver.clone(),
                        Value::Bool(if start == 0 { condition } else { test }),
                    ],
                )?;
                if is_null(&result) {
                    limits.charge_copy(receiver)?;
                    receiver.clone()
                } else {
                    result
                }
            } else {
                receiver.clone()
            }
        }
        "join" => {
            let separator = string(&args.value(0)?)?;
            let last = args.value(1)?;
            let last = if is_null(&last) {
                separator.clone()
            } else {
                string(&last)?
            };
            let last = if last.is_empty() { &separator } else { &last };
            let mut out = String::new();
            let len = input.len();
            for (index, (_, value)) in input.into_iter().enumerate() {
                let separator = if index == 0 {
                    ""
                } else if index + 1 == len {
                    last
                } else {
                    &separator
                };
                let fallback;
                let text = match &value {
                    Value::Str(text) | Value::Html(text) => text.as_ref(),
                    Value::Json(serde_json::Value::String(text)) => text.as_str(),
                    _ => {
                        fallback = value.display()?;
                        &fallback
                    }
                };
                limits.charge_work(separator.len().saturating_add(text.len()))?;
                out.push_str(separator);
                out.push_str(text);
            }
            Value::string(out)
        }
        "to_css_classes" | "to_css_styles" => css(name, input, limits)?,
        "query" => query(receiver, limits)?,
        _ => return Err(error("unknown collection transformation")),
    })
}

pub(super) fn css<'a>(
    name: &str,
    input: Vec<Row<'a>>,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let styles = name == "to_css_styles";
    let mut parts = Vec::new();
    for (k, v) in input {
        limits.charge_text(&k)?;
        limits.charge_text(&v)?;
        let part = match k {
            Value::Int(_) => v.display()?,
            _ if boolean(&v)? => key(&k)?,
            _ => continue,
        };
        if styles && !part.ends_with(';') {
            parts.push(part + ";");
        } else {
            parts.push(part);
        }
    }
    limits.charge_work(
        parts
            .iter()
            .fold(parts.len().saturating_sub(1), |bytes, part| {
                bytes.saturating_add(part.len())
            }),
    )?;
    Ok(Value::string(parts.join(" ")))
}

fn query<'a>(value: &Value<'a>, limits: CallLimits<'_>) -> Result<Value<'a>> {
    fn encode(value: &str, output: &mut String, limits: CallLimits<'_>) -> Result<()> {
        use std::fmt::Write;
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                limits.charge_work(2)?;
                output.push(char::from(byte));
            } else {
                limits.charge_work(4)?;
                let _ = write!(output, "%{byte:02X}");
            }
        }
        Ok(())
    }

    fn collect(
        value: &Value<'_>,
        path: &str,
        output: &mut String,
        limits: CallLimits<'_>,
    ) -> Result<()> {
        if is_collection(value) {
            for (k, v) in rows(value, limits)? {
                limits.charge_text(&k)?;
                let k = key(&k)?;
                let next = if path.is_empty() {
                    k
                } else {
                    limits.charge_work(path.len().saturating_add(k.len()).saturating_add(2))?;
                    format!("{path}[{k}]")
                };
                collect(&v, &next, output, limits)?;
            }
        } else if !is_null(value) {
            let display;
            let text = match value {
                Value::Str(text) | Value::Html(text) => text,
                Value::Json(serde_json::Value::String(text)) => text.as_str(),
                _ => {
                    display = match normalized(value) {
                        Value::Bool(true) => "1".into(),
                        Value::Bool(false) => "0".into(),
                        _ => value.display()?,
                    };
                    &display
                }
            };
            limits.charge_work(1 + usize::from(!output.is_empty()))?;
            if !output.is_empty() {
                output.push('&');
            }
            encode(path, output, limits)?;
            output.push('=');
            encode(text, output, limits)?;
        }
        Ok(())
    }

    let mut output = String::new();
    collect(value, "", &mut output, limits)?;
    Ok(Value::string(output))
}

fn append<'a>(output: &mut crate::value::ValueMap<'a>, key: String, value: Value<'a>) {
    if let Value::List(bucket) = output.entry(key).or_insert_with(|| Value::List(vec![])) {
        bucket.push(value);
    }
}

fn group_key(value: &Value<'_>) -> Result<String> {
    if is_null(value) {
        Ok(String::new())
    } else {
        key(value)
    }
}

fn group<'a>(
    input: &[Row<'a>],
    keyed: bool,
    select: impl FnMut(&Row<'a>) -> Result<Value<'a>>,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    Ok(Value::Map(
        group_rows(input, select, limits)?
            .into_iter()
            .map(|(key, rows)| (key, collection(keyed, rows)))
            .collect(),
    ))
}

fn group_rows<'a>(
    input: &[Row<'a>],
    mut select: impl FnMut(&Row<'a>) -> Result<Value<'a>>,
    limits: CallLimits<'_>,
) -> Result<indexmap::IndexMap<String, Vec<Row<'a>>>> {
    let mut groups = indexmap::IndexMap::<String, Vec<Row<'a>>>::new();
    for row in input {
        let label = select(row)?;
        let mut add = |label: &Value<'_>| -> Result<()> {
            limits.charge_copy(&row.0)?;
            limits.charge_copy(&row.1)?;
            groups
                .entry(group_key(label)?)
                .or_default()
                .push(row.clone());
            Ok(())
        };
        if is_collection(&label) {
            for label in &values(&label, limits)? {
                add(label)?;
            }
        } else {
            add(&label)?;
        }
    }
    Ok(groups)
}

fn group_paths<'a>(
    input: &[Row<'a>],
    paths: &[Value<'a>],
    keyed: bool,
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    if paths.len() > 128 {
        return Err(error("group_by accepts up to 128 path levels"));
    }
    let Some((path, rest)) = paths.split_first() else {
        for (key, value) in input {
            limits.charge_copy(key)?;
            limits.charge_copy(value)?;
        }
        return Ok(collection(keyed, input.iter().cloned()));
    };
    let path = key(path)?;
    // Keep original keys across every level, compacting only at the leaves.
    let groups = group_rows(
        input,
        |row| data_get(&row.1, &path, depth, limits).map(|value| value.unwrap_or(Value::Null)),
        limits,
    )?;
    Ok(Value::Map(
        groups
            .into_iter()
            .map(|(k, rows)| Ok((k, group_paths(&rows, rest, keyed, depth, limits)?)))
            .collect::<Result<_>>()?,
    ))
}

fn aggregate<'a>(
    name: &str,
    input: Vec<Row<'a>>,
    args: &mut Args<'a, '_, '_>,
) -> Result<Value<'a>> {
    let mut items = Vec::with_capacity(input.len());
    for row in input {
        let selected = normalized(&args.selector(0, &row)?);
        if !is_null(&selected) {
            items.push(selected);
        }
    }
    let limits = args.1;
    let depth = limits.data_depth();
    let Some(first) = items.first() else {
        return Ok(if name == "sum" {
            Value::Int(0)
        } else {
            Value::Null
        });
    };
    Ok(match name {
        "min" | "max" => {
            let mut best = first;
            for item in &items[1..] {
                let order = compare(item, best, depth, limits)?;
                if name == "min" && order.is_lt() || name == "max" && order.is_gt() {
                    best = item;
                }
            }
            best.clone()
        }
        "mode" => {
            let mut counts: Vec<(Value<'a>, usize)> = Vec::new();
            for item in items {
                let found = any_match(&mut counts, |(value, count)| {
                    if equal(value, &item, depth, limits)? {
                        *count += 1;
                        Ok(true)
                    } else {
                        Ok(false)
                    }
                })?;
                if !found {
                    counts.push((item, 1));
                }
            }
            let top = counts
                .iter()
                .map(|(_, count)| *count)
                .max()
                .unwrap_or_default();
            Value::List(
                counts
                    .into_iter()
                    .filter_map(|(v, n)| (n == top).then_some(v))
                    .collect(),
            )
        }
        "median" => {
            let mut numbers = items;
            super::arrange::stable_sort(&mut numbers, |a, b| compare(a, b, depth, limits))?;
            let mid = numbers.len() / 2;
            if numbers.len() % 2 == 1 {
                numbers.swap_remove(mid)
            } else {
                let a = number(&numbers[mid - 1])?;
                let b = number(&numbers[mid])?;
                Value::Float(a / 2.0 + b / 2.0)
            }
        }
        "sum" if matches!(first, Value::Int(_)) => {
            let total = items.iter().try_fold(0i64, |sum, item| {
                sum.checked_add(integer(item)?)
                    .ok_or_else(|| error("integer collection sum overflow"))
            })?;
            Value::Int(total)
        }
        "sum" | "avg" | "average" => {
            let mut total = 0.0;
            let floating = matches!(first, Value::Float(_));
            for item in &items {
                if floating != matches!(item, Value::Float(_)) {
                    return Err(error(
                        "numeric aggregate requires all integers or all floats",
                    ));
                }
                total += number(item)?;
            }
            Value::Float(if name == "sum" {
                total
            } else {
                total / items.len() as f64
            })
        }
        _ => return Err(error("unknown collection aggregate")),
    })
}

fn number(value: &Value<'_>) -> Result<f64> {
    match value {
        Value::Int(n) => Ok(*n as f64),
        Value::Float(n) => Ok(*n),
        _ => Err(error("numeric aggregate requires numbers")),
    }
}
