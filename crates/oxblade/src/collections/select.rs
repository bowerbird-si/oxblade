use super::support::*;
use crate::{error::Result, value::Value};
use serde_json::Value as Json;

pub(super) fn relation<'a>(
    a: &Value<'a>,
    operator: &str,
    b: &Value<'a>,
    depth: usize,
    limits: crate::library::CallLimits<'_>,
) -> Result<bool> {
    Ok(match operator {
        "=" | "==" | "===" => equal(a, b, depth, limits)?,
        "!=" | "!==" | "<>" => !equal(a, b, depth, limits)?,
        "<" => compare(a, b, depth, limits)?.is_lt(),
        ">" => compare(a, b, depth, limits)?.is_gt(),
        "<=" => compare(a, b, depth, limits)?.is_le(),
        ">=" => compare(a, b, depth, limits)?.is_ge(),
        _ => {
            return Err(error(format!(
                "unknown collection comparison operator {operator:?}"
            )));
        }
    })
}

pub(super) fn matches<'a>(name: &str, args: &mut Args<'a, '_, '_>, row: &Row<'a>) -> Result<bool> {
    let (key_value, value) = row;
    let n = args.0.len();
    let limits = args.1;
    let depth = limits.data_depth();
    let call = |args: &mut Args<'a, '_, '_>| boolean(&args.call_pair(0, value, key_value)?);

    match name {
        "filter" | "where_by" => {
            if !args.has_closure(0) {
                Ok(!is_null(value))
            } else {
                call(args)
            }
        }
        "reject" => {
            if args.has_closure(0) {
                Ok(!call(args)?)
            } else if n == 0 {
                Ok(!equal(value, &Value::Bool(true), depth, limits)?)
            } else {
                Ok(!equal(value, &args.value(0)?, depth, limits)?)
            }
        }
        "first" | "last" | "contains_one_item" | "contains_many_items" => {
            if !args.has_closure(0) && is_null(&args.value(0)?) {
                Ok(true)
            } else {
                call(args)
            }
        }
        "where_null" | "where_not_null" => {
            Ok(is_null(&args.selector(0, row)?) == (name == "where_null"))
        }
        "where_in" | "where_in_strict" | "where_not_in" | "where_not_in_strict" => {
            args.bool(2, true)?;
            let target = args.selector(0, row)?;
            let present = any_match(values(&args.value(1)?, limits)?, |v| {
                equal(&v, &target, depth, limits)
            })?;
            Ok(present != name.starts_with("where_not"))
        }
        "where_between" | "where_not_between" => {
            let target = args.selector(0, row)?;
            let bounds = values(&args.value(1)?, limits)?;
            let [lower, upper] = bounds.as_slice() else {
                return Err(error("where_between expects exactly two bounds"));
            };
            let inside = compare(&target, lower, depth, limits)?.is_ge()
                && compare(&target, upper, depth, limits)?.is_le();
            Ok(inside == (name == "where_between"))
        }
        "where_instance_of" => Ok(type_matches(value, &keys(&args.value(0)?, limits)?, true)),
        "search" | "before" | "after" | "take_until" | "take_while" | "skip_until"
        | "skip_while" => {
            args.bool(1, true)?;
            if args.has_closure(0) {
                call(args)
            } else {
                equal(value, &args.value(0)?, depth, limits)
            }
        }
        "contains" | "contains_strict" | "some" | "doesnt_contain" | "doesnt_contain_strict"
            if n == 1 =>
        {
            if args.has_closure(0) {
                call(args)
            } else {
                equal(value, &args.value(0)?, depth, limits)
            }
        }
        _ if n == 0 => Ok(true),
        _ if args.has_closure(0) && n == 1 => call(args),
        _ if n == 1 => boolean(&args.selector(0, row)?),
        _ => {
            let left = args.selector(0, row)?;
            if n == 2 {
                relation(&left, "==", &args.value(1)?, depth, limits)
            } else {
                relation(
                    &left,
                    &string(&args.value(1)?)?,
                    &args.value(2)?,
                    depth,
                    limits,
                )
            }
        }
    }
}

fn type_matches(value: &Value<'_>, allowed: &[String], object_only: bool) -> bool {
    let kind = match normalized(value) {
        Value::Object(object) => object.type_name(),
        _ if object_only => return false,
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::Str(_) => "string",
        Value::Html(_) => "html",
        v if is_list(&v) => "list",
        v if is_map(&v) => "map",
        _ => "json",
    };
    allowed.iter().any(|t| {
        t == kind
            || match kind {
                "list" | "map" => t == "array",
                "int" => t == "i64",
                "float" => t == "f64",
                "null" => t == "None",
                _ => false,
            }
    })
}

fn set_op<'a>(
    name: &str,
    keyed: bool,
    input: Vec<Row<'a>>,
    args: &mut Args<'a, '_, '_>,
) -> Result<Value<'a>> {
    let limits = args.1;
    let other = rows(&args.value(0)?, limits)?;
    let depth = limits.data_depth();
    if name.ends_with("_using") {
        args.closure(1)?;
    }
    let include = name.starts_with("intersect") || name == "only_values";
    let mut out = Vec::new();
    if matches!(name, "only_values" | "except_values") {
        args.bool(1, true)?;
    }
    for (k, v) in input {
        let mut found = false;
        for (ok, ov) in &other {
            let hit = match name {
                "diff_keys" | "intersect_by_keys" => equal(&k, ok, depth, limits)?,
                "diff_keys_using" => same_using(args, &k, ok)?,
                "diff_assoc" | "intersect_assoc" => {
                    equal(&k, ok, depth, limits)? && equal(&v, ov, depth, limits)?
                }
                "diff_assoc_using" | "intersect_assoc_using" => {
                    equal(&v, ov, depth, limits)? && same_using(args, &k, ok)?
                }
                "diff_using" | "intersect_using" => same_using(args, &v, ov)?,
                _ => equal(&v, ov, depth, limits)?,
            };
            if hit {
                found = true;
                break;
            }
        }
        if found == include {
            out.push((k, v));
        }
    }
    Ok(collection(keyed, out))
}

fn same_using<'a>(args: &mut Args<'a, '_, '_>, a: &Value<'a>, b: &Value<'a>) -> Result<bool> {
    Ok(integer(&args.call_pair(1, a, b)?)? == 0)
}

pub(super) fn run<'a>(
    name: &str,
    receiver: &Value<'a>,
    args: &mut Args<'a, '_, '_>,
) -> Result<Value<'a>> {
    let limits = args.1;
    let len = size(receiver);
    match name {
        "len" => return Ok(index(len)),
        "is_empty" => return Ok(Value::Bool(len == 0)),
        "is_not_empty" => return Ok(Value::Bool(len != 0)),
        "contains_one_item" if args.0.is_empty() => return Ok(Value::Bool(len == 1)),
        "contains_many_items" if args.0.is_empty() => return Ok(Value::Bool(len > 1)),
        "first" | "last" if args.0.is_empty() => {
            return Ok(endpoint(receiver, name == "last", limits)?.unwrap_or(Value::Null));
        }

        "where_by" | "percentage" => {
            args.closure(0)?;
        }
        "filter" | "first" | "last" | "contains_one_item" | "contains_many_items"
            if !args.has_closure(0) && !is_null(&args.value(0)?) =>
        {
            return Err(error("expected a collection predicate closure"));
        }
        _ => {}
    }
    if !limits.has_work_limit()
        && matches!(
            receiver,
            Value::List(_) | Value::Json(serde_json::Value::Array(_))
        )
    {
        match name {
            "filter" | "where_by" => return filter_list(receiver, args),
            "where" | "where_strict" if !args.has_closure(0) => {
                return where_list(receiver, args);
            }
            _ => {}
        }
    }
    let mut input = rows(receiver, limits)?;
    let keyed = is_map(receiver);
    match name {
        "ensure" => {
            let types = keys(&args.value(0)?, limits)?;
            for (k, v) in &input {
                if !type_matches(v, &types, false) {
                    return Err(error(format!(
                        "expected one of {} at key {}",
                        types.join(", "),
                        key(k)?
                    )));
                }
            }
            limits.charge_copy(receiver)?;
            return Ok(receiver.clone());
        }
        "first" | "last" | "first_where" | "first_or_fail" => {
            if name == "last" {
                input.reverse();
            }
            for row in input {
                if matches(name, args, &row)? {
                    return Ok(row.1);
                }
            }
            return match name {
                "first_or_fail" => Err(error("collection contains no matching item")),
                "first" | "last" => args.default(1),
                _ => Ok(Value::Null),
            };
        }
        "after" | "before" | "search" => {
            for (i, row) in input.iter().enumerate() {
                if matches(name, args, row)? {
                    return Ok(match name {
                        "search" => row.0.clone(),
                        "after" => input.get(i + 1).map_or(Value::Null, |row| row.1.clone()),
                        _ => i.checked_sub(1).map_or(Value::Null, |i| input[i].1.clone()),
                    });
                }
            }
            return Ok(Value::Null);
        }
        "every"
        | "some"
        | "contains"
        | "contains_strict"
        | "doesnt_contain"
        | "doesnt_contain_strict" => {
            let every = name == "every";
            let negate = name.starts_with("doesnt");
            for row in &input {
                if matches(name, args, row)? != every {
                    return Ok(Value::Bool(!every != negate));
                }
            }
            return Ok(Value::Bool(every != negate));
        }
        "sole" | "has_sole" | "has_many" | "contains_one_item" | "contains_many_items" => {
            let mut found = None;
            let many = matches!(name, "has_many" | "contains_many_items");
            for row in input {
                if matches(name, args, &row)? && found.replace(row.1).is_some() {
                    return if name == "sole" {
                        Err(error("collection contains more than one matching item"))
                    } else {
                        Ok(Value::Bool(many))
                    };
                }
            }
            return if name == "sole" {
                found.ok_or_else(|| error("collection contains no matching item"))
            } else {
                Ok(Value::Bool(!many && found.is_some()))
            };
        }
        "percentage" => {
            let precision = args.int(1, 2)?.clamp(-308, 308) as i32;
            if len == 0 {
                return Ok(Value::Null);
            }
            let mut passed = 0;
            for (k, v) in input {
                if boolean(&args.call(0, &[v, k])?)? {
                    passed += 1;
                }
            }
            let percent = 100.0 * f64::from(passed) / len as f64;
            let scale = 10_f64.powi(precision);
            return Ok(Value::Float(if (percent * scale).is_finite() {
                (percent * scale).round() / scale
            } else {
                percent
            }));
        }
        "partition" => {
            let mut passed = Vec::new();
            let mut failed = Vec::new();
            for row in input {
                if matches(name, args, &row)? {
                    passed.push(row);
                } else {
                    failed.push(row);
                }
            }
            return Ok(Value::List(vec![
                collection(keyed, passed),
                collection(keyed, failed),
            ]));
        }
        n if n.starts_with("diff") || n.starts_with("intersect") || n.ends_with("_values") => {
            return set_op(name, keyed, input, args);
        }
        _ => {}
    }

    let mut selected = Vec::new();
    for row in input {
        if matches(name, args, &row)? {
            selected.push(row);
        }
    }
    Ok(collection(keyed, selected))
}

fn filter_list<'a>(receiver: &Value<'a>, args: &mut Args<'a, '_, '_>) -> Result<Value<'a>> {
    let limits = args.1;
    if let Some(budget) = limits.work {
        receiver.charge_entries_work(budget)?;
    }
    if !args.has_closure(0) {
        return Ok(Value::List(match receiver {
            Value::Json(Json::Array(items)) => items
                .iter()
                .filter(|item| !item.is_null())
                .map(json_scalar)
                .collect(),
            Value::List(items) => items
                .iter()
                .filter(|item| !is_null(item))
                .map(clone_list_item)
                .collect(),
            _ => Vec::new(),
        }));
    }
    let callback = args.closure(0)?;
    let mut pair = [Value::Null, Value::Null];
    match receiver {
        Value::Json(Json::Array(items)) => {
            let mut selected = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let v = json_scalar(item);
                limits.charge_copy(&v)?;
                pair[0] = v;
                pair[1] = Value::Int(i as i64);
                if boolean(&callback.call(&pair)?)? {
                    selected.push(std::mem::replace(&mut pair[0], Value::Null));
                }
            }
            Ok(Value::List(selected))
        }
        Value::List(items) => {
            let mut selected = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let v = clone_list_item(item);
                limits.charge_copy(&v)?;
                pair[0] = v;
                pair[1] = Value::Int(i as i64);
                if boolean(&callback.call(&pair)?)? {
                    selected.push(std::mem::replace(&mut pair[0], Value::Null));
                }
            }
            Ok(Value::List(selected))
        }
        _ => Ok(Value::List(Vec::new())),
    }
}

fn where_list<'a>(receiver: &Value<'a>, args: &Args<'a, '_, '_>) -> Result<Value<'a>> {
    let limits = args.1;
    if let Some(budget) = limits.work {
        receiver.charge_entries_work(budget)?;
    }
    let len = size(receiver);
    if len == 0 {
        return Ok(Value::List(Vec::new()));
    }
    let depth = limits.data_depth();
    let selector_key = args.selector_key(0)?;
    let compiled = selector_key.as_deref().map(CompiledPath::compile);
    let n = args.0.len();
    let (operator, rhs) = if n == 1 {
        (None, Value::Null)
    } else if n == 2 {
        (Some(std::borrow::Cow::Borrowed("==")), args.value(1)?)
    } else {
        (Some(string(&args.value(1)?)?), args.value(2)?)
    };
    let mut selected = Vec::new();
    let mut check_item = |item: Value<'a>| -> Result<()> {
        let left = match &compiled {
            None => {
                limits.charge_copy(&item)?;
                normalized(&item)
            }
            Some(path) => path.get(&item, depth, limits)?.unwrap_or(Value::Null),
        };
        let keep = match &operator {
            None => boolean(&left)?,
            Some(op) => relation(&left, op, &rhs, depth, limits)?,
        };
        if keep {
            selected.push(item);
        }
        Ok(())
    };
    match receiver {
        Value::Json(Json::Array(items)) => {
            for item in items {
                check_item(json_scalar(item))?;
            }
        }
        Value::List(items) => {
            for item in items {
                check_item(clone_list_item(item))?;
            }
        }
        _ => {}
    }
    Ok(Value::List(selected))
}
