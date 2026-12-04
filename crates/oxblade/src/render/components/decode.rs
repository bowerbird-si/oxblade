use serde::{
    Deserializer, Serialize,
    de::{
        DeserializeOwned, Error as _, Visitor,
        value::{Error, MapAccessDeserializer, MapDeserializer, SeqDeserializer, StrDeserializer},
    },
};

use crate::{
    error::Result,
    library::fault,
    shape::TypeDesc,
    value::{Value, ValueMap},
};

pub(super) fn from_value<T: DeserializeOwned>(value: &Value<'_>) -> Result<T> {
    if !within_depth(value, 128) {
        return Err(crate::error::Error::new(
            crate::error::ErrorKind::Limit,
            "component or method input depth limit exceeded",
            None,
        ));
    }
    T::deserialize(Input(value))
        .map_err(|error| fault(format!("invalid {}: {error}", std::any::type_name::<T>())))
}

fn within_depth(value: &Value<'_>, depth: usize) -> bool {
    fn json(value: &serde_json::Value, depth: usize) -> bool {
        match value {
            serde_json::Value::Array(items) => {
                depth > 0 && items.iter().all(|item| json(item, depth - 1))
            }
            serde_json::Value::Object(items) => {
                depth > 0 && items.values().all(|item| json(item, depth - 1))
            }
            _ => true,
        }
    }
    match value {
        Value::Json(value) => json(value, depth),
        Value::List(items) => depth > 0 && items.iter().all(|item| within_depth(item, depth - 1)),
        Value::Map(items) => depth > 0 && items.values().all(|item| within_depth(item, depth - 1)),
        _ => true,
    }
}

struct Input<'a, 'v>(&'a Value<'v>);

impl<'de> Deserializer<'de> for Input<'_, 'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, Error> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(value) => visitor.visit_bool(*value),
            Value::Int(value) => visitor.visit_i64(*value),
            Value::Float(value) => visitor.visit_f64(*value),
            Value::Str(value) | Value::Html(value) => visitor.visit_str(value),
            Value::Json(value) => value.deserialize_any(visitor).map_err(Error::custom),
            Value::List(values) => {
                visitor.visit_seq(SeqDeserializer::new(values.iter().map(Input)))
            }
            Value::Map(values) => visitor.visit_map(MapDeserializer::new(
                values
                    .iter()
                    .map(|(key, value)| (key.as_str(), Input(value))),
            )),
            Value::Object(object) => match object.json_kind() {
                crate::encode::JsonKind::String(value) => {
                    visitor.visit_str(std::str::from_utf8(value).map_err(Error::custom)?)
                }
                crate::encode::JsonKind::Object(_) => {
                    let entries = object.entries(100_000).map_err(Error::custom)?;
                    let entries = entries
                        .iter()
                        .map(|(key, value)| (Input(key), Input(value)));
                    visitor.visit_map(MapDeserializer::new(entries))
                }
                crate::encode::JsonKind::Array(_) => {
                    let entries = object.entries(100_000).map_err(Error::custom)?;
                    visitor.visit_seq(SeqDeserializer::new(
                        entries.iter().map(|(_, value)| Input(value)),
                    ))
                }
                _ => Err(Error::custom(format!(
                    "cannot deserialize {}",
                    object.type_name()
                ))),
            },
        }
    }

    fn deserialize_option<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, Error> {
        if self.0.is_null() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> std::result::Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> std::result::Result<V::Value, Error> {
        if let Value::Json(value) = self.0 {
            return value
                .deserialize_enum(name, variants, visitor)
                .map_err(Error::custom);
        }
        match self.0 {
            Value::Str(value) => visitor.visit_enum(StrDeserializer::new(value)),
            Value::Map(values) => MapAccessDeserializer::new(MapDeserializer::new(
                values
                    .iter()
                    .map(|(key, value)| (key.as_str(), Input(value))),
            ))
            .deserialize_enum(name, variants, visitor),
            _ => Err(Error::custom(
                "expected an enum name or externally tagged map",
            )),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
        byte_buf unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

impl<'de> serde::de::IntoDeserializer<'de, Error> for Input<'_, 'de> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

pub(super) fn coerce_shape<'a>(value: Value<'a>, ty: &TypeDesc) -> Value<'a> {
    let Some(text) = value.as_str() else {
        return value;
    };
    match ty {
        TypeDesc::Int => text.parse().map(Value::Int).unwrap_or(value),
        TypeDesc::Float => text.parse().map(Value::Float).unwrap_or(value),
        TypeDesc::Bool => parse_bool(text).map(Value::Bool).unwrap_or(value),
        TypeDesc::Option(ty) | TypeDesc::Display { ty, .. } => coerce_shape(value, ty),
        _ => value,
    }
}

pub(super) fn coerce_declared<'a>(value: Value<'a>, ty: Option<&str>) -> Result<Value<'a>> {
    let Some(text) = value.as_str() else {
        return Ok(value);
    };
    let Some(ty) = ty else { return Ok(value) };
    let ty = ty.trim();
    if let Some(inner) = ty
        .strip_prefix("Option<")
        .and_then(|ty| ty.strip_suffix('>'))
    {
        return coerce_declared(value, Some(inner));
    }
    let invalid = || fault(format!("invalid literal `{text}` for prop type `{ty}`"));
    macro_rules! integer {
        ($int:ty) => {
            Value::Int(
                text.parse::<$int>()
                    .ok()
                    .and_then(|n| i64::try_from(n).ok())
                    .ok_or_else(invalid)?,
            )
        };
    }
    Ok(match ty {
        "bool" => Value::Bool(parse_bool(text).ok_or_else(invalid)?),
        "i8" => integer!(i8),
        "i16" => integer!(i16),
        "i32" => integer!(i32),
        "i64" | "i128" | "isize" => Value::Int(text.parse().map_err(|_| invalid())?),
        "u8" => integer!(u8),
        "u16" => integer!(u16),
        "u32" => integer!(u32),
        "u64" | "u128" | "usize" => integer!(u64),
        "f32" => Value::Float(f64::from(text.parse::<f32>().map_err(|_| invalid())?)),
        "f64" => Value::Float(text.parse().map_err(|_| invalid())?),
        _ => value,
    })
}

fn parse_bool(text: &str) -> Option<bool> {
    match text {
        "true" | "1" => Some(true),
        "false" | "0" | "" => Some(false),
        _ => None,
    }
}

pub(super) fn serialize_value<'a, T: Serialize>(value: T) -> Result<Value<'a>> {
    let json = serde_json::to_value(value).map_err(|error| fault(error.to_string()))?;
    if std::any::type_name::<T>() == std::any::type_name::<crate::shape::Html>()
        && let serde_json::Value::String(text) = json
    {
        return Ok(Value::html(text));
    }
    from_json(json)
}

fn from_json<'a>(value: serde_json::Value) -> Result<Value<'a>> {
    use serde_json::Value as Json;
    Ok(match value {
        Json::Null => Value::Null,
        Json::Bool(value) => Value::Bool(value),
        Json::Number(value) if value.is_i64() => Value::Int(value.as_i64().unwrap_or_default()),
        Json::Number(value) if value.is_f64() => Value::Float(value.as_f64().unwrap_or_default()),
        Json::Number(_) => {
            return Err(fault(
                "component return value exceeds the Blade integer range",
            ));
        }
        Json::String(text) => Value::string(text),
        Json::Array(values) => {
            Value::List(values.into_iter().map(from_json).collect::<Result<_>>()?)
        }
        Json::Object(values) => Value::Map(
            values
                .into_iter()
                .map(|(name, value)| Ok((name, from_json(value)?)))
                .collect::<Result<ValueMap<'a>>>()?,
        ),
    })
}
