use crate::{
    attributes::{AttributeBag, AttributeValue, Attributes},
    encode::{JsonKind, JsonValue},
    error::Result,
    library::{boolean, fault, key, string},
    value::{Arg, Object, Value},
};

use super::super::directives::css_value;

#[derive(Clone, Debug)]
pub(super) struct Bag(pub(super) AttributeBag);

impl Bag {
    pub(super) fn extract<'b>(value: &'b Value<'_>) -> Option<&'b AttributeBag> {
        let Value::Object(object) = value else {
            return None;
        };
        object.as_any()?.downcast_ref::<Self>().map(|bag| &bag.0)
    }
}

#[derive(Debug)]
struct Prepend(AttributeValue);

impl Object<'_> for Prepend {
    fn type_name(&self) -> &'static str {
        "prepended attribute"
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

impl<'a> Object<'a> for Bag {
    fn type_name(&self) -> &'static str {
        "attribute bag"
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn display(&self) -> Result<String> {
        self.0.to_html().map_err(|err| fault(err.to_string()))
    }
    fn is_trusted_html(&self) -> bool {
        true
    }
    fn json_kind(&self) -> JsonKind<'_> {
        self.0.json_kind()
    }
    fn field(&self, name: &str) -> Option<Value<'a>> {
        self.0.get(name).map(value_from_attribute)
    }

    fn call(&self, args: &[Value<'a>]) -> Option<Result<Value<'a>>> {
        Some((|| {
            let [value] = args else {
                return Err(fault("attribute bag invocation requires a map"));
            };
            let AttributeValue::Array(defaults) = attribute_value(value)? else {
                return Err(fault("attribute bag invocation requires a map"));
            };
            self.0
                .invoke(&defaults)
                .map(Value::html)
                .map_err(|error| fault(error.to_string()))
        })())
    }

    fn method(&self, name: &str, mut args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        let mut method = || {
            Ok(match (name, args.as_mut_slice()) {
                ("class" | "style", [Arg::Value(items)]) => {
                    let css = css_value(items, name == "class")?;
                    let defaults = [(name.to_owned(), AttributeValue::Text(css))].into();
                    Value::object(Self(
                        self.0
                            .merge(&defaults, true)
                            .map_err(|err| fault(err.to_string()))?,
                    ))
                }
                ("merge", [Arg::Value(defaults), rest @ ..]) => {
                    let AttributeValue::Array(defaults) = attribute_value(defaults)? else {
                        return Err(fault("merge requires a map"));
                    };
                    let escape = match rest {
                        [] => true,
                        [Arg::Value(value)] => boolean(value)?,
                        _ => return Err(fault("merge accepts a map and an optional escape flag")),
                    };
                    Value::object(Self(
                        self.0
                            .merge(&defaults, escape)
                            .map_err(|err| fault(err.to_string()))?,
                    ))
                }
                (
                    "only"
                    | "except"
                    | "only_props"
                    | "except_props"
                    | "where_starts_with"
                    | "where_doesnt_start_with"
                    | "that_start_with"
                    | "has"
                    | "has_any"
                    | "missing",
                    [Arg::Value(names)],
                ) => {
                    let keys = if let Some(one) = names.as_str() {
                        vec![one.to_owned()]
                    } else {
                        names
                            .entries(100_000)?
                            .into_iter()
                            .map(|(_, name)| string(&name).map(str::to_owned))
                            .collect::<Result<Vec<_>>>()?
                    };
                    let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
                    let bag = match name {
                        "only" => self.0.only(&keys),
                        "except" => self.0.except(&keys),
                        "only_props" => self.0.only_props(&keys),
                        "except_props" => self.0.except_props(&keys),
                        "where_starts_with" | "that_start_with" => self.0.where_starts_with(&keys),
                        "where_doesnt_start_with" => self.0.where_doesnt_start_with(&keys),
                        "has" => return Ok(Value::Bool(self.0.has(&keys))),
                        "has_any" => return Ok(Value::Bool(self.0.has_any(&keys))),
                        _ => return Ok(Value::Bool(self.0.missing(&keys))),
                    };
                    Value::object(Self(bag))
                }
                ("get", [Arg::Value(field), rest @ ..]) => self
                    .0
                    .get(string(field)?)
                    .map_or_else(|| default(rest), |value| Ok(value_from_attribute(value)))?,
                ("first", rest) => self
                    .0
                    .first()
                    .map_or_else(|| default(rest), |value| Ok(value_from_attribute(value)))?,
                ("prepends", [Arg::Value(value)]) => {
                    Value::object(Prepend(self.0.prepends(attribute_value(value)?)))
                }
                ("is_empty" | "is_not_empty", []) => {
                    let empty = self.0.is_empty().map_err(|err| fault(err.to_string()))?;
                    Value::Bool(empty == (name == "is_empty"))
                }
                ("to_html", []) => Value::html(self.display()?),
                ("get_attributes" | "all" | "to_array", []) => {
                    value_from_attribute(&AttributeValue::Array(self.0.to_array()))
                }
                ("when" | "unless", [Arg::Value(test), Arg::Closure(callback)]) => {
                    let matched = boolean(test)? == (name == "when");
                    let bag = Value::object(self.clone());
                    if matched {
                        let value = callback.call(&[bag.clone(), test.clone()])?;
                        if !value.is_null() {
                            return Ok(value);
                        }
                    }
                    bag
                }
                ("when" | "unless", [Arg::Value(test), Arg::Closure(yes), Arg::Closure(no)]) => {
                    let matched = boolean(test)? == (name == "when");
                    let bag = Value::object(self.clone());
                    let callback = if matched { yes } else { no };
                    let value = callback.call(&[bag.clone(), test.clone()])?;
                    if value.is_null() { bag } else { value }
                }
                ("filter", [Arg::Closure(callback)]) => {
                    let mut filtered = Attributes::new();
                    for (field, value) in &self.0 {
                        if boolean(
                            &callback.call(&[
                                value_from_attribute(value),
                                Value::string(field.clone()),
                            ])?,
                        )? {
                            filtered.insert(field.clone(), value.clone());
                        }
                    }
                    Value::object(Self(AttributeBag::new(filtered)))
                }
                _ => return Err(fault(format!("invalid attribute bag method `{name}`"))),
            })
        };
        Some(method())
    }
}

fn default<'a>(args: &[Arg<'a, '_>]) -> Result<Value<'a>> {
    match args {
        [] => Ok(Value::Null),
        [Arg::Value(value)] => Ok(value.clone()),
        _ => Err(fault("expected an optional default value")),
    }
}

pub(super) fn attribute_value(value: &Value<'_>) -> Result<AttributeValue> {
    Ok(match value.scalar() {
        Value::Null => AttributeValue::Null,
        Value::Bool(value) => AttributeValue::Bool(value),
        Value::Int(value) => AttributeValue::Integer(value),
        Value::Float(value) => AttributeValue::Float(value),
        Value::Str(value) => AttributeValue::Text(value.into_owned()),
        Value::Html(value) => AttributeValue::Html(value.into_owned()),
        Value::Object(ref object) => {
            if let Some(value) = object
                .as_any()
                .and_then(|obj| obj.downcast_ref::<Prepend>())
            {
                value.0.clone()
            } else if object.is_trusted_html() {
                AttributeValue::Html(object.display()?)
            } else if matches!(object.json_kind(), JsonKind::Object(_) | JsonKind::Array(_)) {
                attribute_array(value)?
            } else {
                AttributeValue::Stringable(object.display()?)
            }
        }
        _ => attribute_array(value)?,
    })
}

fn attribute_array(value: &Value<'_>) -> Result<AttributeValue> {
    let attributes = value
        .entries(100_000)?
        .into_iter()
        .map(|(field, value)| Ok((key(&field)?, attribute_value(&value)?)))
        .collect::<Result<_>>()?;
    Ok(AttributeValue::Array(attributes))
}

pub(super) fn value_from_attribute<'a>(value: &AttributeValue) -> Value<'a> {
    match value {
        AttributeValue::Null => Value::Null,
        AttributeValue::Bool(value) => Value::Bool(*value),
        AttributeValue::Integer(value) => Value::Int(*value),
        AttributeValue::Float(value) => Value::Float(*value),
        AttributeValue::Text(value)
        | AttributeValue::Stringable(value)
        | AttributeValue::Escapable { text: value, .. } => Value::string(value.clone()),
        AttributeValue::Html(value) => Value::html(value.clone()),
        AttributeValue::Prepended(_) => Value::object(Prepend(value.clone())),
        AttributeValue::Array(values) => Value::Map(
            values
                .iter()
                .map(|(key, value)| (key.clone(), value_from_attribute(value)))
                .collect(),
        ),
    }
}
