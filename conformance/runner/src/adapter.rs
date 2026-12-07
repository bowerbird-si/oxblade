//! Configures an oxblade environment equivalent to the fixture application.

#[path = "adapter/helpers.rs"]
mod helpers;
#[path = "adapter/values.rs"]
mod values;

use std::sync::Arc;

use oxblade::{
    engine::{Environment, EnvironmentBuilder, Limits, Options, RenderBudget, RequestContext},
    error::{Error, ErrorKind},
    formatting,
    loader::{Loader, Source, missing_view},
    translate::JsonTranslator,
    value::{Arg, Value, ValueMap},
};
use oxblade_laravel::{
    pagination::{PaginationRuntime, builtin_view},
    translation::with_pagination_defaults,
};
use serde_json::{Value as Json, json};

use crate::{Case, Expected, Renderer};

/// Renders fixtures through oxblade's public Environment API.
pub struct EnvironmentRenderer;

#[derive(serde::Deserialize, oxblade::Shape)]
struct Alert {
    #[serde(rename = "type", default = "Alert::default_kind")]
    kind: String,
    message: Option<String>,
}

#[oxblade::component("alert")]
impl Alert {
    fn default_kind() -> String {
        "info".into()
    }

    #[expose]
    fn is_error(&self) -> bool {
        self.kind == "error"
    }

    fn should_render(&self) -> bool {
        self.message.is_some()
    }
}

#[derive(Clone, Default)]
struct FixtureInk(&'static str);

#[derive(serde::Deserialize, oxblade::Shape)]
struct FixtureIcon {
    size: u8,
    #[serde(skip)]
    #[inject]
    ink: FixtureInk,
}

#[oxblade::component("wp10-icon")]
impl FixtureIcon {
    fn with_attributes(&self, attributes: &mut oxblade::attributes::AttributeBag) {
        attributes.insert_literal("data-ink", self.ink.0);
    }

    fn render(
        &self,
        context: &oxblade::render::components::ComponentContext<'_, '_>,
        out: &mut oxblade::render::components::Output,
    ) -> oxblade::error::Result<()> {
        let attributes = context
            .attributes()
            .to_html()
            .map_err(|error| Error::new(ErrorKind::Render, error.to_string(), None))?;
        out.raw("<svg width=\"")?;
        out.escaped(&self.size.to_string())?;
        out.raw("\" ")?;
        out.raw(&attributes)?;
        out.raw(">")?;
        out.raw(&context.slots().text("slot"))?;
        out.raw("</svg>")
    }
}

#[derive(serde::Deserialize, oxblade::Shape)]
struct FixtureInline {
    label: String,
    #[serde(default)]
    secret: Option<String>,
}

#[oxblade::component("wp10-inline", except = [secret])]
impl FixtureInline {
    #[expose]
    fn label_text(&self) -> String {
        self.label.to_uppercase()
    }

    fn should_render(&self) -> bool {
        self.secret.as_deref() != Some("skip")
    }

    fn template() -> &'static str {
        "<i>{{ label_text() }}:{{ secret ?? 'hidden' }}:{{ slot }}</i>"
    }
}

#[derive(serde::Deserialize, oxblade::Shape)]
struct FixtureClosure {
    label: String,
}

#[oxblade::component("wp10-closure")]
impl FixtureClosure {
    fn render(
        &self,
        _data: &oxblade::value::ValueMap<'_>,
    ) -> impl FnOnce(&oxblade::value::ValueMap<'_>) -> oxblade::error::Result<String> + '_ {
        |data| {
            Ok(format!(
                "<b>{}:{}</b>",
                oxblade::encode::e(&self.label),
                data["slot"].display()?
            ))
        }
    }
}

#[derive(serde::Deserialize, oxblade::Shape)]
struct FixtureDestination {
    name: String,
}

#[oxblade::methods]
impl FixtureDestination {
    pub fn title(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.name)
    }
}

pub(super) struct CaseLoader<'a>(&'a Case);

impl Loader for CaseLoader<'_> {
    fn load(&self, name: &str) -> oxblade::error::Result<Source> {
        if name == "template" {
            return Ok(Source::new(
                format!("{}/template.blade.html", self.0.id),
                self.0.template.as_str(),
            ));
        }
        if let Some(name) = name.strip_prefix("pagination::")
            && let Some(source) = builtin_view(name)
        {
            return Ok(Source::new(format!("pagination/{name}.blade.html"), source));
        }
        let view = name.strip_prefix("fixture::").map_or_else(
            || name.replace('.', "/"),
            |name| format!("packages/{}", name.replace('.', "/")),
        );
        let path = format!("{view}.blade.html");
        if !name.contains("::") {
            for (root, views) in &self.0.prepended_views {
                if let Some(view) = views
                    .iter()
                    .find(|view| view.path == std::path::Path::new(&path))
                {
                    return Ok(Source::new(
                        format!("{}/{}/{path}", self.0.id, root.display()),
                        view.template.as_str(),
                    ));
                }
            }
        }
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

fn frozen_clock() -> Result<jiff::ZonedDateTime, String> {
    "2026-12-04T10:00:00+00:00[UTC]"
        .parse()
        .map_err(|error: jiff::Error| error.to_string())
}

impl Renderer for EnvironmentRenderer {
    fn render(&self, case: &Case) -> Result<Expected, String> {
        render_at_work_limit(case, None)
    }
}

/// Renders a fixture with an optional environment work ceiling.
pub fn render_at_work_limit(case: &Case, work_limit: Option<usize>) -> Result<Expected, String> {
    render_with_fixture_config(case, work_limit, Ok, |_| {})
}

pub(super) fn render_with_fixture_config<'case>(
    case: &'case Case,
    work_limit: Option<usize>,
    configure: impl FnOnce(
        EnvironmentBuilder<CaseLoader<'case>>,
    ) -> Result<EnvironmentBuilder<CaseLoader<'case>>, String>,
    request: impl FnOnce(&mut RequestContext<'_>),
) -> Result<Expected, String> {
    with_configured_fixture(
        case,
        work_limit,
        configure,
        request,
        |environment, data, settings, fragment| match render_case_view(
            environment,
            case,
            data,
            settings,
            fragment,
        ) {
            Ok(output) => Ok(Expected::Html(output.into_bytes())),
            Err(error)
                if case.setup.contains_key("expected_render_error")
                    && error.kind == ErrorKind::Render =>
            {
                Ok(Expected::Error(error.message))
            }
            Err(error) => error_category(&error)
                .map(|category| Expected::Error(category.to_owned()))
                .filter(|_| {
                    matches!(case.expected, Expected::Error(_))
                        && !case.setup.contains_key("expected_render_error")
                })
                .ok_or_else(|| {
                    let chain = error
                        .chain
                        .iter()
                        .map(|frame| frame.name.as_str())
                        .collect::<Vec<_>>()
                        .join(" -> ");
                    format!("{:?}: {} ({chain})", error.kind, error.message)
                }),
        },
    )
}

/// Returns the complete render diagnostic, including its source location.
pub fn fixture_render_diagnostic(case: &Case) -> Result<Option<String>, String> {
    fixture_render_diagnostic_with_config(case, Ok, |_| {})
}

pub(super) fn fixture_render_diagnostic_with_config<'case>(
    case: &'case Case,
    configure: impl FnOnce(
        EnvironmentBuilder<CaseLoader<'case>>,
    ) -> Result<EnvironmentBuilder<CaseLoader<'case>>, String>,
    request: impl FnOnce(&mut RequestContext<'_>),
) -> Result<Option<String>, String> {
    with_configured_fixture(
        case,
        None,
        configure,
        request,
        |env, data, settings, fragment| {
            Ok(render_case_view(env, case, data, settings, fragment)
                .err()
                .map(|error| error.message))
        },
    )
}

// Share the actual configured environment and data conversion with the checker test.
fn with_fixture<'case, T>(
    case: &'case Case,
    configure: impl FnOnce(
        EnvironmentBuilder<CaseLoader<'case>>,
    ) -> Result<EnvironmentBuilder<CaseLoader<'case>>, String>,
    run: impl for<'data> FnOnce(
        &Environment<CaseLoader<'_>>,
        ValueMap<'data>,
        &RequestContext<'data>,
        Option<&str>,
    ) -> Result<T, String>,
) -> Result<T, String> {
    with_configured_fixture(case, None, configure, |_| {}, run)
}

fn with_configured_fixture<'case, T>(
    case: &'case Case,
    work_limit: Option<usize>,
    configure: impl FnOnce(
        EnvironmentBuilder<CaseLoader<'case>>,
    ) -> Result<EnvironmentBuilder<CaseLoader<'case>>, String>,
    request: impl FnOnce(&mut RequestContext<'_>),
    run: impl for<'data> FnOnce(
        &Environment<CaseLoader<'_>>,
        ValueMap<'data>,
        &RequestContext<'data>,
        Option<&str>,
    ) -> Result<T, String>,
) -> Result<T, String> {
    let setup = &case.setup;
    let fragment = if setup.get("fragment_if").and_then(Json::as_bool) != Some(false) {
        setup.get("fragment").and_then(Json::as_str)
    } else {
        None
    };
    let clock = frozen_clock()?;
    let builder = Environment::builder(CaseLoader(case))
        .component(Alert::OXBLADE_COMPONENT)
        .options(Options {
            double_encode: setup
                .get("double_encode")
                .and_then(Json::as_bool)
                .unwrap_or(true),
            ..Options::default()
        })
        .clock(Arc::new(move || clock.clone()));
    let builder = match case.id.as_str() {
        "components/class-direct-with-service" => builder
            .component(FixtureIcon::OXBLADE_COMPONENT)
            .component_service(FixtureInk("navy")),
        "components/class-inline-and-render-closure" => builder.components([
            FixtureInline::OXBLADE_COMPONENT,
            FixtureClosure::OXBLADE_COMPONENT,
        ]),
        "components/typed-view-model-method" => {
            builder.methods([FixtureDestination::OXBLADE_METHODS])
        }
        _ => builder,
    };
    let builder = if setup.get("register").and_then(Json::as_str) == Some("differential-demo") {
        builder
            .directive("demo", "@if(true){{ missing }}@endif")
            .map_err(|error| error.to_string())?
    } else {
        builder
    };
    let translation = setup.get("translation");
    let locale = translation
        .and_then(|settings| settings.get("locale"))
        .and_then(Json::as_str);
    let use_dictionary = translation.is_some() || case.data.values().any(has_fixture_paginator);
    let mut builder =
        helpers::configure(builder, setup, use_dictionary).map_err(|error| error.to_string())?;
    if use_dictionary {
        let fallback = translation
            .and_then(|settings| settings.get("fallback"))
            .and_then(Json::as_str)
            .unwrap_or("en");
        let translator = JsonTranslator::load(case.path.join("lang"), "en")
            .map_err(|error| error.to_string())?
            .with_fallback(fallback);
        builder = builder.translator(with_pagination_defaults(translator));
    }
    if std::env::var_os("OXBLADE_CONFORMANCE_UNUSED_REGION").is_some() {
        builder = builder
            .region_fn(
                "unusedConformanceRegion",
                "endUnusedConformanceRegion",
                oxblade::region::Registration::new("conformance.unused-region", "1"),
                |_| panic!("conformance fixtures must not invoke the unused registration"),
            )
            .map_err(|error| error.to_string())?;
    }
    if std::env::var_os("OXBLADE_CONFORMANCE_UNUSED_ECHO_SOURCE").is_some() {
        builder = builder.echo_source(
            oxblade::region::Registration::new("conformance.unused-echo-source", "1"),
            |_| Ok(None),
        );
    }
    if let Some(work_limit) = work_limit {
        builder = builder.work_limit(work_limit);
    }
    let environment = configure(builder)?.build();
    let request_path = helpers::request_url(setup)
        .split('?')
        .next()
        .unwrap_or_default();
    let fixture = fixture_paginators(&Json::Object(case.data.clone()), request_path)?;
    let runtime = FixturePagination(&environment);
    let mut settings = RequestContext {
        locale: locale.map(str::to_owned),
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
        ..Default::default()
    };
    request(&mut settings);
    let mut data = values::fields_with(fixture.as_object(), Some(&runtime))?;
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
    run(&environment, data, &settings, fragment)
}

#[path = "adapter/check_fixtures.rs"]
mod check_fixtures;
#[path = "adapter/checker.rs"]
pub(super) mod checker;
pub use checker::fixture_check_errors;

struct FixturePagination<'e, 'case>(&'e Environment<CaseLoader<'case>>);

impl<'a> PaginationRuntime<'a> for FixturePagination<'_, '_> {
    fn render_links(&self, name: &str, data: ValueMap<'a>) -> oxblade::error::Result<String> {
        self.0.render(name, data)
    }
}

fn has_fixture_paginator(value: &Json) -> bool {
    match value {
        Json::Array(items) => items.iter().any(has_fixture_paginator),
        Json::Object(fields) => {
            fields.contains_key("$paginator") || fields.values().any(has_fixture_paginator)
        }
        _ => false,
    }
}

fn fixture_paginators(value: &Json, request_path: &str) -> Result<Json, String> {
    match value {
        Json::Array(items) => items
            .iter()
            .map(|item| fixture_paginators(item, request_path))
            .collect(),
        Json::Object(fields) => {
            if let Some(fixture) = fields.get("$paginator") {
                return fixture_paginator(fixture, request_path)
                    .map(|paginator| json!({"$paginator": paginator}));
            }
            fields
                .iter()
                .map(|(name, value)| Ok((name.clone(), fixture_paginators(value, request_path)?)))
                .collect::<Result<serde_json::Map<_, _>, _>>()
                .map(Json::Object)
        }
        value => Ok(value.clone()),
    }
}

fn fixture_paginator(fixture: &Json, request_path: &str) -> Result<Json, String> {
    let count = |field| {
        fixture
            .get(field)
            .and_then(Json::as_u64)
            .ok_or_else(|| format!("paginator fixture requires '{field}'"))
    };
    let items = fixture
        .get("items")
        .and_then(Json::as_array)
        .ok_or("paginator fixture requires items")?;
    let total = count("total")?;
    let per_page = count("per_page")?.max(1);
    let current = count("current_page")?.max(1);
    let last = total.div_ceil(per_page).max(1);
    let path = fixture
        .get("path")
        .and_then(Json::as_str)
        .unwrap_or(request_path);
    let url = |page| format!("{path}?page={page}");
    let from = (current - 1).saturating_mul(per_page).saturating_add(1);

    Ok(json!({
        "data": fixture_paginators(&Json::Array(items.clone()), request_path)?,
        "total": total,
        "per_page": per_page,
        "current_page": current,
        "last_page": last,
        "path": path,
        "first_page_url": url(1),
        "from": (!items.is_empty()).then_some(from),
        "to": (!items.is_empty()).then_some(from.saturating_add(items.len() as u64).saturating_sub(1)),
        "prev_page_url": (current > 1).then(|| url(current - 1)),
        "next_page_url": (current < last).then(|| url(current + 1)),
    }))
}

fn error_category(error: &Error) -> Option<&'static str> {
    if matches!(
        error.kind,
        ErrorKind::Lex | ErrorKind::Parse | ErrorKind::Syntax
    ) {
        Some("ParseError")
    } else if error.kind == ErrorKind::Load && error.message.contains(" not found") {
        Some("InvalidArgumentException")
    } else if error.message.starts_with("division by zero") {
        Some("DivisionByZeroError")
    } else if [
        "str_repeat(): Argument #2 ($times) must be greater than or equal to 0",
        "explode(): Argument #1 ($separator) cannot be empty",
    ]
    .iter()
    .any(|message| error.message.starts_with(message))
    {
        Some("ValueError")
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

fn render_case_view<'a>(
    environment: &Environment<CaseLoader<'_>>,
    case: &Case,
    data: ValueMap<'a>,
    request: &RequestContext<'a>,
    fragment: Option<&str>,
) -> oxblade::error::Result<String> {
    let render = |name, data, request: &RequestContext<'a>, fragment| {
        crate::render_fixture_layers(environment, name, data, request, fragment)
    };
    if let Some(views) = case.setup.get("shared_section_views") {
        let names = views.as_array().ok_or_else(|| {
            Error::new(
                ErrorKind::Render,
                "expected shared section view names",
                None,
            )
        })?;
        let request = RequestContext {
            budget: Some(
                request
                    .budget
                    .clone()
                    .unwrap_or_else(|| RenderBudget::new(Limits::default()))
                    .with_render_state(crate::shared_section_state()),
            ),
            ..request.clone()
        };
        let mut output = String::new();
        for name in names {
            let name = name.as_str().ok_or_else(|| {
                Error::new(
                    ErrorKind::Render,
                    "expected a shared section view name",
                    None,
                )
            })?;
            output.push_str(&render(name, data.clone(), &request, None)?);
        }
        output.push_str(&render("template", data, &request, None)?);
        return Ok(output);
    }
    if case.setup.get("sections").and_then(Json::as_bool) == Some(true) {
        let sections = environment.render_section_layers("template", [data], request)?;
        return serde_json::to_string(&sections.into_iter().collect::<Vec<_>>())
            .map_err(|error| Error::new(ErrorKind::Render, error.to_string(), None));
    }
    if case.setup.get("fragment_if").and_then(Json::as_bool) != Some(false)
        && let Some(fragments) = case.setup.get("fragments")
    {
        let fragments = fragments
            .as_array()
            .map(|names| names.iter().filter_map(Json::as_str).collect::<Vec<_>>());
        return environment.render_fragment_layers(
            "template",
            [data],
            request,
            fragments.as_deref(),
        );
    }
    render("template", data, request, fragment)
}

#[cfg(test)]
#[test]
fn conformance_corpus_fits_within_one_percent_of_the_recommended_work_limit() -> Result<(), String>
{
    struct TightRenderer;

    impl Renderer for TightRenderer {
        fn render(&self, case: &Case) -> Result<Expected, String> {
            render_at_work_limit(case, Some(oxblade::engine::RECOMMENDED_WORK_LIMIT / 100))
        }
    }

    let cases = crate::load_cases(&crate::default_cases_dir())?;
    crate::check(&cases, &TightRenderer)
}
