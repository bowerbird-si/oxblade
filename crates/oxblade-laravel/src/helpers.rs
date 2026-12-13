use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use laravel::{config::Config, context::Context};
use oxblade::{
    engine::{EnvironmentBuilder, RenderBudget, RequestContext},
    error::{Error, ErrorKind, LimitDiagnostic, Result},
    value::{Arg, Object, Value},
};
use serde_json::{Map, Value as Json};

use crate::{
    RouteAliases, RouteArguments,
    engine::BladeEngine,
    facts::input_at,
    finder::FinderLoader,
    routing::ROUTE_ALIAS_KEY,
    trust::{Layers, data_field},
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
        crate::input::validate(value)?;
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

#[derive(Clone, Default)]
pub(crate) struct HelperFacts {
    user: Option<Json>,
    abilities: Option<Json>,
    global_abilities: BTreeMap<String, bool>,
    reject_empty_subject: bool,
    features: Option<Json>,
    route_alias: Option<String>,
    errors: Option<Json>,
    form_errors: Option<Json>,
    current_input: Option<Arc<Map<String, Json>>>,
    saved_input: Option<Arc<Map<String, Json>>>,
    token: Option<String>,
}

impl HelperFacts {
    pub(crate) fn route_alias(&self) -> Option<&str> {
        self.route_alias.as_deref()
    }

    pub(crate) fn from_view(
        layers: Layers<'_>,
        auth_key: &str,
        old_input: Option<&Map<String, Json>>,
        saved_input: Option<Arc<Map<String, Json>>>,
        token: Option<String>,
    ) -> Self {
        Self {
            user: data_field(layers, auth_key).cloned(),
            abilities: data_field(layers, "abilities").cloned(),
            features: data_field(layers, "features").cloned(),
            route_alias: layers
                .request
                .get(ROUTE_ALIAS_KEY)
                .and_then(Json::as_str)
                .map(str::to_owned),
            errors: data_field(layers, "errors").cloned(),
            form_errors: data_field(layers, "form_errors").cloned(),
            current_input: old_input.cloned().map(Arc::new),
            saved_input,
            token,
            ..Self::default()
        }
    }

    pub(crate) fn view_facts(&self, request: &RequestContext<'_>) -> ForwardedViewFacts {
        let as_json = |value: Option<&Value<'_>>| match value {
            Some(Value::Json(json)) => Some((**json).clone()),
            _ => None,
        };
        ForwardedViewFacts {
            abilities: self.abilities.clone(),
            current_input: self.current_input.clone(),
            features: self.features.clone(),
            context_features: as_json(request.context.get("features")),
            route_alias: self.route_alias.clone(),
            context_route_alias: as_json(request.context.get(ROUTE_ALIAS_KEY)),
            errors: self.errors.clone(),
            named_default: self
                .form_errors
                .as_ref()
                .and_then(|bags| bags.get("default"))
                .cloned(),
            projected_default: as_json(request.errors.get("default")),
        }
    }

    pub(crate) fn from_request(
        request: &RequestContext<'_>,
        budget: &RenderBudget,
    ) -> Result<Self> {
        let request_json = |value: &Value<'_>| request_json(value, budget);
        let view = request
            .context_attachment::<ForwardedViewFacts>()
            .or_else(|| {
                request
                    .budget
                    .as_ref()?
                    .region_facts::<ForwardedViewFacts>()
            });
        let token = request
            .session
            .get("_token")
            .and_then(Value::as_str)
            .map(|token| copy_str(token, budget))
            .transpose()?;
        let saved_input = match request
            .session
            .get("_old_input")
            .map(request_json)
            .transpose()?
        {
            Some(Json::Object(fields)) => Some(Arc::new(fields)),
            _ => None,
        };
        let current_input = if request.old_input.is_empty() {
            view.and_then(|view| view.current_input.clone())
        } else {
            Some(Arc::new(facts_map(&request.old_input, budget)?))
        };
        let abilities = match request.context_attachment::<crate::Abilities>() {
            Some(abilities) => {
                abilities.charge_snapshot(budget)?;
                Some(serde_json::to_value(abilities).map_err(|error| fault(error.to_string()))?)
            }
            None => copy_fact(view.and_then(|view| view.abilities.as_ref()), budget)?,
        };
        let features = request
            .context
            .get("features")
            .map(request_json)
            .transpose()?;
        let features = match view {
            Some(view) if view.context_features == features => {
                copy_fact(view.features.as_ref(), budget)?
            }
            _ => features,
        };
        let route_alias = request
            .context
            .get(ROUTE_ALIAS_KEY)
            .map(request_json)
            .transpose()?;
        let route_alias = match view {
            Some(view) if view.context_route_alias == route_alias => view.route_alias.as_deref(),
            _ => route_alias.as_ref().and_then(Json::as_str),
        }
        .map(|alias| copy_str(alias, budget))
        .transpose()?;

        // The public bag map projects the unnamed and named default onto one
        // key. Recover their distinct view values only if that key is unchanged.
        let mut bags = facts_map(&request.errors, budget)?;
        let errors = match view {
            Some(view) if view.projected_default.as_ref() == bags.get("default") => {
                if let Some(named) = copy_fact(view.named_default.as_ref(), budget)? {
                    bags.insert("default".into(), named);
                } else {
                    bags.remove("default");
                }
                copy_fact(view.errors.as_ref(), budget)?
            }
            _ => copy_fact(bags.get("default"), budget)?,
        };
        Ok(Self {
            user: request.user.as_ref().map(request_json).transpose()?,
            abilities,
            global_abilities: request
                .abilities
                .iter()
                .map(|(name, allowed)| {
                    budget.charge_work(1)?;
                    Ok((copy_str(name, budget)?, *allowed))
                })
                .collect::<Result<_>>()?,
            reject_empty_subject: true,
            features,
            route_alias,
            errors,
            form_errors: (!bags.is_empty()).then_some(Json::Object(bags)),
            current_input,
            saved_input,
            token,
        })
    }
}

// These are view facts the legacy public request maps cannot represent
// separately. In particular this carries no copy of session flash or user.
pub(crate) struct ForwardedViewFacts {
    abilities: Option<Json>,
    current_input: Option<Arc<Map<String, Json>>>,
    features: Option<Json>,
    context_features: Option<Json>,
    route_alias: Option<String>,
    context_route_alias: Option<Json>,
    errors: Option<Json>,
    named_default: Option<Json>,
    projected_default: Option<Json>,
}

fn copy_str(text: &str, budget: &RenderBudget) -> Result<String> {
    budget.charge_work(text.len())?;
    Ok(text.to_owned())
}

fn copy_fact(value: Option<&Json>, budget: &RenderBudget) -> Result<Option<Json>> {
    value
        .map(|value| {
            crate::input::charge_json_copy(value, budget)?;
            Ok(value.clone())
        })
        .transpose()
}

fn facts_map(
    fields: &oxblade::value::ValueMap<'_>,
    budget: &RenderBudget,
) -> Result<Map<String, Json>> {
    fields
        .iter()
        .map(|(key, value)| Ok((copy_str(key, budget)?, request_json(value, budget)?)))
        .collect()
}

fn request_json(value: &Value<'_>, budget: &RenderBudget) -> Result<Json> {
    if let Value::Json(value) = value {
        crate::input::charge_json_copy(value, budget)?;
        return Ok((*value).clone());
    }
    let text = oxblade::encode::json_with_work(value, budget).map_err(|error| match error {
        oxblade::encode::EncodeError::WorkLimit => LimitDiagnostic::Work.error(None),
        _ => fault(error.to_string()),
    })?;
    budget.charge_work(text.len())?;
    serde_json::from_str(&text)
        .map_err(|error| fault(error.to_string()))
        .and_then(crate::input::check_owned)
}

pub(crate) fn prepared_facts(facts: &OnceLock<HelperFacts>) -> Result<&HelperFacts> {
    facts
        .get()
        .ok_or_else(|| fault("Blade helper facts are not prepared"))
}

pub(crate) fn register<'a>(
    mut builder: EnvironmentBuilder<FinderLoader<'a>>,
    engine: &BladeEngine,
    config: &Config,
    facts: &Arc<OnceLock<HelperFacts>>,
    #[cfg(feature = "mail")] mail: crate::finder::MailFormat,
) -> EnvironmentBuilder<FinderLoader<'a>> {
    let auth_user = Arc::clone(facts);
    let guard_snapshot = Arc::clone(facts);
    let feature_facts = Arc::clone(facts);
    let policy_facts = Arc::clone(facts);
    let route_facts = Arc::clone(facts);
    let input_facts = Arc::clone(facts);
    let token_facts = Arc::clone(facts);
    let error_facts = Arc::clone(facts);
    let ability_keys = Arc::clone(&engine.ability_keys);
    let config: Arc<BTreeMap<String, Result<Json>>> = Arc::new(
        engine
            .config
            .iter()
            .map(|(name, read)| (name.clone(), crate::input::check_owned(read(config))))
            .collect(),
    );
    let routes = Arc::clone(&engine.routes);
    let assets = engine.assets.clone();

    builder = builder
        .authentication(Arc::new(move |args| {
            let user = guard_user(prepared_facts(&auth_user)?.user.as_ref(), args)?;
            Ok(Value::Bool(user.is_some()))
        }))
        .helper(
            "auth",
            Arc::new(move |args| {
                let user = guard_user(prepared_facts(&guard_snapshot)?.user.as_ref(), args)?;
                Ok(Value::object(Auth(user.cloned())))
            }),
        )
        .authorization(Arc::new(move |args| {
            let facts = prepared_facts(&policy_facts)?;
            let snapshot = facts.abilities.as_ref().unwrap_or(&Json::Null);
            let (name, subject) = match args {
                [name] => (string(name)?, None),
                [name, subject] => (string(name)?, Some(subject)),
                _ => return Err(fault("an ability expects a name and optional subject")),
            };
            let key = if let Some(subject) = subject {
                let key = ability_keys.get(name).map_or("id", String::as_str);
                let value = match subject.type_name() {
                    "map" => subject
                        .field(key)
                        .ok_or_else(|| fault("ability subject is missing its route key"))?,
                    _ => subject.clone(),
                };
                if value.is_null() {
                    return Err(fault("ability subject has a null route key"));
                }
                value.display()?
            } else {
                // Global facts never enter the subject map, even for an
                // application whose model uses an empty route key.
                if let Some(allowed) = facts.global_abilities.get(name) {
                    return Ok(Value::Bool(*allowed));
                }
                return framework(crate::ability(snapshot, name, "")).map(Value::Bool);
            };
            if facts.reject_empty_subject && key.is_empty() {
                return Ok(Value::Bool(false));
            }
            framework(crate::ability(snapshot, name, &key)).map(Value::Bool)
        }))
        .helper(
            "feature",
            unary("feature", move |name| {
                Ok(Value::Bool(
                    prepared_facts(&feature_facts)?
                        .features
                        .as_ref()
                        .and_then(|features| features.get(name))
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
                    .ok_or_else(|| fault("config key is not allowed"))?
                    .map(owned_json)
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
                let facts = prepared_facts(&input_facts)?;
                let value = facts
                    .current_input
                    .as_ref()
                    .and_then(|input| input_at(input, path))
                    .or_else(|| {
                        facts
                            .saved_input
                            .as_ref()
                            .and_then(|input| input_at(input, path))
                    });
                if let Some(value) = value {
                    crate::input::validate(value)?;
                    Ok(owned_json(value.clone()))
                } else {
                    Ok(default)
                }
            }),
        )
        .helper(
            "error",
            Arc::new(move |args| {
                let facts = prepared_facts(&error_facts)?;
                let (field, errors) = match args {
                    [field] => (string(field)?, facts.errors.as_ref()),
                    [field, bag] => (
                        string(field)?,
                        facts
                            .form_errors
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
                prepared_facts(&token_facts)?
                    .token
                    .clone()
                    .map(Value::string)
                    .ok_or_else(|| fault("CSRF requires a session token"))
            }),
        )
        .helper(
            "route_is",
            unary("route_is", move |pattern| {
                Ok(Value::Bool(crate::route_is(
                    prepared_facts(&route_facts)?.route_alias.as_deref(),
                    pattern,
                )))
            }),
        )
        .helper(
            "route",
            route_helper("route", Arc::clone(&routes), RouteAliases::route),
        )
        .helper(
            "action",
            route_helper("action", routes, RouteAliases::action),
        )
        .helper(
            "secure_url",
            Arc::new(|args| {
                let (path, segments) = match args {
                    [path] => (string(path)?, Vec::new()),
                    [path, segments] => {
                        let segments = if matches!(segments.type_name(), "list" | "map") {
                            segments
                                .entries(100_000)?
                                .into_iter()
                                .map(|(_, item)| url_segment(&item))
                                .collect::<Result<_>>()?
                        } else {
                            vec![url_segment(segments)?]
                        };
                        (string(path)?, segments)
                    }
                    _ => {
                        return Err(fault(
                            "secure_url expects a path and optional path parameters",
                        ));
                    }
                };
                framework(crate::secure_url(path, &segments)).map(Value::string)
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
        .helper("vite", Arc::new(vite))
        .helper("@vite", Arc::new(vite_directive))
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
        );

    // The engine is invoked inside a Laravel context by View::render and the mail renderer.
    #[cfg(feature = "format")]
    if Context::current().is_some() {
        builder = builder.clock(Arc::new(laravel::now));
    }
    #[cfg(feature = "mail")]
    {
        builder = builder.helper(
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
        );
        builder = builder.helper(
            "mail::strip_tags",
            Arc::new(move |args| {
                let [input] = args else {
                    return Err(fault("mail::strip_tags expects one slot"));
                };
                let text = oxblade_mail::strip_tags(&input.display()?);
                Ok(if mail == crate::finder::MailFormat::Text {
                    Value::html(text)
                } else {
                    Value::string(text)
                })
            }),
        );
    }
    builder
}

fn guard_user<'a>(snapshot: Option<&'a Json>, args: &[Value<'_>]) -> Result<Option<&'a Json>> {
    let user = match args {
        [] => snapshot,
        [guard] => {
            let guard = string(guard)?;
            snapshot.and_then(|user| user.get(guard))
        }
        _ => {
            return Err(fault(
                "authentication expects zero arguments or a guard name",
            ));
        }
    };
    Ok(user.filter(|user| !user.is_null()))
}

#[derive(Debug)]
struct Auth(Option<Json>);

impl<'a> Object<'a> for Auth {
    fn type_name(&self) -> &'static str {
        "authentication snapshot"
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        if !args.is_empty() {
            return Some(Err(fault(
                "authentication snapshot methods accept no arguments",
            )));
        }
        Some(Ok(match name {
            "user" => self.0.clone().map_or(Value::Null, owned_json),
            "id" => self
                .0
                .as_ref()
                .and_then(|user| user.get("id"))
                .cloned()
                .map_or(Value::Null, owned_json),
            "check" => Value::Bool(self.0.is_some()),
            "guest" => Value::Bool(self.0.is_none()),
            _ => return None,
        }))
    }
}

type UrlGenerator = fn(&RouteAliases, &str, RouteArguments<'_>, bool) -> laravel::Result<String>;

fn route_helper(
    name: &'static str,
    routes: Arc<RouteAliases>,
    generate: UrlGenerator,
) -> oxblade::eval::Helper {
    Arc::new(move |args| {
        let (key, params, absolute) = match args {
            [key] => (key, None, true),
            [key, params] => (key, Some(params), true),
            [key, params, flag] => match flag.scalar() {
                Value::Bool(absolute) => (key, Some(params), absolute),
                _ => return Err(fault(format!("{name} absolute flag must be a boolean"))),
            },
            _ => {
                return Err(fault(format!(
                    "{name} expects a name, optional parameters, and optional absolute flag"
                )));
            }
        };
        let key = string(key)?;
        let params = params.map(encode_json).transpose()?.unwrap_or_default();
        let args = match &params {
            Json::Null => RouteArguments::None,
            Json::Array(items) => RouteArguments::Positional(items),
            Json::Object(map) => RouteArguments::Named(map),
            value => RouteArguments::One(value),
        };
        framework(generate(&routes, key, args, absolute)).map(Value::string)
    })
}

fn url_segment(value: &Value<'_>) -> Result<String> {
    match value.type_name() {
        "list" | "map" => Err(fault("URL path parameters must be scalar")),
        _ => value.display(),
    }
}

fn vite_entries(entries: &Value<'_>) -> Result<Vec<String>> {
    if entries.type_name() == "list" {
        entries
            .entries(100_000)?
            .into_iter()
            .map(|(_, item)| string(&item).map(str::to_owned))
            .collect()
    } else {
        Ok(vec![string(entries)?.to_owned()])
    }
}

fn vite_directive<'a>(args: &[Value<'a>]) -> Result<Value<'a>> {
    let (entries, directory) = match args {
        [entries] => (entries, None),
        [entries, directory] if directory.is_null() => (entries, None),
        [entries, directory] => (entries, Some(string(directory)?)),
        _ => {
            return Err(fault(
                "vite expects an entry or list and an optional build directory",
            ));
        }
    };
    vite_html(vite_entries(entries)?, directory).map(Value::html)
}

fn vite<'a>(args: &[Value<'a>]) -> Result<Value<'a>> {
    if matches!(args, [entries, ..] if entries.type_name() == "list") {
        return vite_directive(args);
    }
    let entries = args
        .iter()
        .map(|entry| string(entry).map(str::to_owned))
        .collect::<Result<_>>()?;
    vite_html(entries, None).map(Value::html)
}

fn vite_html(entries: Vec<String>, directory: Option<&str>) -> Result<String> {
    context("vite")?;
    let Some(directory) = directory else {
        return Ok(laravel::view::vite(entries).into_string());
    };
    let directory = directory.trim_matches('/');
    if directory
        .split('/')
        .any(|part| matches!(part, "." | "..") || part.contains(['\\', ':', '\0']))
    {
        return Err(fault(
            "Vite build directory must be relative to the public directory",
        ));
    }
    let config = laravel::config();
    let mut assets = vite::Vite::with_public_dir(config.app.public_path(""))
        .watch(config.app.debug)
        .build_dir(directory);
    if let Some(nonce) = laravel::view::csp_nonce() {
        assets = assets.csp_nonce(nonce);
    }
    if config.app.debug && assets.is_running_hot() {
        // Hot tags do not use the build directory. Use the framework's reload integration.
        return Ok(laravel::view::vite(entries).into_string());
    }
    Ok(assets.tags(entries))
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
