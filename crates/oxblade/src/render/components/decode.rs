use serde::{
    Deserializer, Serialize,
    de::Error as _,
    de::{
        DeserializeOwned, Visitor,
        value::{MapAccessDeserializer, MapDeserializer, SeqDeserializer, StrDeserializer},
    },
};

use crate::{
    data_json::{MAX_DEPTH, depth_within as json_depth_within},
    error::{Error, ErrorKind, LimitDiagnostic, Result},
    library::fault,
    shape::TypeDesc,
    value::{Value, ValueMap},
};

pub(super) fn from_value<T: DeserializeOwned>(value: &Value<'_>) -> Result<T> {
    T::deserialize(Input(value, MAX_DEPTH)).map_err(|InputError(error)| {
        if error.kind == ErrorKind::Limit {
            error
        } else {
            fault(format!("invalid {}: {error}", std::any::type_name::<T>()))
        }
    })
}

#[derive(Debug)]
struct InputError(Error);

impl std::fmt::Display for InputError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(out)
    }
}

impl std::error::Error for InputError {}

impl serde::de::Error for InputError {
    fn custom<T: std::fmt::Display>(message: T) -> Self {
        Self(fault(message.to_string()))
    }
}

fn depth_error() -> InputError {
    InputError(LimitDiagnostic::ComponentInputDepth.error(None))
}

struct Input<'a, 'v>(&'a Value<'v>, usize);

impl Input<'_, '_> {
    fn descend(&self) -> std::result::Result<usize, InputError> {
        self.1.checked_sub(1).ok_or_else(depth_error)
    }

    fn json(&self, value: &serde_json::Value) -> std::result::Result<(), InputError> {
        if !json_depth_within(value, self.1) {
            return Err(depth_error());
        }
        Ok(())
    }
}

fn checked_entries<'a>(
    object: &dyn crate::value::Object<'a>,
) -> std::result::Result<Vec<(Value<'a>, Value<'a>)>, InputError> {
    let entries = object.entries(100_000).map_err(InputError)?;
    if entries.iter().all(|(key, value)| {
        key.owned_depth_within(MAX_DEPTH) && value.owned_depth_within(MAX_DEPTH)
    }) {
        return Ok(entries);
    }
    for (key, value) in entries {
        key.discard_deep_owned();
        value.discard_deep_owned();
    }
    Err(depth_error())
}

impl<'de> Deserializer<'de> for Input<'_, 'de> {
    type Error = InputError;

    fn deserialize_any<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, InputError> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(value) => visitor.visit_bool(*value),
            Value::Int(value) => visitor.visit_i64(*value),
            Value::Float(value) => visitor.visit_f64(*value),
            Value::Str(value) | Value::Html(value) => visitor.visit_str(value),
            Value::Json(value) => {
                self.json(value)?;
                value.deserialize_any(visitor).map_err(InputError::custom)
            }
            Value::List(values) => {
                let remaining = self.descend()?;
                visitor.visit_seq(SeqDeserializer::new(
                    values.iter().map(|value| Input(value, remaining)),
                ))
            }
            Value::Map(values) => {
                let remaining = self.descend()?;
                visitor.visit_map(MapDeserializer::new(
                    values
                        .iter()
                        .map(|(key, value)| (key.as_str(), Input(value, remaining))),
                ))
            }
            Value::Object(object) => {
                if let Some(error) = object.json_error() {
                    return Err(InputError(error));
                }
                match object.json_kind() {
                    crate::encode::JsonKind::String(value) => {
                        visitor.visit_str(std::str::from_utf8(value).map_err(InputError::custom)?)
                    }
                    crate::encode::JsonKind::Object(_) => {
                        let remaining = self.descend()?;
                        let entries = checked_entries(object.as_ref())?;
                        let entries = entries
                            .iter()
                            .map(|(key, value)| (Input(key, remaining), Input(value, remaining)));
                        visitor.visit_map(MapDeserializer::new(entries))
                    }
                    crate::encode::JsonKind::Array(_) => {
                        let remaining = self.descend()?;
                        let entries = checked_entries(object.as_ref())?;
                        visitor.visit_seq(SeqDeserializer::new(
                            entries.iter().map(|(_, value)| Input(value, remaining)),
                        ))
                    }
                    _ => Err(InputError::custom(format!(
                        "cannot deserialize {}",
                        object.type_name()
                    ))),
                }
            }
        }
    }

    fn deserialize_option<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, InputError> {
        if self.0.is_null() {
            visitor.visit_none()
        } else {
            visitor.visit_some(Input(self.0, self.descend()?))
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> std::result::Result<V::Value, InputError> {
        visitor.visit_newtype_struct(Input(self.0, self.descend()?))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> std::result::Result<V::Value, InputError> {
        if let Value::Json(value) = self.0 {
            self.json(value)?;
            return value
                .deserialize_enum(name, variants, visitor)
                .map_err(InputError::custom);
        }
        match self.0 {
            Value::Str(value) => visitor.visit_enum(StrDeserializer::new(value)),
            Value::Map(values) => {
                let remaining = self.descend()?;
                MapAccessDeserializer::new(MapDeserializer::new(
                    values
                        .iter()
                        .map(|(key, value)| (key.as_str(), Input(value, remaining))),
                ))
                .deserialize_enum(name, variants, visitor)
            }
            Value::Object(object) if object.native_map_len().is_some() => {
                if let Some(error) = object.json_error() {
                    return Err(InputError(error));
                }
                let remaining = self.descend()?;
                let entries = checked_entries(object.as_ref())?;
                MapAccessDeserializer::new(MapDeserializer::new(
                    entries
                        .iter()
                        .map(|(key, value)| (Input(key, remaining), Input(value, remaining))),
                ))
                .deserialize_enum(name, variants, visitor)
            }
            _ => Err(InputError::custom(
                "expected an enum name or externally tagged map",
            )),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
        byte_buf unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

impl<'de> serde::de::IntoDeserializer<'de, InputError> for Input<'_, 'de> {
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
    let json = crate::data_json::serialize_model(&value, false)?.value;
    if std::any::type_name::<T>() == std::any::type_name::<crate::shape::Html>()
        && let serde_json::Value::String(text) = json
    {
        return Ok(Value::html(text));
    }
    from_json(&json)
}

pub(super) fn serialize_tree<'a, T: Serialize + ?Sized>(
    value: &T,
) -> Result<(serde_json::Value, Value<'a>)> {
    let tree = crate::data_json::serialize_model(value, true)?;
    let html_pointers: std::collections::HashSet<&str> = tree
        .provenance
        .iter()
        .map(|(pointer, _)| pointer.as_str())
        .collect();
    let converted = if html_pointers.is_empty() {
        from_json(&tree.value)?
    } else {
        from_json_with_html(&tree.value, "", &html_pointers)?
    };
    Ok((tree.value, converted))
}

fn from_json<'a>(value: &serde_json::Value) -> Result<Value<'a>> {
    use serde_json::Value as Json;
    Ok(match value {
        Json::Null => Value::Null,
        Json::Bool(value) => Value::Bool(*value),
        Json::Number(value) if value.is_i64() => Value::Int(value.as_i64().unwrap_or_default()),
        Json::Number(value) if value.is_f64() => Value::Float(value.as_f64().unwrap_or_default()),
        Json::Number(_) => {
            return Err(fault(
                "component return value exceeds the Blade integer range",
            ));
        }
        Json::String(text) => Value::string(text.clone()),
        Json::Array(values) => Value::List(values.iter().map(from_json).collect::<Result<_>>()?),
        Json::Object(values) => Value::Map(
            values
                .iter()
                .map(|(name, value)| Ok((name.clone(), from_json(value)?)))
                .collect::<Result<ValueMap<'a>>>()?,
        ),
    })
}

fn from_json_with_html<'a>(
    value: &serde_json::Value,
    pointer: &str,
    html_pointers: &std::collections::HashSet<&str>,
) -> Result<Value<'a>> {
    use serde_json::Value as Json;
    Ok(match value {
        Json::Null => Value::Null,
        Json::Bool(value) => Value::Bool(*value),
        Json::Number(value) if value.is_i64() => Value::Int(value.as_i64().unwrap_or_default()),
        Json::Number(value) if value.is_f64() => Value::Float(value.as_f64().unwrap_or_default()),
        Json::Number(_) => {
            return Err(fault(
                "component return value exceeds the Blade integer range",
            ));
        }
        Json::String(text) => {
            if html_pointers.contains(pointer) {
                Value::html(text.clone())
            } else {
                Value::string(text.clone())
            }
        }
        Json::Array(values) => Value::List(
            values
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    let child = format!("{pointer}/{index}");
                    from_json_with_html(value, &child, html_pointers)
                })
                .collect::<Result<_>>()?,
        ),
        Json::Object(values) => Value::Map(
            values
                .iter()
                .map(|(name, value)| {
                    let child = format!("{pointer}/{}", crate::data_json::pointer_segment(name));
                    Ok((
                        name.clone(),
                        from_json_with_html(value, &child, html_pointers)?,
                    ))
                })
                .collect::<Result<ValueMap<'a>>>()?,
        ),
    })
}
