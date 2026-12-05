use super::{arrange, method_with_limits, mutate, support::*, transform};
use crate::{
    error::Result,
    library::CallLimits,
    value::{Arg, Value},
};

pub(super) fn run<'a>(
    name: &str,
    receiver: &Value<'a>,
    args: &mut Args<'a, '_, '_>,
) -> Result<Value<'a>> {
    Ok(match name {
        "get" | "arr_get" | "offset_get" | "array" | "boolean" | "float" | "integer" | "string" => {
            let item_key = args.value(0)?;
            let found = if is_null(&item_key) && !matches!(name, "get" | "offset_get") {
                {
                    args.1.charge_copy(receiver)?;
                    Some(receiver.clone())
                }
            } else if matches!(name, "get" | "offset_get") {
                get_key(receiver, &key(&item_key)?, args.1)?
            } else {
                get_path(receiver, &key(&item_key)?, args.1)?
            };
            let value = match found {
                Some(value) => {
                    args.1.charge_copy(&value)?;
                    normalized(&value)
                }
                None => args.default(1)?,
            };
            let valid = match name {
                "array" => is_collection(&value),
                "boolean" => matches!(value, Value::Bool(_)),
                "float" => matches!(value, Value::Float(_)),
                "integer" => matches!(value, Value::Int(_)),
                "string" => matches!(value, Value::Str(_)),
                _ => true,
            };
            if !valid {
                return Err(error(format!("collection item must be a {name}")));
            }
            value
        }
        "value" => {
            let path = key(&args.value(0)?)?;
            let depth = args.1.data_depth();
            let found = rows(receiver, args.1)?
                .iter()
                .find_map(|(_, value)| data_get(value, &path, depth, args.1).transpose())
                .transpose()?;
            match found {
                Some(v) => v,
                None => args.default(1)?,
            }
        }
        "contains_key" | "exists" | "offset_exists" => {
            let item = get_key(receiver, &key(&args.value(0)?)?, args.1)?;
            Value::Bool(item.is_some_and(|v| name != "offset_exists" || !v.is_null()))
        }
        "offset_set" => {
            let mut out = collection(is_map(receiver), rows(receiver, args.1)?);
            let k = args.value(0)?;
            if is_null(&k) {
                mutate::append_values(&mut out, [args.value(1)?], true, args.1)?;
            } else {
                mutate::set_key(&mut out, &key(&k)?, args.value(1)?, args.1)?;
            }
            out
        }
        "offset_unset" => {
            let mut out = collection(is_map(receiver), rows(receiver, args.1)?);
            mutate::remove_key(&mut out, &key(&args.value(0)?)?, args.1)?;
            out
        }
        "has" | "has_all" | "has_any" => has(name, receiver, args, false)?,
        "is_assoc" => Value::Bool(is_map(receiver)),
        "is_list" => Value::Bool(is_list(receiver)),
        "only" | "except" => {
            let requested = args.value(0)?;
            if is_null(&requested) {
                args.1.charge_copy(receiver)?;
                return Ok(receiver.clone());
            }
            let keys: std::collections::HashSet<_> =
                keys(&requested, args.1)?.into_iter().collect();
            let include = name == "only";
            let selected = rows(receiver, args.1)?
                .into_iter()
                .filter(|(k, _)| key(k).is_ok_and(|k| keys.contains(&k) == include));
            collection(is_map(receiver), selected)
        }
        _ => return Err(error("unknown array operation")),
    })
}

fn has<'a>(
    name: &str,
    receiver: &Value<'a>,
    args: &Args<'a, '_, '_>,
    nested: bool,
) -> Result<Value<'a>> {
    let mut requested = Vec::new();
    for i in 0..args.0.len() {
        let v = args.value(i)?;
        if is_null(&v) {
            return Ok(Value::Bool(false));
        }
        requested.extend(keys(&v, args.1)?);
    }
    if nested && requested.is_empty() {
        return Ok(Value::Bool(false));
    }
    let hits = requested.iter().map(|k| {
        if nested {
            get_path(receiver, k, args.1).map(|value| value.is_some())
        } else {
            get_key(receiver, k, args.1).map(|value| value.is_some())
        }
    });
    let any = name == "has_any";
    for hit in hits {
        if hit? == any {
            return Ok(Value::Bool(any));
        }
    }
    Ok(Value::Bool(!any))
}

pub(super) fn function<'a>(
    path: &str,
    args: Vec<Arg<'a, '_>>,
    limits: CallLimits<'_>,
) -> Option<Result<Value<'a>>> {
    if path == "collect" {
        return Some(constructor("make", Args(args, limits)));
    }
    let (namespace, name) = path.split_once("::")?;
    match namespace {
        "collection" => match name {
            "make" | "wrap" | "unwrap" | "empty" | "times" | "range" | "from_json" => {
                Some(constructor(name, Args(args, limits)))
            }
            _ => None,
        },
        "arr" => array_function(name, args, limits),
        _ => None,
    }
}

fn array_function<'a>(
    name: &str,
    args: Vec<Arg<'a, '_>>,
    limits: CallLimits<'_>,
) -> Option<Result<Value<'a>>> {
    let (min, max) = array_arity(name)?;
    if name == "cross_join" && args.is_empty() {
        return Some(Ok(Value::List(vec![Value::List(vec![])])));
    }
    let operands = Args(args, limits);
    if let Err(e) = operands.count(name, min, max) {
        return Some(Err(e));
    }
    let mut args = operands.0;
    let receiver = args.remove(0);
    Some(match receiver {
        Arg::Value(receiver) => run_array(name, receiver, Args(args, limits)),
        Arg::Closure(_) => Err(error("expected a value as the first array argument")),
    })
}

pub(super) fn array_arity(name: &str) -> Option<(usize, usize)> {
    Some(match name {
        "accessible" | "arrayable" | "wrap" | "from" | "to_css_classes" | "to_css_styles"
        | "query" => (1, 1),
        "add" | "set" => (3, 3),
        "get" | "array" | "boolean" | "float" | "integer" | "string" | "pull" | "join"
        | "pluck" | "prepend" => (2, 3),
        "dot" | "first" | "last" => (1, 3),
        "has" | "has_all" | "has_any" | "exists" | "take" | "prepend_keys_with" | "only"
        | "forget" | "except" | "select" | "key_by" | "map" | "map_with_keys" | "map_spread"
        | "where" | "reject" | "partition" | "some" | "every" => (2, 2),
        "except_values" | "only_values" => (2, 3),
        "cross_join" => (0, usize::MAX),
        "push" => (2, usize::MAX),
        "collapse" | "divide" | "undot" | "is_assoc" | "is_list" | "where_not_null" => (1, 1),
        "flatten" | "sole" | "sort" | "sort_desc" | "sort_recursive_desc" => (1, 2),
        "sort_recursive" => (1, 3),
        _ => return None,
    })
}

fn run_array<'a>(name: &str, receiver: Value<'a>, mut args: Args<'a, '_, '_>) -> Result<Value<'a>> {
    match name {
        "accessible" | "arrayable" => Ok(Value::Bool(is_collection(&receiver))),
        "is_list" | "is_assoc" if !is_collection(&receiver) => Ok(Value::Bool(false)),
        "wrap" => Ok(mutate::wrap(receiver)),
        "from" => Ok(collection(is_map(&receiver), rows(&receiver, args.1)?)),
        "to_css_classes" | "to_css_styles" => {
            transform::css(name, rows(&mutate::wrap(receiver), args.1)?, args.1)
        }
        "add" => {
            let mut out = receiver;
            let k = key(&args.value(0)?)?;
            if get_path(&out, &k, args.1)?.is_none_or(|v| is_null(&v)) {
                mutate::set_path(&mut out, &k, args.value(1)?, args.1)?;
            }
            Ok(out)
        }
        "except" | "forget" | "pull" => {
            let mut out = receiver;
            let paths = args.value(0)?;
            if !is_null(&paths) {
                mutate::forget_paths(&mut out, &keys(&paths, args.1)?, args.1)?;
            }
            Ok(out)
        }
        "push" => {
            let mut out = receiver;
            let k = args.value(0)?;
            let k = if is_null(&k) { None } else { Some(key(&k)?) };
            let target = match k.as_deref() {
                Some(k) => get_path(&out, k, args.1)?.unwrap_or_else(|| Value::List(vec![])),
                None => {
                    args.1.charge_copy(&out)?;
                    out.clone()
                }
            };
            let mut target = collection(is_map(&target), rows(&target, args.1)?);
            let values = (1..args.0.len())
                .map(|i| args.value(i))
                .collect::<Result<Vec<_>>>()?;
            mutate::append_values(&mut target, values, true, args.1)?;
            if let Some(k) = k {
                mutate::set_path(&mut out, &k, target, args.1)?;
                Ok(out)
            } else {
                Ok(target)
            }
        }
        "dot" => {
            let prefix = args.value(0)?;
            let prefix = if is_null(&prefix) {
                "".into()
            } else {
                string(&prefix)?
            };
            Ok(Value::Map(arrange::dot(
                &receiver,
                &prefix,
                args.int(1, i64::MAX)?,
                args.1,
            )?))
        }
        "sort" | "sort_desc" => {
            if args.0.is_empty() {
                args.0.push(Arg::Value(Value::Null));
            }
            let name = if name == "sort" {
                "sort_by"
            } else {
                "sort_by_desc"
            };
            arrange::run(name, &receiver, &mut args)
        }
        "where" => super::select::run("where_by", &receiver, &mut args),
        "has" | "has_all" | "has_any" => has(name, &receiver, &args, true),
        "get" if !is_collection(&receiver) => args.default(1),
        "get" => run("arr_get", &receiver, &mut args),
        _ => method_with_limits(name, &receiver, args.0, args.1)
            .unwrap_or_else(|| Err(error("expected a list or map"))),
    }
}

fn constructor<'a>(name: &str, mut args: Args<'a, '_, '_>) -> Result<Value<'a>> {
    let (min, max) = match name {
        "empty" => (0, 0),
        "make" => (0, 1),
        "range" => (2, 3),
        "times" => (1, 2),
        _ => (1, 1),
    };
    args.count(name, min, max)?;
    Ok(match name {
        "make" | "wrap" => mutate::wrap(args.value(0)?),
        "empty" => Value::List(vec![]),
        "unwrap" => args.value(0)?,
        "from_json" => {
            let text = string(&args.value(0)?)?;
            args.1.charge_work(text.len())?;
            let parsed = serde_json::from_str(&text)
                .map_err(|e| error(format!("invalid collection JSON: {e}")))?;
            mutate::wrap(from_json(parsed))
        }
        "times" => {
            let n = arrange::expansion(magnitude(args.int(0, 0)?.max(0)), 1)?;
            args.1.charge_work(n)?;
            let mut out = Vec::with_capacity(n);
            for k in 0..n {
                let v = index(k + 1);
                out.push(if args.has_closure(1) {
                    args.call(1, &[v, index(k)])?
                } else if is_null(&args.value(1)?) {
                    v
                } else {
                    return Err(error("times expects a closure"));
                });
            }
            Value::List(out)
        }
        "range" => {
            let (start, end) = (integer(&args.value(0)?)?, integer(&args.value(1)?)?);
            let step = args.int(2, 1)?;
            if step <= 0 {
                return Err(error("range step must be positive"));
            }
            let distance = start.abs_diff(end) / step as u64;
            let length = usize::try_from(distance)
                .unwrap_or(usize::MAX)
                .saturating_add(1);
            let n = arrange::expansion(length, 1)?;
            args.1.charge_work(n)?;
            let step = if start <= end { step } else { -step };
            let mut out = Vec::with_capacity(n);
            let mut current = start;
            for i in 0..n {
                out.push(Value::Int(current));
                if i + 1 != n {
                    current = current
                        .checked_add(step)
                        .ok_or_else(|| error("collection range overflow"))?;
                }
            }
            Value::List(out)
        }
        _ => return Err(error("unknown collection constructor")),
    })
}
