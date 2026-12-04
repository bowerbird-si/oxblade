use std::sync::Arc;

use laravel::{context::Context, view::Template};
use oxblade::{
    engine::EnvironmentBuilder,
    error::{Error, ErrorKind, Result},
    value::Value,
};
use serde_json::Value as Json;

use crate::{
    RequestFacts, RouteArguments, engine::BladeEngine, facts::input_at, finder::FinderLoader,
    routing::ROUTE_ALIAS_KEY, trust::data_field,
};

pub(crate) fn fault(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Render, message, None)
}

pub(crate) fn framework<T>(value: laravel::Result<T>) -> Result<T> {
    value.map_err(|error| fault(error.to_string()))
}

pub(crate) fn string<'v>(value: &'v Value<'_>) -> Result<&'v str> {
    value
        .as_str()
        .ok_or_else(|| fault("expected a string argument"))
}

pub(crate) fn owned_json<'a>(value: Json) -> Value<'a> {
    match value {
        Json::Array(values) => Value::List(values.into_iter().map(owned_json).collect()),
        Json::Object(fields) => Value::Map(
            fields
                .into_iter()
                .map(|(key, value)| (key, owned_json(value)))
                .collect(),
        ),
        Json::String(text) => Value::string(text),
        Json::Bool(value) => Value::Bool(value),
        Json::Number(value) => value.as_i64().map_or_else(
            || value.as_f64().map_or(Value::Null, Value::Float),
            Value::Int,
        ),
        Json::Null => Value::Null,
    }
}

fn encode_json(value: &Value<'_>) -> Result<Json> {
    if let Value::Json(value) = value {
        return Ok((*value).clone());
    }
    let text =
        oxblade::encode::json(value, None, None).map_err(|error| fault(error.to_string()))?;
    serde_json::from_str(&text).map_err(|error| fault(error.to_string()))
}

fn context(name: &str) -> Result<()> {
    Context::current()
        .ok_or_else(|| fault(format!("{name} requires a Laravel application context")))?;
    Ok(())
}

pub(crate) fn register<'a>(
    mut builder: EnvironmentBuilder<FinderLoader<'a>>,
    engine: &BladeEngine,
    template: &Template<'_>,
) -> EnvironmentBuilder<FinderLoader<'a>> {
    let layers = template.data_layers();
    let facts = RequestFacts::new(template);
    let auth_user = data_field(layers, &engine.auth_user).cloned();
    let features = data_field(layers, "features").cloned().unwrap_or_default();
    let snapshot = data_field(layers, "abilities").cloned().unwrap_or_default();
    let ability_keys = Arc::clone(&engine.ability_keys);
    let config: Arc<serde_json::Map<String, Json>> = Arc::new(
        engine
            .config
            .iter()
            .map(|(name, read)| (name.clone(), read(template.config())))
            .collect(),
    );
    let saved_input = template
        .session()
        .and_then(|session| session.get::<serde_json::Map<String, Json>>("_old_input"));
    let current_input = template.old_input().cloned();
    let alias = layers
        .request
        .get(ROUTE_ALIAS_KEY)
        .and_then(Json::as_str)
        .map(str::to_owned);
    let routes = Arc::clone(&engine.routes);
    let assets = engine.assets.clone();
    let errors = data_field(layers, "errors").cloned();
    let form_errors = data_field(layers, "form_errors").cloned();
    let token = facts.csrf_token().ok();

    builder = builder
        .authentication(Arc::new(move |args| {
            let selected = match args {
                [] => auth_user.as_ref(),
                [guard] => auth_user
                    .as_ref()
                    .and_then(|user| user.get(guard.as_str().unwrap_or_default())),
                _ => {
                    return Err(fault(
                        "authentication expects zero arguments or a guard name",
                    ));
                }
            };
            if let [guard] = args {
                string(guard)?;
            }
            Ok(Value::Bool(selected.is_some_and(|user| !user.is_null())))
        }))
        .authorization(Arc::new(move |args| {
            let (name, subject) = match args {
                [name] => (string(name)?, None),
                [name, subject] => (string(name)?, Some(subject)),
                _ => return Err(fault("an ability expects a name and optional subject")),
            };
            let key = if let Some(subject) = subject {
                let key = ability_keys.get(name).map_or("id", String::as_str);
                let value = match subject.type_name() {
                    "map" => subject.field(key).ok_or_else(|| {
                        fault(format!(
                            "ability '{name}' needs a subject with route key '{key}'"
                        ))
                    })?,
                    _ => subject.clone(),
                };
                if value.is_null() {
                    return Err(fault(format!("ability '{name}' has a null subject key")));
                }
                value.display()?
            } else {
                String::new()
            };
            framework(crate::ability(&snapshot, name, &key)).map(Value::Bool)
        }))
        .helper(
            "feature",
            unary("feature", move |name| {
                Ok(Value::Bool(
                    features
                        .get(name)
                        .and_then(Json::as_bool)
                        .unwrap_or_default(),
                ))
            }),
        )
        .helper(
            "config",
            unary("config", move |key| {
                config
                    .get(key)
                    .cloned()
                    .map(owned_json)
                    .ok_or_else(|| fault(format!("config key '{key}' is not allowed")))
            }),
        )
        .helper(
            "old",
            Arc::new(move |args| {
                let (path, default) = match args {
                    [path] => (string(path)?, Value::Null),
                    [path, default] => (string(path)?, default.clone()),
                    _ => return Err(fault("old expects a field and optional default")),
                };
                Ok(current_input
                    .as_ref()
                    .and_then(|input| input_at(input, path))
                    .or_else(|| saved_input.as_ref().and_then(|input| input_at(input, path)))
                    .cloned()
                    .map_or(default, owned_json))
            }),
        )
        .helper(
            "error",
            Arc::new(move |args| {
                let (field, errors) = match args {
                    [field] => (string(field)?, errors.as_ref()),
                    [field, bag] => (
                        string(field)?,
                        form_errors
                            .as_ref()
                            .and_then(|bags| bag.as_str().and_then(|bag| bags.get(bag))),
                    ),
                    _ => return Err(fault("error expects a field and optional bag")),
                };
                if let [_, bag] = args {
                    string(bag)?;
                }
                Ok(errors
                    .and_then(|errors| errors.get(field))
                    .and_then(Json::as_array)
                    .and_then(|messages| messages.first())
                    .cloned()
                    .map_or(Value::Null, owned_json))
            }),
        )
        .helper(
            "csrf_token",
            zero("csrf_token", move || {
                token
                    .clone()
                    .map(Value::string)
                    .ok_or_else(|| fault("CSRF requires a session token"))
            }),
        )
        .helper(
            "route_is",
            unary("route_is", move |pattern| {
                Ok(Value::Bool(crate::route_is(alias.as_deref(), pattern)))
            }),
        )
        .helper(
            "route",
            Arc::new(move |args| {
                let (name, params, absolute) = match args {
                    [name] => (name, None, true),
                    [name, params] => (name, Some(params), true),
                    [name, params, flag] => match flag.scalar() {
                        Value::Bool(absolute) => (name, Some(params), absolute),
                        _ => return Err(fault("route absolute flag must be a boolean")),
                    },
                    _ => {
                        return Err(fault(
                            "route expects a name, optional parameters, and optional absolute flag",
                        ));
                    }
                };
                let params = params.map(encode_json).transpose()?.unwrap_or_default();
                let url = match params {
                    Json::Null => routes.route(string(name)?, RouteArguments::None, absolute),
                    Json::Array(items) => {
                        routes.route(string(name)?, RouteArguments::Positional(&items), absolute)
                    }
                    Json::Object(map) => {
                        routes.route(string(name)?, RouteArguments::Named(&map), absolute)
                    }
                    value => routes.route(string(name)?, RouteArguments::One(&value), absolute),
                };
                framework(url).map(Value::string)
            }),
        )
        .helper(
            "url",
            unary("url", |path| framework(crate::url(path)).map(Value::string)),
        )
        .helper(
            "asset",
            unary("asset", move |path| {
                let resolve = assets
                    .as_deref()
                    .map(|resolve| resolve as &dyn Fn(&str) -> String);
                framework(crate::asset(path, resolve)).map(Value::string)
            }),
        )
        .helper(
            "vendor_asset",
            Arc::new(|args| {
                let [namespace, path] = args else {
                    return Err(fault("vendor_asset expects a namespace and a path"));
                };
                context("vendor_asset")?;
                Ok(Value::string(laravel::url::vendor_asset(
                    string(namespace)?,
                    string(path)?,
                )))
            }),
        )
        .helper(
            "vite",
            Arc::new(|args| {
                context("vite")?;
                let entries = match args {
                    [list] if list.type_name() == "list" => list
                        .entries(100_000)?
                        .into_iter()
                        .map(|(_, item)| Ok(string(&item)?.to_owned()))
                        .collect::<Result<Vec<_>>>()?,
                    args => args
                        .iter()
                        .map(|entry| Ok(string(entry)?.to_owned()))
                        .collect::<Result<Vec<_>>>()?,
                };
                Ok(Value::html(laravel::view::vite(entries).into_string()))
            }),
        )
        .helper(
            "vite_react_refresh",
            zero("vite_react_refresh", || {
                context("vite_react_refresh")?;
                Ok(Value::html(
                    laravel::view::vite_react_refresh().into_string(),
                ))
            }),
        )
        .helper(
            "head",
            zero("head", || {
                context("head")?;
                framework(laravel::head::render()).map(|html| Value::html(html.into_string()))
            }),
        )
        .helper(
            "csp_nonce",
            zero("csp_nonce", || {
                context("csp_nonce")?;
                Ok(laravel::view::csp_nonce().map_or(Value::Null, Value::string))
            }),
        )
        .helper("__", Arc::new(translate));

    // The engine is invoked inside a Laravel context by View::render and the mail renderer.
    if Context::current().is_some() {
        builder = builder.clock(Arc::new(laravel::now));
    }
    #[cfg(feature = "mail")]
    {
        builder = builder
            .helper(
                "mail::parse_markdown",
                Arc::new(|args| {
                    let [input] = args else {
                        return Err(fault("mail::parse_markdown expects one slot"));
                    };
                    if !input.is_trusted_html() {
                        return Err(fault(
                            "mail::parse_markdown requires a rendered slot or trusted markup",
                        ));
                    }
                    Ok(Value::html(oxblade_mail::parse_markdown(&input.display()?)))
                }),
            )
            .helper(
                "mail::strip_tags",
                Arc::new(|args| {
                    let [input] = args else {
                        return Err(fault("mail::strip_tags expects one slot"));
                    };
                    Ok(Value::html(oxblade_mail::strip_tags(&input.display()?)))
                }),
            );
    }
    builder
}

fn translate<'a>(args: &[Value<'a>]) -> Result<Value<'a>> {
    let (key, replacements) = match args {
        [key] => (string(key)?, None),
        [key, replacements] => (string(key)?, Some(replacements)),
        _ => {
            return Err(fault(
                "__ expects a translation key and optional replacements",
            ));
        }
    };
    let mut text = match key {
        "pagination.previous" => "&laquo; Previous",
        "pagination.next" => "Next &raquo;",
        key => key,
    }
    .to_owned();
    if let Some(replacements) = replacements {
        for (key, value) in replacements.entries(100_000)? {
            text = text.replace(&format!(":{}", key.display()?), &value.display()?);
        }
    }
    if replacements.is_none()
        && matches!(
            key,
            "pagination.previous" | "pagination.next" | "Showing" | "to" | "of" | "results"
        )
    {
        Ok(Value::html(text))
    } else {
        Ok(Value::string(text))
    }
}

fn unary(
    name: &'static str,
    f: impl Fn(&str) -> Result<Value<'static>> + Send + Sync + 'static,
) -> oxblade::eval::Helper {
    Arc::new(move |args| {
        let [value] = args else {
            return Err(fault(format!("{name} expects one argument")));
        };
        rebind(f(string(value)?)?)
    })
}

fn zero(
    name: &'static str,
    f: impl Fn() -> Result<Value<'static>> + Send + Sync + 'static,
) -> oxblade::eval::Helper {
    Arc::new(move |args| {
        if !args.is_empty() {
            return Err(fault(format!("{name} expects no arguments")));
        }
        rebind(f()?)
    })
}

// Runtime values are invariant because they can contain objects. These helpers return only
// owned JSON and scalar/markup results.
fn rebind<'a>(value: Value<'static>) -> Result<Value<'a>> {
    Ok(match value {
        Value::Null => Value::Null,
        Value::Bool(value) => Value::Bool(value),
        Value::Int(value) => Value::Int(value),
        Value::Float(value) => Value::Float(value),
        Value::Str(value) => Value::string(value.into_owned()),
        Value::Html(value) => Value::html(value.into_owned()),
        Value::List(values) => Value::List(values.into_iter().map(rebind).collect::<Result<_>>()?),
        Value::Map(fields) => Value::Map(
            fields
                .into_iter()
                .map(|(key, value)| Ok((key, rebind(value)?)))
                .collect::<Result<_>>()?,
        ),
        Value::Json(value) => Value::Json(value),
        Value::Object(_) => return Err(fault("helper returned an unexpected engine object")),
    })
}
