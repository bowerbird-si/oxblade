//! Configures an oxblade environment equivalent to the fixture application.

mod helpers;
mod values;

use std::sync::Arc;

use oxblade::{
    engine::{Environment, Options, RequestContext},
    error::{Error, ErrorKind},
    formatting,
    loader::{Loader, Source, missing_view},
    value::{Arg, Value},
};
use serde_json::Value as Json;

use crate::{Case, Expected, Renderer};

/// Renders fixtures through oxblade's public Environment API.
pub struct EnvironmentRenderer;

struct CaseLoader<'a>(&'a Case);

impl Loader for CaseLoader<'_> {
    fn load(&self, name: &str) -> oxblade::error::Result<Source> {
        if name == "template" {
            return Ok(Source::new(
                format!("{}/template.blade.html", self.0.id),
                self.0.template.as_str(),
            ));
        }
        let view = name.strip_prefix("fixture::").map_or_else(
            || name.replace('.', "/"),
            |name| format!("packages/{}", name.replace('.', "/")),
        );
        let path = format!("{view}.blade.html");
        self.0
            .views
            .iter()
            .find(|view| view.path == std::path::Path::new(&path))
            .map(|view| {
                Source::new(
                    format!("{}/views/{path}", self.0.id),
                    view.template.as_str(),
                )
            })
            .ok_or_else(|| missing_view(name))
    }
}

impl Renderer for EnvironmentRenderer {
    fn render(&self, case: &Case) -> Result<Expected, String> {
        let setup = &case.setup;
        let settings = RequestContext {
            environment: setup
                .get("environment")
                .and_then(Json::as_str)
                .unwrap_or("production")
                .to_owned(),
            session: values::fields(setup.get("session").and_then(Json::as_object))?,
            old_input: values::fields(setup.get("old_input").and_then(Json::as_object))?,
            context: values::fields(setup.get("context").and_then(Json::as_object))?,
            errors: values::fields(
                case.data
                    .get("errors")
                    .and_then(|errors| errors.get("$errors"))
                    .and_then(Json::as_object),
            )?,
            user: setup.get("user").map(values::convert).transpose()?,
            abilities: setup
                .get("abilities")
                .and_then(Json::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| Some((name.clone(), value.as_bool()?)))
                .collect(),
        };
        let mut data = values::fields(Some(&case.data))?;
        for key in case.data.keys() {
            if let Some(Ok(Value::Str(alias))) =
                formatting::function("str::snake", vec![Arg::Value(Value::string(key.as_str()))])
                && alias.as_ref() != key
                && let Some(value) = data.get(key).cloned()
            {
                data.entry(alias.into_owned()).or_insert(value);
            }
        }
        if setup.get("register").and_then(Json::as_str) == Some("methods") {
            values::register_methods(&mut data);
        }
        if case
            .data
            .get("errors")
            .is_some_and(|errors| errors.get("$errors").is_some())
        {
            data.shift_remove("errors");
        }
        let fragment = if setup.get("fragment_if").and_then(Json::as_bool) != Some(false) {
            setup.get("fragment").and_then(Json::as_str)
        } else {
            None
        };
        let clock = "2026-12-04T10:00:00+00:00[UTC]"
            .parse::<jiff::ZonedDateTime>()
            .map_err(|error| error.to_string())?;
        let builder = Environment::builder(CaseLoader(case))
            .options(Options {
                double_encode: setup
                    .get("double_encode")
                    .and_then(Json::as_bool)
                    .unwrap_or(true),
                ..Options::default()
            })
            .clock(Arc::new(move || clock.clone()));
        let environment = helpers::configure(builder, setup).build();
        match environment.render_layers("template", [data], &settings, fragment) {
            Ok(output) => Ok(Expected::Html(output.into_bytes())),
            Err(error) => error_category(&error)
                .map(|category| Expected::Error(category.to_owned()))
                .filter(|_| matches!(case.expected, Expected::Error(_)))
                .ok_or_else(|| {
                    let chain = error
                        .chain
                        .iter()
                        .map(|frame| frame.name.as_str())
                        .collect::<Vec<_>>()
                        .join(" -> ");
                    format!("{:?}: {} ({chain})", error.kind, error.message)
                }),
        }
    }
}

fn error_category(error: &Error) -> Option<&'static str> {
    if error.kind == ErrorKind::Load && error.message.contains(" not found") {
        Some("InvalidArgumentException")
    } else if error.message.starts_with("division by zero") {
        Some("DivisionByZeroError")
    } else if error.message.starts_with("undefined variable") {
        Some("ErrorException")
    } else if [
        "Maximum stack depth exceeded",
        "Malformed UTF-8",
        "Inf and NaN",
        "Recursion detected",
    ]
    .iter()
    .any(|message| error.message.starts_with(message))
    {
        Some("JsonException")
    } else {
        None
    }
}
