use std::sync::Arc;

use oxblade::{
    encode::e,
    engine::EnvironmentBuilder,
    error::{Error, ErrorKind, Result},
    loader::Loader,
    region::Registration,
    value::{Arg, Object, Value},
};
use serde_json::{Map, Value as Json};

pub(super) fn request_url(setup: &Map<String, Json>) -> &str {
    setup
        .get("url")
        .and_then(Json::as_str)
        .unwrap_or("https://example.test/places")
}

pub(super) fn configure<L: Loader>(
    builder: EnvironmentBuilder<L>,
    setup: &Map<String, Json>,
    use_dictionary: bool,
) -> Result<EnvironmentBuilder<L>> {
    let request_url = request_url(setup);
    let origin = request_url
        .split_once("://")
        .map_or(request_url, |(scheme, rest)| {
            let host_len = rest.find('/').unwrap_or(rest.len());
            &request_url[..scheme.len() + 3 + host_len]
        })
        .to_owned();
    let route_origin = origin.clone();
    let url_origin = origin.clone();
    let vite_origin = origin.clone();
    let builder = if setup.get("register").and_then(Json::as_str) == Some("wp23-urls") {
        register_url_parity(builder, &origin, setup.get("user"))
    } else {
        builder
    };
    let hot = setup.get("vite").and_then(Json::as_str) == Some("hot");
    let builder = if setup.get("register").and_then(Json::as_str) == Some("extensions") {
        register_extensions(builder)?
    } else {
        builder
    };
    let builder = if !use_dictionary {
        builder
            .helper(
                "__",
                Arc::new(|args| {
                    translate(arg_string(args.first())?, args.get(1)).map(Value::string)
                }),
            )
            .helper(
                "trans_choice",
                Arc::new(|args| plural(args).map(Value::string)),
            )
    } else {
        builder
    };
    Ok(builder
        .alias_include("row", "fixtureRow")?
        .directive("money", "{{ number_format({0}, 2) }} €")?
        .condition("weekend", |day: &str| matches!(day, "Sat" | "Sun"))?
        .service(
            "crate::money::ExchangeRates",
            Arc::new(|_| Ok(Value::object(ExchangeRates))),
        )
        .helper("crate::support::icon_map::tint", Arc::new(icon_tint))
        .helper("icon_tint", Arc::new(icon_tint))
        .helper(
            "url",
            Arc::new(move |args| Ok(Value::string(url(&url_origin, arg_string(args.first())?)))),
        )
        .helper(
            "asset",
            Arc::new(move |args| Ok(Value::string(url(&origin, arg_string(args.first())?)))),
        )
        .helper(
            "route",
            Arc::new(move |args| route(&route_origin, args).map(Value::string)),
        )
        .helper(
            "vite",
            Arc::new(move |args| vite(hot, &vite_origin, args).map(Value::html)),
        )
        .helper(
            "vite_react_refresh",
            Arc::new(move |_| Ok(Value::html(if hot { refresh() } else { String::new() }))),
        ))
}

fn register_url_parity<L: Loader>(
    builder: EnvironmentBuilder<L>,
    origin: &str,
    user: Option<&Json>,
) -> EnvironmentBuilder<L> {
    let action_origin = origin.to_owned();
    let secure_origin = origin.replacen("http://", "https://", 1);
    let id = user.and_then(|user| user.get("id")).and_then(Json::as_i64);
    builder
        .helper(
            "action",
            Arc::new(move |args| route(&action_origin, args).map(Value::string)),
        )
        .helper(
            "auth",
            Arc::new(move |_| Ok(Value::object(FixtureAuth(id)))),
        )
        .helper(
            "secure_url",
            Arc::new(move |args| {
                let path = arg_string(args.first())?;
                if path.starts_with("http://") || path.starts_with("https://") {
                    return Ok(Value::string(path.to_owned()));
                }
                let (path, query) = path
                    .split_once('?')
                    .map_or((path, None), |(path, query)| (path, Some(query)));
                let mut url = url(&secure_origin, path);
                if let Some(segments) = args.get(1) {
                    for (_, segment) in segments.entries(128)? {
                        url.push('/');
                        url.push_str(&url_encode(&segment.display()?));
                    }
                }
                if let Some(query) = query {
                    url.push('?');
                    url.push_str(query);
                }
                Ok(Value::string(url))
            }),
        )
}

#[derive(Debug)]
struct FixtureAuth(Option<i64>);

impl<'a> Object<'a> for FixtureAuth {
    fn type_name(&self) -> &'static str {
        "fixture authentication snapshot"
    }

    fn method(&self, name: &str, _: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        match name {
            "id" => Some(Ok(self.0.map_or(Value::Null, Value::Int))),
            "check" => Some(Ok(Value::Bool(self.0.is_some()))),
            _ => None,
        }
    }
}

#[derive(serde::Serialize, oxblade::Shape)]
struct Created {
    label: &'static str,
}

#[derive(serde::Serialize, oxblade::Shape)]
struct Composed {
    label: String,
    #[shape(display = "amount")]
    amount: i64,
}

fn register_extensions<L: Loader>(builder: EnvironmentBuilder<L>) -> Result<EnvironmentBuilder<L>> {
    Ok(builder
        .directive("pair", "{{ {0} }}:{{ {1} }}")?
        .directive_fn("badge", |args, out, _| {
            out.raw("<b>")?;
            out.escaped(args.string(0)?)?;
            out.raw("</b>")
        })?
        .prepare_source(|source| source.replace("WP14_ORIGINAL", "WP14_PREPARED"))
        .precompiler(|source| source.replace("WP14_PREPARED", "WP14_COMPILED"))
        .echo_source(Registration::new("fixture.echo", "1"), |source| {
            // The migration CLI wraps the untyped variable in `php::echo`.
            let rewritten = matches!(source.trim(), "echo_source" | "php::echo(echo_source)");
            Ok(rewritten.then(|| "'ECHO_SOURCE_REWRITTEN'".to_owned()))
        })
        .stringable("amount", |value| {
            format!("<{}>", value.display().unwrap_or_default())
        })
        .creator(["widgets.*"], |_| Created { label: "created" })
        .composer(["widgets.*"], |view| Composed {
            label: format!(
                "{} and composed",
                view.get("label")
                    .and_then(|label| label.as_str().map(str::to_owned))
                    .unwrap_or_default()
            ),
            amount: 100,
        }))
}

fn error(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Render, message, None)
}

fn arg_string<'a>(value: Option<&'a Value<'_>>) -> Result<&'a str> {
    value
        .and_then(Value::as_str)
        .ok_or_else(|| error("expected a string argument"))
}

fn url(origin: &str, path: &str) -> String {
    if path.starts_with("https://") || path.starts_with("http://") {
        path.to_owned()
    } else {
        format!("{origin}/{}", path.trim_start_matches('/'))
    }
}

fn route(origin: &str, args: &[Value<'_>]) -> Result<String> {
    let name = arg_string(args.first())?;
    let pattern = match name {
        "home" => "/",
        "libraries.index" => "/libraries",
        "libraries.country" => "/libraries/{country}",
        "places.show" => "/places/{country}/{city}",
        "feedback.edit" => "/feedback/{review}/edit",
        "destination" => "/destination",
        _ => return Err(error(format!("unknown fixture route `{name}`"))),
    };
    let mut params = match args.get(1) {
        Some(params) if matches!(params.type_name(), "list" | "map") => params.entries(128)?,
        Some(param) => vec![(Value::Int(0), param.clone())],
        None => Vec::new(),
    };
    let mut path = String::new();
    for (index, segment) in pattern.split('/').enumerate() {
        if index > 0 {
            path.push('/');
        }
        if let Some(field) = segment
            .strip_prefix('{')
            .and_then(|field| field.strip_suffix('}'))
        {
            let index = params
                .iter()
                .position(|(key, _)| key.as_str() == Some(field))
                .or_else(|| {
                    params
                        .iter()
                        .position(|(key, _)| matches!(key.scalar(), Value::Int(_)))
                })
                .ok_or_else(|| error(format!("route parameter `{field}` is missing")))?;
            path.push_str(&url_encode(&params.remove(index).1.display()?));
        } else {
            path.push_str(segment);
        }
    }
    let mut first = true;
    for (key, value) in params {
        if value.is_null() {
            continue;
        }
        path.push(if first { '?' } else { '&' });
        first = false;
        path.push_str(&url_encode(&key.display()?));
        path.push('=');
        path.push_str(&url_encode(&value.display()?));
    }
    if matches!(args.get(2).map(Value::scalar), Some(Value::Bool(false))) {
        return Ok(path);
    }
    let root = path
        .strip_prefix('/')
        .filter(|rest| rest.is_empty() || rest.starts_with('?'));
    Ok(root.map_or_else(|| url(origin, &path), |query| format!("{origin}{query}")))
}

fn url_encode(text: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            result.push(char::from(byte));
        } else {
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

fn translate(text: &str, params: Option<&Value<'_>>) -> Result<String> {
    let mut translated = text.to_owned();
    if let Some(params) = params {
        for (field, value) in params.entries(128)? {
            let field = field.display()?;
            let value = value.display()?;
            translated =
                translated.replace(&format!(":{}", field.to_uppercase()), &value.to_uppercase());
            let upper_first = |text: &str| {
                let mut chars = text.chars();
                chars
                    .next()
                    .map(|ch| format!("{}{}", ch.to_uppercase(), chars.as_str()))
                    .unwrap_or_default()
            };
            translated =
                translated.replace(&format!(":{}", upper_first(&field)), &upper_first(&value));
            translated = translated.replace(&format!(":{field}"), &value);
        }
    }
    Ok(translated)
}

fn plural(args: &[Value<'_>]) -> Result<String> {
    let phrase = arg_string(args.first())?;
    let count = args
        .get(1)
        .ok_or_else(|| error("missing translation count"))?
        .display()?;
    let number: f64 = count
        .parse()
        .map_err(|_| error("invalid translation count"))?;
    let mut parts = Vec::new();
    for part in phrase.split('|') {
        let part = part.trim();
        if let Some((exact, message)) = part.strip_prefix('{').and_then(|part| part.split_once('}'))
        {
            if exact.parse::<f64>() == Ok(number) {
                return translate(&message.trim_start().replace(":count", &count), args.get(2));
            }
        } else if let Some((range, message)) =
            part.strip_prefix('[').and_then(|part| part.split_once(']'))
        {
            if let Some((min, max)) = range.split_once(',') {
                let min = if min == "*" {
                    f64::NEG_INFINITY
                } else {
                    min.parse().unwrap_or(f64::NAN)
                };
                let max = if max == "*" {
                    f64::INFINITY
                } else {
                    max.parse().unwrap_or(f64::NAN)
                };
                if min <= number && number <= max {
                    return translate(&message.trim_start().replace(":count", &count), args.get(2));
                }
            }
        } else {
            parts.push(part);
        }
    }
    let selected = parts
        .get(usize::from(number != 1.0))
        .or_else(|| parts.first())
        .copied()
        .unwrap_or(phrase);
    translate(&selected.replace(":count", &count), args.get(2))
}

fn vite(hot: bool, origin: &str, args: &[Value<'_>]) -> Result<String> {
    let entry = args
        .first()
        .ok_or_else(|| error("vite requires an entry"))?;
    let entries = if entry.as_str().is_some() {
        vec![entry.clone()]
    } else {
        entry
            .entries(128)?
            .into_iter()
            .map(|(_, item)| item)
            .collect()
    };
    let mut output = String::new();
    if hot {
        let hot_url = include_str!("../../../php/vite-hot.txt").trim();
        output.push_str(&format!(
            "<script type=\"module\" src=\"{hot_url}/@vite/client\"></script>"
        ));
        for entry in &entries {
            output.push_str(&format!(
                "<script type=\"module\" src=\"{hot_url}/{}\"></script>",
                e(arg_string(Some(entry))?)
            ));
        }
        return Ok(output);
    }
    let directory = args
        .get(1)
        .map(|value| arg_string(Some(value)))
        .transpose()?
        .unwrap_or("build");
    let fixture = match directory {
        "build" => include_str!("../../../php/public/build/manifest.json"),
        "custom" => {
            include_str!("../../../cases/wp23/vite-build-directory/public/custom/manifest.json")
        }
        _ => return Err(error(format!("missing Vite fixture directory {directory}"))),
    };
    let manifest: Json = serde_json::from_str(fixture).map_err(|err| error(err.to_string()))?;
    let mut tags = String::new();
    for entry in &entries {
        let name = arg_string(Some(entry))?;
        let chunk = manifest
            .get(name)
            .ok_or_else(|| error(format!("missing Vite entry {name}")))?;
        for css in chunk
            .get("css")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
        {
            let css = e(&format!("{origin}/{directory}/{css}"));
            output.push_str(&format!(
                "<link rel=\"preload\" as=\"style\" href=\"{css}\" />"
            ));
            tags.push_str(&format!("<link rel=\"stylesheet\" href=\"{css}\" />"));
        }
        let js = chunk
            .get("file")
            .and_then(Json::as_str)
            .ok_or_else(|| error("missing Vite file"))?;
        let js = e(&format!("{origin}/{directory}/{js}"));
        output.push_str(&format!(
            "<link rel=\"modulepreload\" as=\"script\" href=\"{js}\" />"
        ));
        tags.push_str(&format!("<script type=\"module\" src=\"{js}\"></script>"));
    }
    Ok(output + &tags)
}

fn refresh() -> String {
    let hot_url = include_str!("../../../php/vite-hot.txt").trim();
    format!(
        "<script type=\"module\" >
    import RefreshRuntime from '{hot_url}/@react-refresh'
    RefreshRuntime.injectIntoGlobalHook(window)
    window.$RefreshReg$ = () => {{}}
    window.$RefreshSig$ = () => (type) => type
    window.__vite_plugin_react_preamble_installed__ = true
</script>"
    )
}

fn icon_tint<'a>(args: &[Value<'a>]) -> Result<Value<'a>> {
    let [icon] = args else {
        return Err(error("icon tint requires one argument"));
    };
    Ok(Value::string(if icon.as_str() == Some("🌍") {
        "blue"
    } else {
        "neutral"
    }))
}

#[derive(Debug)]
struct ExchangeRates;

impl<'a> Object<'a> for ExchangeRates {
    fn type_name(&self) -> &'static str {
        "ExchangeRates"
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        if name != "convert" {
            return None;
        }
        let [Arg::Value(amount), Arg::Value(from), Arg::Value(to)] = args.as_slice() else {
            return Some(Err(error("convert requires an amount and two currencies")));
        };
        let Value::Int(amount) = amount.scalar() else {
            return Some(Err(error("amount must be an integer")));
        };
        if (from.as_str(), to.as_str()) != (Some("EUR"), Some("USD")) {
            return Some(Err(error("fixture exchange rate covers EUR to USD")));
        }
        Some(
            amount
                .checked_add(amount / 10)
                .map(Value::Int)
                .ok_or_else(|| error("exchange amount overflow")),
        )
    }
}
