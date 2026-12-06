use oxblade::{
    engine::RenderBudget,
    error::{Error, ErrorKind, Result},
};
use serde_json::{Map, Value};

use oxblade::data_json::MAX_DEPTH as MAX_JSON_DEPTH;

enum Children<'a> {
    List(std::slice::Iter<'a, Value>),
    Map(serde_json::map::Iter<'a>),
}

impl<'a> Iterator for Children<'a> {
    type Item = (Option<&'a str>, &'a Value);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::List(items) => items.next().map(|value| (None, value)),
            Self::Map(fields) => fields
                .next()
                .map(|(key, value)| (Some(key.as_str()), value)),
        }
    }
}

pub(crate) fn validate_map(fields: &Map<String, Value>) -> Result<()> {
    for value in fields.values() {
        validate(value)?;
    }
    Ok(())
}

pub(crate) fn validate(value: &Value) -> Result<()> {
    walk(value, None)
}

pub(crate) fn charge_json_copy(value: &Value, budget: &RenderBudget) -> Result<()> {
    walk(value, Some(budget))
}

// Walk one child at a time so both depth validation and metering can reject
// an input before cloning it or allocating a work stack as wide as the input.
fn walk(value: &Value, budget: Option<&RenderBudget>) -> Result<()> {
    let mut path: Vec<Children<'_>> = Vec::new();
    let mut next = Some((None::<&str>, value));
    loop {
        if let Some((key, value)) = next {
            if let Some(budget) = budget {
                budget.charge_work(1)?;
                if let Some(key) = key {
                    budget.charge_work(key.len())?;
                }
                if let Some(text) = value.as_str() {
                    budget.charge_work(text.len())?;
                }
            }
            let children = match value {
                Value::Array(values) => Some(Children::List(values.iter())),
                Value::Object(fields) => Some(Children::Map(fields.iter())),
                _ => None,
            };
            if let Some(children) = children {
                if path.len() == MAX_JSON_DEPTH {
                    return Err(Error::new(
                        ErrorKind::Limit,
                        "adapter JSON data depth limit exceeded",
                        None,
                    ));
                }
                path.push(children);
            }
        }
        next = None;
        while let Some(children) = path.last_mut() {
            next = children.next();
            if next.is_some() {
                break;
            }
            path.pop();
        }
        if next.is_none() {
            return Ok(());
        }
    }
}

fn discard(value: Value) {
    // Drop nested values one at a time. Moving every sibling to a work stack
    // would allocate another collection the size of the rejected input.
    let mut path: Vec<Box<dyn Iterator<Item = Value>>> = Vec::new();
    let mut next = Some(value);
    loop {
        match next.take() {
            Some(Value::Array(values)) => path.push(Box::new(values.into_iter())),
            Some(Value::Object(fields)) => path.push(Box::new(fields.into_values())),
            _ => {}
        }
        while let Some(children) = path.last_mut() {
            next = children.next();
            if next.is_some() {
                break;
            }
            path.pop();
        }
        if next.is_none() {
            return;
        }
    }
}

pub(crate) fn check_owned(value: Value) -> Result<Value> {
    if let Err(error) = validate(&value) {
        discard(value);
        return Err(error);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_and_cleans_up_deep_owned_input_without_recursion() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                for depth in [0, 1, 16, 64, 128, 129, 256, 20_000] {
                    let mut value = Value::Null;
                    for level in 0..depth {
                        value = if level % 2 == 0 {
                            Value::Array(vec![value])
                        } else {
                            Value::Object(Map::from_iter([("child".to_owned(), value)]))
                        };
                    }
                    assert_eq!(check_owned(value).is_ok(), depth <= MAX_JSON_DEPTH);
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
