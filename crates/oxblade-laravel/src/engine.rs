use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use laravel::{
    config::Config,
    context::{self, Context},
    view::{DataLayers, Engine, Html, Template, TemplateError},
};
use oxblade::{
    engine::{Environment, EnvironmentBuilder, Limits, Options, RenderBudget, RequestContext},
    eval::Helper,
    extend::{ComponentContext, Output, PrefixComponentRender},
    lexer::TagNamespace,
    value::{Value, ValueMap},
};
use serde::Serialize;
use serde_json::{Map, Value as Json};

use crate::{
    BladeExtensions, InjectedServices, RouteAliases, TRUST_KEY, TrustedNodes,
    commands::COMPILE_ONLY,
    finder::{Cache, FinderLoader, MailFormat, message},
    helpers::{self, fault, owned_json},
    input,
    nested::{RenderedView, take_pending_render},
    pagination::{PaginationRuntime, template_value},
    trust::data_field,
    views::{EachInput, Operation, VIEW_OPERATION, operation_response, take_each_input},
};

#[cfg(feature = "mail")]
const TEXT_MAIL: &str = "__oxblade_mail_text";
#[cfg(feature = "mail")]
const MAIL_THEME: &str = "__oxblade_mail_theme";

type AssetResolver = Arc<dyn Fn(&str) -> String + Send + Sync>;
type Extension = Box<
    dyn for<'a> Fn(
            EnvironmentBuilder<FinderLoader<'a>>,
        ) -> oxblade::error::Result<EnvironmentBuilder<FinderLoader<'a>>>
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
    package_extensions: OnceLock<BladeExtensions>,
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
            package_extensions: OnceLock::new(),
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
    /// The callback runs after package extensions when configuring a render. Parser-affecting
    /// registrations are part of the compilation cache key.
    pub fn extend(
        mut self,
        configure: impl for<'a> Fn(
            EnvironmentBuilder<FinderLoader<'a>>,
        ) -> EnvironmentBuilder<FinderLoader<'a>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.extensions
            .push(Box::new(move |builder| Ok(configure(builder))));
        self
    }

    /// Registers an independently renderable region directive pair.
    ///
    /// Register trusted loader keys with `extend(|builder| builder.region_view(...))`.
    /// Packages can make both registrations in their extension snapshot. Collisions with
    /// another directive are reported when the engine configures rendering or checking.
    pub fn region_fn(
        mut self,
        open: &str,
        close: &str,
        registration: oxblade::region::Registration,
        callback: impl for<'r, 'a> Fn(
            &mut oxblade::region::Region<'r, 'a>,
        ) -> oxblade::error::Result<()>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let open = open.to_owned();
        let close = close.to_owned();
        let callback = Arc::new(callback);
        self.extensions.push(Box::new(move |builder| {
            let callback = Arc::clone(&callback);
            builder.region_fn(&open, &close, registration, move |region| callback(region))
        }));
        self
    }

    /// Registers an application handler for a component tag prefix.
    ///
    /// See [`EnvironmentBuilder::component_prefix`] for resolution order and handler inputs.
    pub fn component_prefix(
        self,
        prefix: impl Into<String>,
        render: impl Fn(
            &str,
            &str,
            &ComponentContext<'_, '_>,
            &mut Output,
        ) -> oxblade::error::Result<PrefixComponentRender>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let prefix = prefix.into();
        let render = Arc::new(render);
        self.extend(move |builder| {
            let render = Arc::clone(&render);
            builder.component_prefix(&prefix, move |name, suffix, context, out| {
                render(name, suffix, context, out)
            })
        })
    }

    /// Maps a custom tag namespace to the equivalent Blade component prefix.
    ///
    /// See [`EnvironmentBuilder::tag_namespace`] for spelling rules and resolution.
    pub fn tag_namespace(
        self,
        namespace: impl Into<String>,
        prefix: impl Into<String>,
    ) -> oxblade::error::Result<Self> {
        let registration = TagNamespace::new(namespace, prefix)?;
        Ok(self.extend(move |builder| builder.with_tag_namespace(registration.clone())))
    }

    pub(crate) fn boot_packages(&self, config: &Config) -> laravel::Result<()> {
        if let Some(extensions) =
            crate::packages::build(config).map_err(|error| crate::fail(message(&error)))?
        {
            self.package_extensions
                .set(extensions)
                .map_err(|_| crate::fail("Blade package extensions already booted"))?;
        }
        Ok(())
    }

    pub(crate) fn configure<'a>(
        &self,
        mut builder: EnvironmentBuilder<FinderLoader<'a>>,
    ) -> oxblade::error::Result<EnvironmentBuilder<FinderLoader<'a>>> {
        if let Some(extensions) = self.package_extensions.get() {
            builder = builder.with_registrations_from(extensions);
        }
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
            builder = extension(builder)?;
        }
        Ok(builder)
    }

    /// Exposes a boot-resolved service as serializable view data for `@inject`.
    ///
    /// Declare the service on the provider with the same name. The projection runs when the
    /// template requests the service and can expose only the fields intended for templates.
    ///
    /// The projection and any custom serialization code must use bounded stack space.
    /// The returned value must be safe to drop even if serialization rejects it.
    /// Return a stack-safe wrapper if the projected data needs custom disposal.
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
                let projected = project(&service);
                let tree = oxblade::data_json::serialize_model(&projected, false)?;
                Ok(owned_json(tree.value))
            }),
        );
        self
    }
}

impl Engine for BladeEngine {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        let pending = take_pending_render(template.name());
        let rendered = self.render_template(
            template,
            pending.as_ref().and_then(|pending| pending.budget.as_ref()),
        )?;
        let html = match rendered {
            RenderedView::Html(html) => html,
            RenderedView::PlainText(text) => {
                if let Some(pending) = pending {
                    pending.plain_text.set(Some(text));
                    return Ok(Html::raw(""));
                }
                // Laravel expects its Html carrier for every Engine render, even mail text.
                Html::raw(text)
            }
        };
        Ok(html)
    }
}

impl BladeEngine {
    fn render_template(
        &self,
        template: &Template<'_>,
        inherited_budget: Option<&RenderBudget>,
    ) -> laravel::Result<RenderedView> {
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
        let source_layers = template.data_layers();
        for fields in [
            source_layers.shared,
            source_layers.request,
            source_layers.view,
        ]
        .into_iter()
        .chain(template.old_input())
        {
            input::validate_map(fields)?;
        }
        let mut builder = helpers::register(
            Environment::builder(loader)
                .options(self.options)
                .debug_directives(template.debug())
                .shared_layers(3)
                .plain_text(template.is_plain_text() && mail == MailFormat::Html)
                .condition_helper("feature")
                .map_err(|error| {
                    TemplateError::new(message(&error), template.path()).caused_by(error)
                })?,
            self,
            template,
            #[cfg(feature = "mail")]
            mail,
        );
        builder = self
            .translations
            .configure(builder, template.config())
            .map_err(|error| {
                TemplateError::new(message(&error), template.path()).caused_by(error)
            })?;
        let env = self
            .configure(builder)
            .map_err(|error| TemplateError::new(message(&error), template.path()).caused_by(error))?
            .build();
        let plain_text = env.is_plain_text();
        #[cfg(feature = "mail")]
        let plain_text = plain_text || mail == MailFormat::Text;
        let output = |html: Html| {
            if plain_text {
                RenderedView::PlainText(html.into_string())
            } else {
                RenderedView::Html(html)
            }
        };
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
            return Ok(output(Html::raw("")));
        }
        let operation = source_layers
            .markup
            .iter()
            .find(|(name, _)| name == VIEW_OPERATION)
            .map(|(_, markup)| serde_json::from_str::<Operation>(markup.as_str()))
            .transpose()?;
        let budget = match inherited_budget {
            Some(budget) => budget.with_ceiling(self.options.limits),
            None => RenderBudget::new(self.options.limits),
        };
        let each = if matches!(operation, Some(Operation::Each)) {
            Some(take_each_input().ok_or_else(|| fault("missing repeated view data"))?)
        } else {
            None
        };
        if let Some(EachInput::Html(html)) = &each {
            budget.charge_output(html.as_str().len())?;
            return Ok(output(operation_response(html.as_str().to_owned())));
        }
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
            budget: &budget,
            limits: self.options.limits,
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
                return Ok(output(operation_response(wire)));
            }
            Some(Operation::Fragments(ref names)) => {
                let names = names
                    .as_ref()
                    .map(|names| names.iter().map(String::as_str).collect::<Vec<_>>());
                env.render_fragment_layers(name, layers, &request, names.as_deref())
            }
            Some(Operation::Each) => {
                let Some(EachInput::Items { items, binding }) = &each else {
                    return Err(fault("missing repeated view collection").into());
                };
                env.render_each_layers(name, Value::Json(items), binding, None, layers, &request)
            }
            None => env.render_layers(name, layers, &request, template.block()),
        }
        .map_err(diagnose)?;

        if operation.is_some() {
            return Ok(output(operation_response(rendered)));
        }

        #[cfg(feature = "mail")]
        let mut rendered = rendered;
        #[cfg(feature = "mail")]
        if status.used_mail_layout.get() && template.block().is_none() {
            let theme = source_layers
                .markup
                .iter()
                .find(|(key, _)| key == MAIL_THEME)
                .map(|(_, theme)| theme.as_str());
            let format = match mail {
                MailFormat::Html => oxblade_mail::engine::Format::Html,
                MailFormat::Text => oxblade_mail::engine::Format::Text,
            };
            let finished = format
                .finish_bounded(&rendered, theme, budget.remaining_output())
                .map_err(|error| {
                    diagnose(oxblade::error::Error::new(
                        oxblade::error::ErrorKind::Limit,
                        error.to_string(),
                        None,
                    ))
                })?;
            budget.charge_output(finished.len()).map_err(diagnose)?;
            rendered = finished;
        }

        Ok(if plain_text {
            RenderedView::PlainText(rendered)
        } else {
            RenderedView::Html(Html::raw(rendered))
        })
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
    budget: &'a RenderBudget,
    limits: Limits,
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
            budget: Some(self.budget.clone()),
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

    fn limits(&self) -> Limits {
        Limits {
            output: self.budget.remaining_output(),
            expansion: self.budget.remaining_expansion(),
            ..self.limits
        }
    }

    fn render_links(&self, name: &str, data: ValueMap<'a>) -> oxblade::error::Result<String> {
        self.env.render_layers(
            name,
            [
                ValueMap::new(),
                borrowed_map(self.layers.shared),
                borrowed_map(self.layers.request),
                data,
            ],
            &self.request(),
            None,
        )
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
/// Supply a view with bounded data and attached old input because it is cloned here.
#[cfg(feature = "mail")]
pub fn markdown_mail(
    message: laravel::mail::Message,
    view: laravel::view::View,
) -> laravel::mail::Message {
    let text = view.clone().with_html(TEXT_MAIL, Html::raw(""));
    message.html(view).text(text)
}
