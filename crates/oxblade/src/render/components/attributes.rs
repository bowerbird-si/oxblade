use crate::{
    attributes::{AttributeBag, AttributeValue, Attributes, sanitize_component_attribute},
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
            let defaults = match args {
                [] => Attributes::new(),
                [value] => attribute_map(value)?,
                _ => return Err(fault("attribute bag invocation accepts an optional map")),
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
                ("merge", []) => Value::object(Self(
                    self.0
                        .merge(&Attributes::new(), true)
                        .map_err(|error| fault(error.to_string()))?,
                )),
                ("merge", [Arg::Value(defaults), rest @ ..]) => {
                    let defaults = attribute_map(defaults)?;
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
                    if names.is_null() && matches!(name, "only" | "except") {
                        return Ok(Value::object(self.clone()));
                    }
                    let keys = if matches!(name, "only_props" | "except_props")
                        && names.type_name() == "map"
                    {
                        names
                            .entries(100_000)?
                            .into_iter()
                            .map(|(key, _)| string(&key).map(str::to_owned))
                            .collect::<Result<Vec<_>>>()?
                    } else {
                        attribute_keys(names)?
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
                ("get", [Arg::Value(field), rest @ ..]) => read(self.0.get(string(field)?), rest)?,
                ("first", rest) => read(self.0.first(), rest)?,
                ("offset_exists", [Arg::Value(field)]) => {
                    Value::Bool(self.0.offset_exists(string(field)?))
                }
                ("offset_get", [Arg::Value(field)]) => {
                    read(self.0.offset_get(string(field)?), &mut [])?
                }
                ("set_attributes", [Arg::Value(value)]) => {
                    Value::object(Self(replacement_bag(value)?))
                }
                ("offset_set", [Arg::Value(field), Arg::Value(value)]) => {
                    let mut bag = self.0.clone();
                    bag.offset_set(
                        attribute_name(string(field)?)?,
                        sanitize_component_attribute(attribute_value(value)?),
                    );
                    Value::object(Self(bag))
                }
                ("offset_unset", [Arg::Value(field)]) => {
                    let mut bag = self.0.clone();
                    bag.offset_unset(string(field)?);
                    Value::object(Self(bag))
                }
                ("prepends", [Arg::Value(value)]) => {
                    Value::object(Prepend(self.0.prepends(attribute_value(value)?)))
                }
                ("is_empty" | "is_not_empty", []) => {
                    let empty = self.0.is_empty().map_err(|err| fault(err.to_string()))?;
                    Value::Bool(empty == (name == "is_empty"))
                }
                ("to_html", []) => Value::html(self.display()?),
                ("get_attributes" | "all" | "to_array" | "json_serialize" | "get_iterator", []) => {
                    attributes_map(self.0.all())
                }
                ("all", [Arg::Value(keys)]) => {
                    if keys.is_null() {
                        return Ok(attributes_map(self.0.all()));
                    }
                    let keys = attribute_keys(keys)?;
                    let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
                    attributes_map(&self.0.all_for(&keys))
                }
                ("when" | "unless", [condition, Arg::Closure(yes), rest @ ..]) => {
                    let bag = Value::object(self.clone());
                    let test = match condition {
                        Arg::Value(value) => value.clone(),
                        Arg::Closure(predicate) => predicate.call(std::slice::from_ref(&bag))?,
                    };
                    let callback = match (boolean(&test)? == (name == "when"), rest) {
                        (true, [] | [Arg::Closure(_)]) => Some(yes),
                        (false, [Arg::Closure(no)]) => Some(no),
                        (false, []) => None,
                        _ => {
                            return Err(fault(
                                "when and unless accept an optional fallback closure",
                            ));
                        }
                    };
                    if let Some(callback) = callback {
                        let value = callback.call(&[bag.clone(), test])?;
                        if !value.is_null() {
                            return Ok(value);
                        }
                    }
                    bag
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

fn read<'a>(value: Option<&AttributeValue>, args: &mut [Arg<'a, '_>]) -> Result<Value<'a>> {
    match (value, args) {
        (Some(value), [] | [_]) => Ok(value_from_attribute(value)),
        (None, []) => Ok(Value::Null),
        (None, [Arg::Value(value)]) => Ok(value.clone()),
        (None, [Arg::Closure(fallback)]) => fallback.call(&[]),
        _ => Err(fault("expected an optional default value")),
    }
}

fn attribute_keys(value: &Value<'_>) -> Result<Vec<String>> {
    if let Some(key) = value.as_str() {
        return Ok(vec![key.to_owned()]);
    }
    value
        .entries(100_000)?
        .into_iter()
        .map(|(_, key)| string(&key).map(str::to_owned))
        .collect()
}

fn attribute_map(value: &Value<'_>) -> Result<Attributes> {
    if !matches!(value.type_name(), "map" | "list") {
        return Err(fault("expected an attribute map"));
    }
    match attribute_array(value)? {
        AttributeValue::Array(values) => Ok(values),
        _ => Err(fault("expected an attribute map")),
    }
}

fn attributes_map<'a>(values: &Attributes) -> Value<'a> {
    Value::Map(
        values
            .iter()
            .map(|(key, value)| (key.clone(), value_from_attribute(value)))
            .collect(),
    )
}

fn attribute_name(name: &str) -> Result<&str> {
    if name.is_empty()
        || name.bytes().any(|byte| {
            byte.is_ascii_control() || byte.is_ascii_whitespace() || b"/=\"'<>".contains(&byte)
        })
    {
        return Err(fault("invalid attribute name"));
    }
    Ok(name)
}

fn replacement_bag(value: &Value<'_>) -> Result<AttributeBag> {
    let parent = value.field("attributes");
    let parent = parent.as_ref().and_then(Bag::extract);
    let mut attributes = Attributes::new();
    if !matches!(value.type_name(), "map" | "list") {
        return Err(fault("expected an attribute map"));
    }
    for (field, value) in value.entries(100_000)? {
        let field = key(&field)?;
        if field == "attributes" && parent.is_some() {
            continue;
        }
        attribute_name(&field)?;
        attributes.insert(
            field,
            sanitize_component_attribute(attribute_value(&value)?),
        );
    }
    if let Some(parent) = parent {
        parent
            .merge(&attributes, false)
            .map_err(|error| fault(error.to_string()))
    } else {
        Ok(AttributeBag::new(attributes))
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
