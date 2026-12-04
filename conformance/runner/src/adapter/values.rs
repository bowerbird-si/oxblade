use oxblade::{
    encode::{ArrayKey, JsonKind, JsonValue},
    error::{Error, ErrorKind, Result},
    formatting,
    value::{Arg, Object, Value, ValueMap},
};
use oxblade_laravel::pagination::{PaginationRuntime, template_value};
use serde_json::{Map, Value as Json};

pub(super) fn fields(
    input: Option<&Map<String, Json>>,
) -> std::result::Result<ValueMap<'_>, String> {
    fields_with(input, None)
}

pub(super) fn fields_with<'a>(
    input: Option<&'a Map<String, Json>>,
    pagination: Option<&'a dyn PaginationRuntime<'a>>,
) -> std::result::Result<ValueMap<'a>, String> {
    input
        .into_iter()
        .flatten()
        .map(|(name, value)| Ok((name.clone(), convert_with(value, pagination)?)))
        .collect()
}

pub(super) fn convert(value: &Json) -> std::result::Result<Value<'_>, String> {
    convert_with(value, None)
}

fn convert_with<'a>(
    value: &'a Json,
    pagination: Option<&'a dyn PaginationRuntime<'a>>,
) -> std::result::Result<Value<'a>, String> {
    let invalid = |tag: &str| format!("invalid {tag} fixture value");
    Ok(match value {
        Json::Array(values) => Value::List(
            values
                .iter()
                .map(|value| convert_with(value, pagination))
                .collect::<std::result::Result<_, _>>()?,
        ),
        Json::Object(map) => {
            if let Some(html) = map.get("$html") {
                Value::html(html.as_str().ok_or_else(|| invalid("HTML"))?)
            } else if let Some(date) = map.get("$date").or_else(|| {
                (map.get("t").and_then(Json::as_str) == Some("date"))
                    .then(|| map.get("v"))
                    .flatten()
            }) {
                let date = date.as_str().ok_or_else(|| invalid("date"))?;
                let clock = super::frozen_clock()?;
                formatting::function_with_clock(
                    "date",
                    vec![Arg::Value(Value::string(date))],
                    &|| clock.clone(),
                )
                .ok_or_else(|| invalid("date"))?
                .map_err(|err| err.to_string())?
            } else if let Some(object) = map.get("$object") {
                let object = object.as_object().ok_or_else(|| invalid("object"))?;
                Value::object(Ordered {
                    object: true,
                    entries: object
                        .iter()
                        .map(|(key, value)| {
                            Ok((
                                Value::string(key.as_str()),
                                convert_with(value, pagination)?,
                            ))
                        })
                        .collect::<std::result::Result<_, String>>()?,
                })
            } else if let Some(collection) = map.get("$collection") {
                convert_with(collection, pagination)?
            } else if let Some(paginator) = map.get("$paginator") {
                let runtime = pagination.ok_or_else(|| invalid("paginator context"))?;
                template_value(paginator, runtime).map_err(|error| error.to_string())?
            } else if let Some(bags) = map.get("$errors") {
                convert_with(bags, pagination)?
            } else {
                match (map.get("t").and_then(Json::as_str), map.get("v")) {
                    (Some("float"), Some(value)) => {
                        let decoded = if let Some(bits) = map.get("bits").and_then(Json::as_str) {
                            f64::from_bits(
                                u64::from_str_radix(bits, 16).map_err(|_| invalid("float bits"))?,
                            )
                        } else {
                            value
                                .as_str()
                                .ok_or_else(|| invalid("float"))?
                                .parse()
                                .map_err(|_| invalid("float"))?
                        };
                        Value::Float(decoded)
                    }
                    (Some("int"), Some(value)) => Value::Int(
                        value
                            .as_str()
                            .ok_or_else(|| invalid("int"))?
                            .parse()
                            .map_err(|_| invalid("int"))?,
                    ),
                    (Some("map"), Some(value)) => {
                        let entries = value.as_array().ok_or_else(|| invalid("ordered map"))?;
                        Value::object(Ordered {
                            object: false,
                            entries: entries
                                .iter()
                                .map(|entry| {
                                    let [key, value] = entry
                                        .as_array()
                                        .map(Vec::as_slice)
                                        .ok_or_else(|| invalid("map entry"))?
                                    else {
                                        return Err(invalid("map entry"));
                                    };
                                    if !key.is_i64() && !key.is_string() {
                                        return Err(invalid("map key"));
                                    }
                                    Ok((
                                        convert_with(key, pagination)?.scalar(),
                                        convert_with(value, pagination)?,
                                    ))
                                })
                                .collect::<std::result::Result<_, _>>()?,
                        })
                    }
                    _ => Value::Map(fields_with(Some(map), pagination)?),
                }
            }
        }
        _ => Value::Json(value),
    })
}

#[derive(Debug)]
struct Ordered<'a> {
    object: bool,
    entries: Vec<(Value<'a>, Value<'a>)>,
}

impl<'a> Object<'a> for Ordered<'a> {
    fn type_name(&self) -> &'static str {
        "map"
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        self.entries.iter().find_map(|(key, value)| {
            (key.display().ok().as_deref() == Some(name)).then(|| value.clone())
        })
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.entries.len() > limit {
            return Err(Error::new(
                ErrorKind::Limit,
                "collection expansion limit exceeded",
                None,
            ));
        }
        Ok(self.entries.clone())
    }

    fn json_kind(&self) -> JsonKind<'_> {
        let entries = Box::new(self.entries.iter().filter_map(|(key, value)| {
            let key = match key {
                Value::Int(key) => ArrayKey::Integer(*key),
                Value::Str(key) => ArrayKey::from(key.as_ref()),
                _ => return None,
            };
            Some((key, value as &dyn JsonValue))
        }));
        if self.object {
            JsonKind::Object(entries)
        } else {
            JsonKind::Array(entries)
        }
    }
}

pub(super) fn register_methods<'a>(data: &mut ValueMap<'a>) {
    for name in ["city", "mission", "user"] {
        if let Some(value) = data.get_mut(name) {
            *value = Value::object(MethodReceiver {
                name,
                data: value.clone(),
            });
        }
    }
}

#[derive(Debug)]
struct MethodReceiver<'a> {
    name: &'static str,
    data: Value<'a>,
}

impl<'a> Object<'a> for MethodReceiver<'a> {
    fn type_name(&self) -> &'static str {
        self.name
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        Some(Ok(match (self.name, name, args.as_slice()) {
            ("city", "score_for", [Arg::Value(key)]) => {
                self.data.field(key.as_str()?).unwrap_or(Value::Null)
            }
            ("mission", "label", []) => self.data.field("name").unwrap_or(Value::Null),
            ("user", "is_admin", []) => self.data.field("admin").unwrap_or(Value::Bool(false)),
            _ => return None,
        }))
    }
}
