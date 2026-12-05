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

pub(super) fn first_message<'a>(
    bags: &ValueMap<'a>,
    bag: &str,
    name: &str,
    limits: CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    bags.get(bag)
        .and_then(|bag| field(bag, name))
        .map_or(Ok(None), |value| first(&value, limits))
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
                ("has" | "first" | "get", [Arg::Value(name_arg)]) => {
                    let name_arg = string(name_arg)?;
                    limits.charge_work(name_arg.len())?;
                    let field = bag.and_then(|bag| field(bag, name_arg));
                    match name {
                        "has" => Value::Bool(field.as_deref().map_or(Ok(0), count)? != 0),
                        "first" => field
                            .as_deref()
                            .map_or(Ok(None), |value| first(value, limits))?
                            .unwrap_or_else(|| Value::string("")),
                        _ => {
                            if let Some(field) = field {
                                visit(&field, collect)?;
                            }
                            Value::List(messages)
                        }
                    }
                }
                ("any", []) => {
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
                    Value::Bool(any)
                }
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
