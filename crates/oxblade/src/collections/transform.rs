use super::{mutate, support::*};
use crate::{error::Result, value::Value};

pub(super) fn run<'a>(
    name: &str,
    receiver: &Value<'a>,
    args: &mut Args<'a, '_>,
) -> Result<Value<'a>> {
    match name {
        "map" | "transform" | "map_spread" | "map_with_keys" | "map_to_dictionary"
        | "map_to_groups" | "flat_map" | "reduce" | "reduce_with_keys" | "reduce_spread" => {
            args.closure(0)?;
        }
        _ => {}
    }
    let input = rows(receiver)?;
    let keyed = is_map(receiver);
    Ok(match name {
        "all" | "collect" | "to_base" | "to_array" | "json_serialize" => {
            collect_like(receiver, input)?
        }
        "to_json" | "to_pretty_json" => {
            let json = json(receiver, args.1.data_depth())?;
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
                    let mut spread = values(&v)?;
                    spread.push(k.clone());
                    args.call(0, &spread)?
                } else {
                    args.call(0, &[v, k.clone()])?
                };
                out.push((k, item));
            }
            collect_like(receiver, out)?
        }
        "map_with_keys" | "map_to_dictionary" | "map_to_groups" => {
            let mut out = map();
            for (k, v) in input {
                let mapped = args.call(0, &[v, k])?;
                let mut entries = rows(&mapped)?.into_iter();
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
            let limits = args.1;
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
                            data_get(&value, &path, depth).map(|value| value.unwrap_or(Value::Null))
                        })
                        .collect::<Result<_>>()?,
                )
            } else {
                let key_path = key(&key_path)?;
                let mut out = map();
                for (_, v) in input {
                    let item_key = data_get(&v, &key_path, depth)?.unwrap_or(Value::Null);
                    out.insert(
                        group_key(&item_key)?,
                        data_get(&v, &path, depth)?.unwrap_or(Value::Null),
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
                    &values(&args.value(0)?)?,
                    keyed && preserve,
                    args.1.data_depth(),
                )?
            } else {
                group(&input, keyed && preserve, |row| args.selector(0, row))?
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
            let fields = keys(&args.value(0)?)?;
            collect_like(
                receiver,
                input.into_iter().map(|(k, v)| {
                    let fields = fields
                        .iter()
                        .filter_map(|field| get_key(&v, field).map(|v| (field.clone(), v)))
                        .collect();
                    (k, Value::Map(fields))
                }),
            )?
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
                acc = values(&next)?;
            }
            Value::List(acc)
        }
        "pipe" => args.call(0, std::slice::from_ref(receiver))?,
        "pipe_through" => {
            let mut value = receiver.clone();
            for callback in values(&args.value(0)?)? {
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
            let parts = input
                .iter()
                .map(|(_, v)| v.display())
                .collect::<Result<Vec<_>>>()?;
            let out = match parts.split_last() {
                Some((tail, before)) if !before.is_empty() => before.join(&separator) + last + tail,
                Some((tail, _)) => tail.clone(),
                None => String::new(),
            };
            Value::string(out)
        }
        "to_css_classes" | "to_css_styles" => css(name, input)?,
        "query" => query(receiver)?,
        _ => return Err(error("unknown collection transformation")),
    })
}

pub(super) fn css<'a>(name: &str, input: Vec<Row<'a>>) -> Result<Value<'a>> {
    let styles = name == "to_css_styles";
    let mut parts = Vec::new();
    for (k, v) in input {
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
    Ok(Value::string(parts.join(" ")))
}

fn query<'a>(value: &Value<'a>) -> Result<Value<'a>> {
    fn encode(value: &str) -> String {
        use std::fmt::Write;
        let mut output = String::new();
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                output.push(char::from(byte));
            } else {
                let _ = write!(output, "%{byte:02X}");
            }
        }
        output
    }

    fn collect(value: &Value<'_>, path: &str, out: &mut Vec<String>) -> Result<()> {
        if is_collection(value) {
            for (k, v) in rows(value)? {
                let k = key(&k)?;
                let next = if path.is_empty() {
                    k
                } else {
                    format!("{path}[{k}]")
                };
                collect(&v, &next, out)?;
            }
        } else if !is_null(value) {
            let text = match normalized(value) {
                Value::Bool(b) => {
                    if b {
                        "1".into()
                    } else {
                        "0".into()
                    }
                }
                _ => value.display()?,
            };
            out.push(format!("{}={}", encode(path), encode(&text)));
        }
        Ok(())
    }

    let mut parts = Vec::new();
    collect(value, "", &mut parts)?;
    Ok(Value::string(parts.join("&")))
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
) -> Result<Value<'a>> {
    Ok(Value::Map(
        group_rows(input, select)?
            .into_iter()
            .map(|(key, rows)| (key, collection(keyed, rows)))
            .collect(),
    ))
}

fn group_rows<'a>(
    input: &[Row<'a>],
    mut select: impl FnMut(&Row<'a>) -> Result<Value<'a>>,
) -> Result<indexmap::IndexMap<String, Vec<Row<'a>>>> {
    let mut groups = indexmap::IndexMap::<String, Vec<Row<'a>>>::new();
    for row in input {
        let label = select(row)?;
        let mut add = |label: &Value<'_>| -> Result<()> {
            groups
                .entry(group_key(label)?)
                .or_default()
                .push(row.clone());
            Ok(())
        };
        if is_collection(&label) {
            for label in &values(&label)? {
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
) -> Result<Value<'a>> {
    if paths.len() > 128 {
        return Err(error("group_by accepts up to 128 path levels"));
    }
    let Some((path, rest)) = paths.split_first() else {
        return Ok(collection(keyed, input.iter().cloned()));
    };
    let path = key(path)?;
    // Keep original keys across every level, compacting only at the leaves.
    let groups = group_rows(input, |row| {
        data_get(&row.1, &path, depth).map(|value| value.unwrap_or(Value::Null))
    })?;
    Ok(Value::Map(
        groups
            .into_iter()
            .map(|(k, rows)| Ok((k, group_paths(&rows, rest, keyed, depth)?)))
            .collect::<Result<_>>()?,
    ))
}

fn aggregate<'a>(name: &str, input: Vec<Row<'a>>, args: &mut Args<'a, '_>) -> Result<Value<'a>> {
    let mut items = Vec::with_capacity(input.len());
    for row in input {
        let selected = normalized(&args.selector(0, &row)?);
        if !is_null(&selected) {
            items.push(selected);
        }
    }
    let depth = args.1.data_depth();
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
                let order = compare(item, best, depth)?;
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
                    if equal(value, &item, depth)? {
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
            super::arrange::stable_sort(&mut numbers, |a, b| compare(a, b, depth))?;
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
