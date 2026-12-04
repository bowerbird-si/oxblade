use std::sync::Arc;

use oxblade::{
    encode::e,
    engine::EnvironmentBuilder,
    error::{Error, ErrorKind, Result},
    formatting,
    loader::Loader,
    value::{Arg, Object, Value},
};
use serde_json::{Map, Value as Json};

pub(super) fn configure<L: Loader>(
    builder: EnvironmentBuilder<L>,
    setup: &Map<String, Json>,
) -> EnvironmentBuilder<L> {
    let request_url = setup
        .get("url")
        .and_then(Json::as_str)
        .unwrap_or("https://nomad.watch/cities");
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
    let hot = setup.get("vite").and_then(Json::as_str) == Some("hot");
    builder
        .alias_include("row", "fixtureRow")
        .directive("money", true)
        .condition("weekend")
        .service(
            "crate::money::ExchangeRates",
            Arc::new(|_| Ok(Value::object(ExchangeRates))),
        )
        .helper("crate::support::icon_map::tint", Arc::new(icon_tint))
        .helper("icon_tint", Arc::new(icon_tint))
        .helper(
            "money",
            Arc::new(|args| {
                let value = args
                    .first()
                    .ok_or_else(|| error("money requires an amount"))?;
                let args = vec![Arg::Value(value.clone()), Arg::Value(Value::Int(2))];
                let formatted = formatting::function("number_format", args)
                    .ok_or_else(|| error("number_format unavailable"))??;
                Ok(Value::html(formatted.display()? + " €"))
            }),
        )
        .helper(
            "weekend",
            Arc::new(|args| {
                Ok(Value::Bool(
                    args.first()
                        .and_then(Value::as_str)
                        .is_some_and(|day| matches!(day, "Sat" | "Sun")),
                ))
            }),
        )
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
            "__",
            Arc::new(|args| translate(arg_string(args.first())?, args.get(1)).map(Value::string)),
        )
        .helper(
            "trans_choice",
            Arc::new(|args| plural(args).map(Value::string)),
        )
        .helper(
            "vite",
            Arc::new(move |args| vite(hot, &vite_origin, args).map(Value::html)),
        )
        .helper(
            "vite_react_refresh",
            Arc::new(move |_| Ok(Value::html(if hot { refresh() } else { String::new() }))),
        )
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
        "embassies.index" => "/embassies",
        "embassies.country" => "/embassies/{country}",
        "cities.show" => "/cities/{country}/{city}",
        "reviews.edit" => "/reviews/{review}/edit",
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
    Ok(url(origin, &path))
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
    let manifest: Json =
        serde_json::from_str(include_str!("../../../php/public/build/manifest.json"))
            .map_err(|err| error(err.to_string()))?;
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
            let css = e(&format!("{origin}/build/{css}"));
            output.push_str(&format!(
                "<link rel=\"preload\" as=\"style\" href=\"{css}\" />"
            ));
            tags.push_str(&format!("<link rel=\"stylesheet\" href=\"{css}\" />"));
        }
        let js = chunk
            .get("file")
            .and_then(Json::as_str)
            .ok_or_else(|| error("missing Vite file"))?;
        let js = e(&format!("{origin}/build/{js}"));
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
