use std::{cell::Cell, collections::BTreeMap, path::PathBuf, sync::Arc};

use laravel::{
    config::Config,
    context::{self, Context},
    view::{DataLayers, Engine, Html, Template, TemplateError},
};
use oxblade::{
    engine::{Environment, EnvironmentBuilder, Options, RequestContext},
    eval::Helper,
    value::{Value, ValueMap},
};
use serde::Serialize;
use serde_json::{Map, Value as Json};

use crate::{
    InjectedServices, RouteAliases, TRUST_KEY, TrustedNodes,
    commands::COMPILE_ONLY,
    finder::{Cache, FinderLoader, MailFormat, message},
    helpers::{self, fault, owned_json},
    pagination::{PaginationRuntime, template_value},
    trust::data_field,
    views::{Operation, VIEW_OPERATION, operation_response},
};

#[cfg(feature = "mail")]
const TEXT_MAIL: &str = "__oxblade_mail_text";
#[cfg(feature = "mail")]
const MAIL_THEME: &str = "__oxblade_mail_theme";

type AssetResolver = Arc<dyn Fn(&str) -> String + Send + Sync>;
type Extension = Box<
    dyn for<'a> Fn(EnvironmentBuilder<FinderLoader<'a>>) -> EnvironmentBuilder<FinderLoader<'a>>
        + Send
        + Sync,
>;
type ConfigReader = Arc<dyn Fn(&Config) -> Json + Send + Sync>;

/// A Laravel engine for files with the `.blade.html` extension.
pub struct BladeEngine {
    cache: Cache,
    options: Options,
    translations: crate::translation::TranslationRuntime,
    pub(crate) routes: Arc<RouteAliases>,
    pub(crate) assets: Option<AssetResolver>,
    pub(crate) auth_user: String,
    pub(crate) ability_keys: Arc<BTreeMap<String, String>>,
    pub(crate) config: BTreeMap<String, ConfigReader>,
    services: BTreeMap<String, Helper>,
    helpers: BTreeMap<String, Helper>,
    extensions: Vec<Extension>,
    pub(crate) namespaces: BTreeMap<String, PathBuf>,
    pub(crate) locations: Vec<PathBuf>,
    pub(crate) catalogue: BTreeMap<String, &'static str>,
}

impl Default for BladeEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl BladeEngine {
    /// Creates an engine with the default limits and public application configuration fields.
    pub fn new() -> Self {
        Self {
            cache: Cache::default(),
            options: Options::default(),
            translations: Default::default(),
            routes: Arc::default(),
            assets: None,
            auth_user: "auth_user".into(),
            ability_keys: Arc::default(),
            config: BTreeMap::new(),
            services: BTreeMap::new(),
            helpers: BTreeMap::new(),
            extensions: Vec::new(),
            namespaces: BTreeMap::new(),
            locations: Vec::new(),
            catalogue: BTreeMap::new(),
        }
        .allow_config("app.name", |config| config.app.name.clone().into())
        .allow_config("app.env", |config| config.app.env.as_str().into())
        .allow_config("app.url", |config| config.app.url.clone().into())
        .allow_config("app.debug", |config| config.app.debug.into())
    }

    /// Sets the limits and escaping options for the Blade environment.
    pub fn options(mut self, options: Options) -> Self {
        self.options = options;
        self
    }

    /// Uses an application route alias table for `route()`.
    pub fn routes(mut self, routes: RouteAliases) -> Self {
        self.routes = Arc::new(routes);
        self
    }

    /// Resolves `asset()` paths through the application's asset manifest.
    pub fn asset_resolver(
        mut self,
        resolve: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> Self {
        self.assets = Some(Arc::new(resolve));
        self
    }

    /// Chooses the shared template field used by `auth()`, `@auth` and `@guest`.
    pub fn auth_user(mut self, field: impl Into<String>) -> Self {
        self.auth_user = field.into();
        self
    }

    /// Sets the model field that provides the route key for an ability (by default `id`).
    pub fn ability_key(mut self, ability: impl Into<String>, field: impl Into<String>) -> Self {
        Arc::make_mut(&mut self.ability_keys).insert(ability.into(), field.into());
        self
    }

    /// Exposes a selected public configuration value through `config(key)`.
    pub fn allow_config(
        mut self,
        key: impl Into<String>,
        read: impl Fn(&Config) -> Json + Send + Sync + 'static,
    ) -> Self {
        self.config.insert(key.into(), Arc::new(read));
        self
    }

    /// Registers an application helper in the render environment.
    pub fn helper(mut self, name: impl Into<String>, helper: Helper) -> Self {
        self.helpers.insert(name.into(), helper);
        self
    }

    /// Registers a package's Blade directory through the provider, including console discovery.
    pub fn namespace(mut self, name: impl Into<String>, directory: impl Into<PathBuf>) -> Self {
        self.namespaces.insert(name.into(), directory.into());
        self
    }

    /// Adds an unnamespaced fallback directory for nested Blade views and console discovery.
    ///
    /// The provider searches the app's view directory first, then fallback locations in order.
    /// The framework's top-level view entry point uses its own registered locations.
    pub fn location(mut self, directory: impl Into<PathBuf>) -> Self {
        self.locations.push(directory.into());
        self
    }

    /// Lists a Blade view from an externally registered namespace for console discovery.
    ///
    /// The view must already be registered with the framework finder. Supply its source for
    /// checking, for example with `include_str!` for a file embedded in the binary.
    pub fn catalogue_view(mut self, name: impl Into<String>, source: &'static str) -> Self {
        self.catalogue.insert(name.into(), source);
        self
    }

    /// Compiles application Blade views in the application's live finder cache.
    pub async fn warm(&self, app: &laravel::Application) -> laravel::Result<usize> {
        app.scope(async || crate::commands::compile_all(app, self))
            .await
    }

    /// Configures core extensions, such as class components, composers or directives.
    ///
    /// The callback runs when configuring a render. Compilation settings must be stable for
    /// the lifetime of the engine so that cached programs can be reused.
    pub fn extend(
        mut self,
        configure: impl for<'a> Fn(
            EnvironmentBuilder<FinderLoader<'a>>,
        ) -> EnvironmentBuilder<FinderLoader<'a>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.extensions.push(Box::new(configure));
        self
    }

    pub(crate) fn configure<'a>(
        &self,
        mut builder: EnvironmentBuilder<FinderLoader<'a>>,
    ) -> EnvironmentBuilder<FinderLoader<'a>> {
        for (name, helper) in &self.helpers {
            builder = builder.helper(name, Arc::clone(helper));
            if name == "vite" && !self.helpers.contains_key("@vite") {
                builder = builder.helper("@vite", Arc::clone(helper));
            }
        }
        for (name, factory) in &self.services {
            builder = builder.service(name, Arc::clone(factory));
        }
        for extension in &self.extensions {
            builder = extension(builder);
        }
        builder
    }

    /// Exposes a boot-resolved service as serializable view data for `@inject`.
    ///
    /// Declare the service on the provider with the same name. The projection runs when the
    /// template requests the service and can expose only the fields intended for templates.
    pub fn inject<T: Send + Sync + 'static, V: Serialize>(
        mut self,
        services: InjectedServices,
        name: &'static str,
        project: impl Fn(&T) -> V + Send + Sync + 'static,
    ) -> Self {
        self.services.insert(
            name.to_owned(),
            Arc::new(move |_| {
                let service = helpers::framework(services.get::<T>(name))?;
                let value = serde_json::to_value(project(&service))
                    .map_err(|error| fault(error.to_string()))?;
                Ok(owned_json(value))
            }),
        );
        self
    }
}

impl Engine for BladeEngine {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        #[cfg(feature = "mail")]
        let mail = if template.is_plain_text()
            && template
                .data_layers()
                .markup
                .iter()
                .any(|(name, _)| name == TEXT_MAIL)
        {
            MailFormat::Text
        } else {
            MailFormat::Html
        };
        #[cfg(not(feature = "mail"))]
        let mail = MailFormat::Html;
        let loader = FinderLoader::template(template, &self.cache, mail, self.locations.len())?;
        let status = loader.status.clone();
        let mut builder = helpers::register(
            Environment::builder(loader)
                .options(self.options)
                .debug_directives(template.debug())
                .shared_layers(3)
                .plain_text(template.is_plain_text() && mail == MailFormat::Html)
                .condition_helper("feature"),
            self,
            template,
        );
        builder = self
            .translations
            .configure(builder, template.config())
            .map_err(|error| {
                TemplateError::new(message(&error), template.path()).caused_by(error)
            })?;
        let env = self.configure(builder).build();
        let source_layers = template.data_layers();
        if source_layers
            .markup
            .iter()
            .any(|(name, _)| name == COMPILE_ONLY)
        {
            if let Some(error) = env.compile_views([template.name()]).into_iter().next() {
                return Err(status
                    .diagnosis
                    .take()
                    .unwrap_or_else(|| {
                        TemplateError::new(message(&error), template.path()).caused_by(error)
                    })
                    .into());
            }
            return Ok(Html::raw(""));
        }
        let operation = source_layers
            .markup
            .iter()
            .find(|(name, _)| name == VIEW_OPERATION)
            .map(|(_, markup)| serde_json::from_str::<Operation>(markup.as_str()))
            .transpose()?;
        let trust = TrustedNodes::from_layers(source_layers);
        let session = template
            .session()
            .map(|session| {
                let mut fields = session.all();
                fields.insert("_token".into(), Json::String(session.token()));
                fields
            })
            .unwrap_or_default();
        let context = Context::current()
            .map(|_| context::all())
            .unwrap_or_default();

        let links = RenderContext {
            env: &env,
            layers: source_layers,
            trust,
            session: &session,
            context: &context,
            environment: template.config().app.env.as_str(),
            auth_user: &self.auth_user,
            pagination_depth: Cell::new(0),
            depth_limit: self.options.limits.depth.min(128),
        };
        #[cfg(feature = "mail")]
        let mail_defaults: ValueMap<'_> = [
            (
                "app_name".into(),
                Value::string(template.config().app.name.as_str()),
            ),
            (
                "app_url".into(),
                Value::string(template.config().app.url.as_str()),
            ),
            ("app_locale".into(), Value::string("en")),
            (
                "year".into(),
                Value::Int(i64::from(
                    Context::current().map_or(1970, |_| laravel::now().year()),
                )),
            ),
        ]
        .into_iter()
        .collect();
        #[cfg(not(feature = "mail"))]
        let mail_defaults = ValueMap::new();

        let layers = [
            source_layers.shared,
            source_layers.request,
            source_layers.view,
        ]
        .into_iter()
        .map(|layer| {
            layer
                .iter()
                .filter(|(name, _)| !reserved(name))
                .map(|(name, value)| (name.clone(), links.value(value)))
                .collect::<ValueMap<'_>>()
        });
        let markup = source_layers
            .markup
            .iter()
            .filter(|(name, _)| !reserved(name))
            .map(|(key, value)| (key.clone(), Value::html(value.as_str())))
            .collect::<ValueMap<'_>>();

        let layers = std::iter::once(mail_defaults).chain(layers).chain([markup]);
        let request = links.request();
        let diagnose = |error| {
            status.diagnosis.take().unwrap_or_else(|| {
                TemplateError::new(message(&error), template.path()).caused_by(error)
            })
        };
        let name = template.name();
        let rendered = match operation {
            Some(Operation::Sections) => {
                let sections = env
                    .render_section_layers(name, layers, &request)
                    .map_err(diagnose)?;
                let wire = serde_json::to_string(&sections.into_iter().collect::<Vec<_>>())?;
                return Ok(operation_response(wire));
            }
            Some(Operation::Fragments(ref names)) => {
                let names = names
                    .as_ref()
                    .map(|names| names.iter().map(String::as_str).collect::<Vec<_>>());
                env.render_fragment_layers(name, layers, &request, names.as_deref())
            }
            Some(Operation::Each {
                ref binding,
                ref items,
            }) => env.render_each_layers(name, Value::Json(items), binding, None, layers, &request),
            None => env.render_layers(name, layers, &request, template.block()),
        }
        .map_err(diagnose)?;

        if operation.is_some() {
            return Ok(operation_response(rendered));
        }

        #[cfg(feature = "mail")]
        if status.used_mail_layout.get() && template.block().is_none() {
            if mail == MailFormat::Html
                && let Some((_, theme)) = source_layers
                    .markup
                    .iter()
                    .find(|(key, _)| key == MAIL_THEME)
            {
                return Ok(Html::raw(oxblade_mail::render_html_with_theme(
                    &rendered,
                    theme.as_str(),
                )));
            }
            let format = match mail {
                MailFormat::Html => oxblade_mail::engine::Format::Html,
                MailFormat::Text => oxblade_mail::engine::Format::Text,
            };
            return Ok(Html::raw(format.finish(&rendered)));
        }

        Ok(Html::raw(rendered))
    }
}

struct RenderContext<'a, 'loader> {
    env: &'a Environment<FinderLoader<'loader>>,
    layers: DataLayers<'a>,
    trust: TrustedNodes<'a>,
    session: &'a Map<String, Json>,
    context: &'a Map<String, Json>,
    environment: &'a str,
    auth_user: &'a str,
    pagination_depth: Cell<usize>,
    depth_limit: usize,
}

impl<'a> RenderContext<'a, '_> {
    fn request(&self) -> RequestContext<'a> {
        let mut errors = data_field(self.layers, "form_errors")
            .and_then(Json::as_object)
            .map(borrowed_map)
            .unwrap_or_default();
        if let Some(default) = data_field(self.layers, "errors") {
            errors.insert("default".into(), Value::Json(default));
        }
        RequestContext {
            environment: self.environment.to_owned(),
            locale: crate::translation::request_locale(),
            user: data_field(self.layers, self.auth_user)
                .filter(|user| !user.is_null())
                .map(Value::Json),
            session: borrowed_map(self.session),
            context: borrowed_map(self.context),
            errors,
            ..Default::default()
        }
    }
}

impl<'a> PaginationRuntime<'a> for RenderContext<'a, '_> {
    fn value(&'a self, value: &'a Json) -> Value<'a> {
        if let Some(text) = value.as_str().filter(|_| self.trust.contains(value)) {
            return Value::html(text);
        }
        if let Ok(paginator) = template_value(value, self) {
            return paginator;
        }
        match value {
            Json::Array(values) => {
                Value::List(values.iter().map(|value| self.value(value)).collect())
            }
            Json::Object(fields) => Value::Map(
                fields
                    .iter()
                    .map(|(name, value)| (name.clone(), self.value(value)))
                    .collect(),
            ),
            _ => Value::Json(value),
        }
    }

    fn render_links(&self, name: &str, data: ValueMap<'a>) -> oxblade::error::Result<String> {
        let depth = self.pagination_depth.get();
        if depth >= self.depth_limit {
            return Err(fault("pagination view render depth limit exceeded"));
        }
        self.pagination_depth.set(depth + 1);
        let result = self.env.render_layers(
            name,
            [
                ValueMap::new(),
                borrowed_map(self.layers.shared),
                borrowed_map(self.layers.request),
                data,
            ],
            &self.request(),
            None,
        );
        self.pagination_depth.set(depth);
        result
    }
}

fn reserved(name: &str) -> bool {
    name == TRUST_KEY
        || name == COMPILE_ONLY
        || name == "errors"
        || name == VIEW_OPERATION
        || cfg!(feature = "mail") && matches!(name, "__oxblade_mail_text" | "__oxblade_mail_theme")
}

fn borrowed_map(fields: &Map<String, Json>) -> ValueMap<'_> {
    fields
        .iter()
        .map(|(name, value)| (name.clone(), Value::Json(value)))
        .collect()
}

/// Sets both bodies of a Laravel mailable from one Blade Markdown view.
///
/// Laravel 0.2 does not expose its generated text format to custom engines. This uses a
/// separate explicit text view with the same data and the plain-text mail components.
#[cfg(feature = "mail")]
pub fn markdown_mail(
    message: laravel::mail::Message,
    view: laravel::view::View,
) -> laravel::mail::Message {
    let text = view.clone().with_html(TEXT_MAIL, Html::raw(""));
    message.html(view).text(text)
}
