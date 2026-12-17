use std::{
    borrow::Cow,
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak},
};

use laravel::{
    config::Config,
    context::{self, Context},
    view::{Engine, Html, Template, TemplateError, ViewFinder},
};
#[cfg(feature = "mail")]
use oxblade::error::LimitDiagnostic;
use oxblade::{
    engine::{
        Environment, EnvironmentBuilder, Limits, Options, RenderBudget, RequestContext,
        SharedBudget,
    },
    eval::Helper,
    extend::{ComponentContext, Output, PrefixComponentRender},
    lexer::TagNamespace,
    region::{RegionEntry, RegionIdentity, RegionSelection, RegionState, SelectionDescriptor},
    value::{Value, ValueMap},
};
use serde::Serialize;
use serde_json::{Map, Value as Json};

use crate::{
    BladeExtensions, InjectedServices, RouteAliases, TRUST_KEY, TrustedNodes,
    commands::COMPILE_ONLY,
    finder::{Cache, FinderLoader, Locations, MailFormat, RootView, message},
    helpers::{self, HelperFacts, fault, owned_json},
    input,
    nested::{RegionOrigins, RenderMode, RenderProduct, RenderedView, take_pending_render},
    pagination::{PaginationRuntime, template_value},
    recipe::{BodyFingerprint, Capture, CapturedRecipe, RecipeData},
    trust::{Layers, data_field},
    views::{EachInput, Operation, VIEW_OPERATION, operation_response, take_each_input},
};

#[cfg(feature = "mail")]
const TEXT_MAIL: &str = "__oxblade_mail_text";
#[cfg(feature = "mail")]
const MAIL_THEME: &str = "__oxblade_mail_theme";

type AssetResolver = Arc<dyn Fn(&str) -> String + Send + Sync>;
type Extension = Arc<
    dyn for<'a> Fn(
            EnvironmentBuilder<FinderLoader<'a>>,
        ) -> oxblade::error::Result<EnvironmentBuilder<FinderLoader<'a>>>
        + Send
        + Sync,
>;
type ConfigReader = Arc<dyn Fn(&Config) -> Json + Send + Sync>;

/// A Laravel engine for files with the `.blade.html` extension.
pub struct BladeEngine {
    /// Boxed so `BladeEngine` stays free of inline interior mutability, as it was in 0.3.3.
    pub(crate) registered: Box<OnceLock<Weak<BladeEngine>>>,
    cache: Arc<Cache>,
    options: Options,
    translations: Arc<crate::translation::TranslationRuntime>,
    pub(crate) routes: Arc<RouteAliases>,
    pub(crate) assets: Option<AssetResolver>,
    pub(crate) auth_user: String,
    pub(crate) ability_keys: Arc<BTreeMap<String, String>>,
    pub(crate) config: BTreeMap<String, ConfigReader>,
    services: BTreeMap<String, Helper>,
    helpers: BTreeMap<String, Helper>,
    extensions: Vec<Extension>,
    package_extensions: Arc<OnceLock<BladeExtensions>>,
    pub(crate) namespaces: BTreeMap<String, PathBuf>,
    pub(crate) locations: Vec<PathBuf>,
    pub(crate) prepended_locations: Vec<PathBuf>,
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
            registered: Box::default(),
            cache: Arc::default(),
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
            package_extensions: Arc::default(),
            namespaces: BTreeMap::new(),
            locations: Vec::new(),
            prepended_locations: Vec::new(),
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

    /// Starts a shared allowance using this engine's configured response limits.
    ///
    /// Create a fresh handle for each discovery phase. The actual engine and
    /// environment used for a render can still apply tighter limits.
    pub fn shared_budget(&self) -> SharedBudget {
        SharedBudget::new(self.options.limits)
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
    /// Fallback locations are searched in registration order after any prepended directories
    /// and the app's view directory.
    /// The framework's top-level view entry point uses its own registered locations.
    pub fn location(mut self, directory: impl Into<PathBuf>) -> Self {
        self.locations.push(directory.into());
        self
    }

    /// Adds an unnamespaced directory before the app's view directory, like Laravel's
    /// `View::prependLocation`. The last prepended directory is searched first.
    ///
    /// Applies to nested Blade lookups and console discovery. Named namespaces and the
    /// framework's top-level view entry point keep their own search paths.
    /// Relative directories resolve against the application's base path.
    ///
    /// ```
    /// use oxblade_laravel::BladeEngine;
    ///
    /// let engine = BladeEngine::new()
    ///     .prepend_location("themes/default")
    ///     .prepend_location("themes/active")
    ///     .location("resources/shared-views");
    /// ```
    pub fn prepend_location(mut self, directory: impl Into<PathBuf>) -> Self {
        self.prepended_locations.push(directory.into());
        self.cache = Arc::default();
        self
    }

    fn search_locations<'a>(&'a self, config: &'a Config) -> Locations<'a> {
        Locations {
            base: &config.app.base_path,
            prepended: &self.prepended_locations,
            appended: &self.locations,
        }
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
            .push(Arc::new(move |builder| Ok(configure(builder))));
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
        self.extensions.push(Arc::new(move |builder| {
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
        self.component_prefix_with_options(
            prefix,
            oxblade::extend::PrefixComponentOptions::default(),
            render,
        )
    }

    /// Registers an application handler for a component tag prefix with custom options.
    ///
    /// See [`EnvironmentBuilder::component_prefix_with_options`] for option semantics.
    pub fn component_prefix_with_options(
        self,
        prefix: impl Into<String>,
        options: oxblade::extend::PrefixComponentOptions,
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
            builder.component_prefix_with_options(
                &prefix,
                options,
                move |name, suffix, context, out| render(name, suffix, context, out),
            )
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

    /// Registers method adapters for template receivers (produced by `#[oxblade::methods]`).
    ///
    /// Registered methods are available to both template rendering and `blade:check`.
    pub fn methods(
        self,
        methods: impl IntoIterator<Item = oxblade::render::components::MethodRegistration>,
    ) -> Self {
        let registrations: Vec<_> = methods.into_iter().collect();
        self.extend(move |builder| builder.methods(registrations.iter().copied()))
    }

    /// Registers a static template check callback invoked during `blade:check`.
    ///
    /// Callbacks run once per checked template after the built-in checks. Packages can also
    /// register checks on [`BladeExtensions`] via [`crate::register_blade_extensions`].
    ///
    /// ```
    /// use oxblade::check::HtmlAttributeValue;
    /// use oxblade_laravel::BladeEngine;
    ///
    /// let _engine = BladeEngine::new().template_check(|cx| {
    ///     for &attr in cx.html_attributes() {
    ///         if attr.name == "wire:click"
    ///             && matches!(attr.value, Some(HtmlAttributeValue::Literal { raw: "", .. }))
    ///         {
    ///             cx.error("wire.empty-action", attr.span, "wire:click cannot be empty");
    ///         }
    ///     }
    /// });
    /// ```
    #[cfg(feature = "check")]
    pub fn template_check(
        self,
        check: impl Fn(&mut oxblade::check::TemplateCheckContext<'_, '_>) + Send + Sync + 'static,
    ) -> Self {
        let check: oxblade::check::TemplateCheck = Arc::new(check);
        self.extend(move |builder| builder.add_template_check(Arc::clone(&check)))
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

struct FrameworkRenderState {
    pending: Option<crate::nested::PendingRender>,
    native_values: Option<ValueMap<'static>>,
    attached: Option<RenderBudget>,
    explicit_response: bool,
    mode: RenderMode,
}

impl BladeEngine {
    #[inline(never)]
    fn begin_framework_render(&self, name: &str) -> Box<FrameworkRenderState> {
        let mut pending = take_pending_render(name);
        let native_values = pending.as_mut().and_then(|pending| pending.values.take());
        let response = crate::recipe::claim_response(name);
        let is_recorded = response.is_some();
        let explicit_response = pending.is_some() || is_recorded;
        let attached = response.and_then(|response| {
            response.budget(|| {
                pending
                    .as_ref()
                    .and_then(|pending| pending.budget.as_ref())
                    .cloned()
                    .unwrap_or_else(|| RenderBudget::new(self.options.limits))
            })
        });
        let mode = pending.as_ref().map_or(
            if is_recorded {
                RenderMode::Response
            } else {
                RenderMode::Value
            },
            |pending| pending.mode,
        );
        Box::new(FrameworkRenderState {
            pending,
            native_values,
            attached,
            explicit_response,
            mode,
        })
    }

    #[inline(never)]
    fn finish_framework_render(
        pending: Option<crate::nested::PendingRender>,
        rendered: RenderProduct,
    ) -> laravel::Result<Html> {
        if let Some(pending) = pending {
            // Attest that the registered engine forwarded this invocation's Blade result.
            return Ok(pending.complete(rendered));
        }
        Ok(match rendered.value()? {
            RenderedView::Html(html) => html,
            // Laravel expects its Html carrier for every Engine render, even mail text.
            RenderedView::PlainText(text) => Html::raw(text),
        })
    }
}

impl Engine for BladeEngine {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        let mut state = self.begin_framework_render(template.name());
        let native_values = state.native_values.take();
        let budget = state
            .attached
            .as_ref()
            .or_else(|| state.pending.as_ref().and_then(|p| p.budget.as_ref()));
        let rendered = self.render_framework_template(
            template,
            budget,
            native_values,
            state.explicit_response,
            state.mode,
        )?;
        Self::finish_framework_render(state.pending, rendered)
    }
}

impl BladeEngine {
    pub(crate) fn region_budget(&self, budget: Option<&RenderBudget>) -> RenderBudget {
        budget.map_or_else(
            || RenderBudget::new(self.options.limits),
            |budget| budget.with_ceiling(self.options.limits),
        )
    }

    pub(crate) fn remint(
        &self,
        finder: &Arc<ViewFinder>,
        config: &Config,
        descriptor: &SelectionDescriptor,
        entry: RegionEntry,
    ) -> laravel::Result<(RegionSelection, RegionIdentity)> {
        let (environment, identity) =
            self.region_preflight_environment(finder, config, descriptor.is_plain_text())?;
        let selection = entry
            .remint(&environment, descriptor)
            .map_err(region_diagnostic)?;
        Ok((selection, identity))
    }

    pub(crate) fn check_selection(
        &self,
        finder: &Arc<ViewFinder>,
        config: &Config,
        selection: &RegionSelection,
        entry: RegionEntry,
    ) -> laravel::Result<()> {
        let (environment, _) =
            self.region_preflight_environment(finder, config, selection.is_plain_text())?;
        entry
            .check_selection(&environment, selection)
            .map_err(region_diagnostic)?;
        Ok(())
    }

    fn region_preflight_environment<'a>(
        &'a self,
        finder: &Arc<ViewFinder>,
        config: &'a Config,
        plain_text: bool,
    ) -> laravel::Result<(Environment<FinderLoader<'a>>, RegionIdentity)> {
        let loader = FinderLoader::without_root(
            finder,
            config.app.debug,
            &self.cache,
            self.search_locations(config),
        );
        let identity = loader.region_identity();
        let builder = self
            .environment_builder(
                loader,
                config,
                &Arc::default(),
                plain_text,
                MailFormat::Html,
            )
            .map_err(region_diagnostic)?
            .region_identity(identity);
        // Match selected rendering: an explicitly recorded text mode stays text
        // even when an application extension normally sets another default.
        let builder = if plain_text {
            builder.plain_text(true)
        } else {
            builder
        };
        Ok((builder.build(), identity))
    }

    pub(crate) fn render_selected(
        &self,
        finder: &Arc<ViewFinder>,
        config: &Config,
        selected: SelectedRegion<'_, '_>,
        mode: RenderMode,
        native_values: Option<ValueMap<'static>>,
    ) -> laravel::Result<RenderProduct> {
        let loader = FinderLoader::without_root(
            finder,
            config.app.debug,
            &self.cache,
            self.search_locations(config),
        );
        let empty = Map::new();
        self.render_template(Box::new(RenderInput {
            loader,
            name: "",
            path: Path::new("<Blade region>"),
            block: None,
            plain_text: selected.selection.is_plain_text(),
            layers: Layers {
                shared: &empty,
                request: &empty,
                view: &empty,
                markup: &[],
            },
            config,
            old_input: None,
            framework: None,
            replay: None,
            inherited_budget: None,
            native_values,
            capture: None,
            selected: Some(selected),
            bind_region_selections: true,
            mode,
        }))
    }

    fn environment_builder<'a>(
        &self,
        loader: FinderLoader<'a>,
        config: &Config,
        facts: &Arc<OnceLock<HelperFacts>>,
        plain_text: bool,
        mail: MailFormat,
    ) -> oxblade::error::Result<EnvironmentBuilder<FinderLoader<'a>>> {
        let builder = helpers::register(
            Environment::builder(loader)
                .options(self.options)
                .debug_directives(config.app.debug)
                .shared_layers(3)
                .plain_text(plain_text && mail == MailFormat::Html)
                .condition_helper("feature")?,
            self,
            config,
            facts,
            #[cfg(feature = "mail")]
            mail,
        );
        self.configure(self.translations.configure(builder, config)?)
    }

    pub(crate) fn warm_source(
        &self,
        config: &Config,
        source: &oxblade::loader::Source,
    ) -> laravel::Result<Arc<oxblade::compile::Program>> {
        let diagnostic = |error| TemplateError::new(message(&error), &source.name).caused_by(error);
        let facts = Arc::new(OnceLock::new());
        let env = self
            .environment_builder(
                FinderLoader::for_cache(&self.cache),
                config,
                &facts,
                false,
                MailFormat::Html,
            )
            .map_err(diagnostic)?
            .build();
        let mut sources = oxblade::span::SourceMap::new();
        let program = env.compile_source(source, &mut sources).map_err(|error| {
            let location = error.span.and_then(|span| sources.location(span));
            let diagnostic = diagnostic(error);
            if let Some(location) = location {
                diagnostic.line(location.line)
            } else {
                diagnostic
            }
        })?;
        Ok(program)
    }

    pub(crate) fn live_view_loader<'a>(
        &'a self,
        config: &'a Config,
        finder: &Arc<ViewFinder>,
    ) -> FinderLoader<'a> {
        FinderLoader::without_root(
            finder,
            config.app.debug,
            &self.cache,
            self.search_locations(config),
        )
    }

    #[inline(never)]
    fn prepare_framework_input<'a>(
        &'a self,
        template: &'a Template<'a>,
        read_source: &'a dyn Fn() -> laravel::Result<Cow<'static, str>>,
        inherited_budget: Option<&'a RenderBudget>,
        native_values: Option<ValueMap<'static>>,
        explicit_response: bool,
        mode: RenderMode,
    ) -> laravel::Result<Box<RenderInput<'a, 'a>>> {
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
        let layers: Layers<'_> = template.data_layers().into();
        let loader = FinderLoader::root(
            RootView {
                name: template.name(),
                path: template.path(),
                finder: template.finder(),
                debug: template.debug(),
                source: read_source,
            },
            &self.cache,
            mail,
            self.search_locations(template.config()),
        )?;
        let identity = loader.region_identity();
        let bind_region_selections = if explicit_response
            && mail == MailFormat::Html
            && identity.matches(identity)
            && !layers
                .markup
                .iter()
                .any(|(key, _)| matches!(key.as_str(), VIEW_OPERATION | COMPILE_ONLY))
            && let Some(engine) = self.registered.get()
            && Context::current().is_some()
        {
            RegionOrigins::record(&laravel::config(), template.finder(), identity, engine);
            true
        } else {
            false
        };
        let capture = crate::recipe::claim(template.name());
        Ok(Box::new(RenderInput {
            loader,
            name: template.name(),
            path: template.path(),
            block: template.block(),
            plain_text: template.is_plain_text(),
            layers,
            config: template.config(),
            old_input: template.old_input(),
            framework: Some(template),
            replay: None,
            inherited_budget,
            native_values,
            capture: capture.map(|capture| (capture, template.finder())),
            selected: None,
            bind_region_selections,
            mode,
        }))
    }

    #[inline(never)]
    fn render_framework_template(
        &self,
        template: &Template<'_>,
        inherited_budget: Option<&RenderBudget>,
        native_values: Option<ValueMap<'static>>,
        explicit_response: bool,
        mode: RenderMode,
    ) -> laravel::Result<RenderProduct> {
        let read_source = || template.source();
        let input = self.prepare_framework_input(
            template,
            &read_source,
            inherited_budget,
            native_values,
            explicit_response,
            mode,
        )?;
        self.render_template(input)
    }
}

fn response_body_text(
    response: oxblade::engine::PreparedResponse,
) -> oxblade::error::Result<String> {
    let body = oxblade::engine::__adapter_finalize_response(response);
    // Laravel's response path takes a UTF-8 body. Core builds it exclusively
    // from UTF-8 text and comments. Never use this for a template value.
    String::from_utf8(body.into_response_bytes())
        .map_err(|error| fault(format!("Blade response is not UTF-8: {error}")))
}

fn region_diagnostic(error: oxblade::error::Error) -> TemplateError {
    TemplateError::new(&error.message, "<Blade region>").caused_by(error)
}

struct RenderInput<'a, 'facts> {
    loader: FinderLoader<'a>,
    name: &'a str,
    path: &'a Path,
    block: Option<&'a str>,
    plain_text: bool,
    layers: Layers<'a>,
    config: &'a Config,
    old_input: Option<&'a Map<String, Json>>,
    framework: Option<&'a Template<'a>>,
    replay: Option<&'a RecipeData>,
    inherited_budget: Option<&'a RenderBudget>,
    native_values: Option<ValueMap<'static>>,
    capture: Option<(Capture, &'a Arc<ViewFinder>)>,
    selected: Option<SelectedRegion<'a, 'facts>>,
    bind_region_selections: bool,
    mode: RenderMode,
}

pub(crate) struct SelectedRegion<'a, 'facts> {
    pub(crate) selection: &'a RegionSelection,
    pub(crate) state: &'a RegionState,
    pub(crate) request: &'a RequestContext<'facts>,
    pub(crate) entry: RegionEntry,
}

impl BladeEngine {
    fn for_replay(&self) -> Self {
        Self {
            registered: Box::default(),
            cache: Arc::clone(&self.cache),
            options: self.options,
            translations: Arc::clone(&self.translations),
            routes: Arc::clone(&self.routes),
            assets: self.assets.clone(),
            auth_user: self.auth_user.clone(),
            ability_keys: Arc::clone(&self.ability_keys),
            config: self.config.clone(),
            services: self.services.clone(),
            helpers: self.helpers.clone(),
            extensions: self.extensions.clone(),
            package_extensions: Arc::clone(&self.package_extensions),
            namespaces: self.namespaces.clone(),
            locations: self.locations.clone(),
            prepended_locations: self.prepended_locations.clone(),
            catalogue: self.catalogue.clone(),
        }
    }

    pub(crate) fn render_recipe(
        &self,
        data: &RecipeData,
        request: &RequestContext<'_>,
    ) -> laravel::Result<RenderedView> {
        let loader = FinderLoader::recorded(
            &data.name,
            &data.finder,
            data.config.app.debug,
            data.source.clone(),
            &self.cache,
            self.search_locations(&data.config),
        );
        self.render_template(Box::new(RenderInput {
            loader,
            name: &data.name,
            path: &data.path,
            block: data.block.as_deref(),
            plain_text: data.plain_text,
            layers: data.layers(),
            config: &data.config,
            old_input: data.old_input.as_ref(),
            framework: None,
            replay: Some(data),
            inherited_budget: request.budget.as_ref(),
            native_values: None,
            capture: None,
            selected: None,
            bind_region_selections: data.bind_region_selections,
            mode: RenderMode::Value,
        }))?
        .value()
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn build_render_environment<'a>(
        &self,
        loader: FinderLoader<'a>,
        config: &Config,
        facts: &Arc<OnceLock<HelperFacts>>,
        plain_text: bool,
        mail: MailFormat,
        bind_region_selections: bool,
        preserve_plain_text: bool,
        path: &Path,
    ) -> laravel::Result<Box<Environment<FinderLoader<'a>>>> {
        let identity = loader.region_identity();
        let builder = self
            .environment_builder(loader, config, facts, plain_text, mail)
            .map_err(|error| TemplateError::new(message(&error), path).caused_by(error))?;
        let builder = if bind_region_selections {
            builder.region_identity(identity)
        } else {
            builder.unbound_region_selections()
        };
        // A replay or a selected render preserves the recorded output mode.
        // Ordinary mail gives the application builder the final say, as in 0.3.2.
        let env = if plain_text && preserve_plain_text && mail == MailFormat::Html {
            builder.plain_text(true)
        } else {
            builder
        }
        .build();
        Ok(Box::new(env))
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn render_selected_region(
        &self,
        env: &Environment<FinderLoader<'_>>,
        facts: &Arc<OnceLock<HelperFacts>>,
        selected: SelectedRegion<'_, '_>,
        native_values: Option<ValueMap<'static>>,
        mode: RenderMode,
        plain_text: bool,
        status: &crate::finder::RenderStatus,
        path: &Path,
    ) -> laravel::Result<RenderProduct> {
        let diagnose = |error| {
            status
                .diagnosis
                .take()
                .unwrap_or_else(|| TemplateError::new(message(&error), path).caused_by(error))
        };
        let request = selected
            .entry
            .bind_request_for_render(env, selected.request, self.options.limits)
            .map_err(diagnose)?;
        let budget = request
            .budget
            .as_ref()
            .ok_or_else(|| fault("missing region budget"))?;
        let prepared = HelperFacts::from_request(&request, budget).map_err(diagnose)?;
        let _route_alias =
            crate::routing::RouteAliasScope::enter(prepared.route_alias().map(str::to_owned));
        facts
            .set(prepared)
            .map_err(|_| fault("Blade helper facts are already prepared"))?;
        let top_level = native_values
            .filter(|values| !values.is_empty())
            .map(oxblade::value::__rebind_static_layer)
            .transpose()
            .map_err(diagnose)?;
        if mode == RenderMode::Marked {
            let marked = match top_level {
                Some(top_level) => selected.entry.__adapter_render_marked_with_top_level(
                    env,
                    selected.selection,
                    selected.state,
                    top_level,
                    &request,
                ),
                None => {
                    selected
                        .entry
                        .render_marked(env, selected.selection, selected.state, &request)
                }
            };
            return marked
                .map(RenderProduct::Marked)
                .map_err(|error| diagnose(error).into());
        }
        let rendered = if mode == RenderMode::Response {
            match top_level {
                Some(top_level) => selected.entry.__adapter_prepare_response_with_top_level(
                    env,
                    selected.selection,
                    selected.state,
                    top_level,
                    &request,
                ),
                None => selected.entry.__adapter_prepare_response(
                    env,
                    selected.selection,
                    selected.state,
                    &request,
                ),
            }
            .and_then(response_body_text)
        } else {
            match top_level {
                Some(top_level) => selected.entry.__adapter_render_with_top_level(
                    env,
                    selected.selection,
                    selected.state,
                    top_level,
                    &request,
                ),
                None => selected
                    .entry
                    .render(env, selected.selection, selected.state, &request),
            }
        }
        .map_err(diagnose)?;
        Ok(render_value_product(Html::raw(rendered), plain_text))
    }

    #[inline(never)]
    fn compile_only_view(
        env: &Environment<FinderLoader<'_>>,
        facts: &Arc<OnceLock<HelperFacts>>,
        name: &str,
        plain_text: bool,
        status: &crate::finder::RenderStatus,
        path: &Path,
    ) -> laravel::Result<RenderProduct> {
        let facts = helpers::prepared_facts(facts)?;
        let _route_alias =
            crate::routing::RouteAliasScope::enter(facts.route_alias().map(str::to_owned));
        if let Some(error) = env.compile_views([name]).into_iter().next() {
            return Err(status
                .diagnosis
                .take()
                .unwrap_or_else(|| TemplateError::new(message(&error), path).caused_by(error))
                .into());
        }
        Ok(render_value_product(Html::raw(""), plain_text))
    }

    #[inline(never)]
    fn collect_view_layers<'a>(
        config: &'a Config,
        source_layers: Layers<'a>,
        links: &'a RenderContext<'a, '_>,
    ) -> Vec<ValueMap<'a>> {
        #[cfg(feature = "mail")]
        let mail_defaults = oxblade::implicit::AdapterVariable::layer([
            (
                oxblade::implicit::AdapterVariable::AppName,
                Value::string(config.app.name.as_str()),
            ),
            (
                oxblade::implicit::AdapterVariable::AppUrl,
                Value::string(config.app.url.as_str()),
            ),
            (
                oxblade::implicit::AdapterVariable::AppLocale,
                Value::string("en"),
            ),
            (
                oxblade::implicit::AdapterVariable::Year,
                Value::Int(i64::from(
                    Context::current().map_or(1970, |_| laravel::now().year()),
                )),
            ),
        ]);
        #[cfg(not(feature = "mail"))]
        let mail_defaults = {
            let _ = config;
            ValueMap::new()
        };

        let mut layers = Vec::with_capacity(5);
        layers.push(mail_defaults);
        for layer in [
            source_layers.shared,
            source_layers.request,
            source_layers.view,
        ] {
            layers.push(
                layer
                    .iter()
                    .filter(|(name, _)| !reserved(name))
                    .map(|(name, value)| (name.clone(), links.value(value)))
                    .collect::<ValueMap<'_>>(),
            );
        }
        layers.push(
            source_layers
                .markup
                .iter()
                .filter(|(name, _)| !reserved(name))
                .map(|(key, value)| (key.clone(), Value::html(value.as_str())))
                .collect::<ValueMap<'_>>(),
        );
        layers
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn render_marked_view<'a>(
        env: &Environment<FinderLoader<'_>>,
        name: &str,
        layers: Vec<ValueMap<'a>>,
        native_values: Option<ValueMap<'static>>,
        request: &RequestContext<'a>,
        block: Option<&str>,
        plain_text: bool,
        mail: MailFormat,
        has_operation: bool,
        status: &crate::finder::RenderStatus,
        path: &Path,
    ) -> laravel::Result<RenderProduct> {
        let diagnose = |error| {
            status
                .diagnosis
                .take()
                .unwrap_or_else(|| TemplateError::new(message(&error), path).caused_by(error))
        };
        if plain_text || mail != MailFormat::Html || has_operation {
            return Err(diagnose(fault("this view cannot produce marked HTML")).into());
        }
        let marked = if let Some(values) = native_values.filter(|values| !values.is_empty()) {
            let top_level = oxblade::value::__rebind_static_layer(values).map_err(diagnose)?;
            env.__adapter_render_marked_layers_with_top_level(
                name, layers, top_level, request, block,
            )
        } else {
            env.render_marked_layers(name, layers, request, block)
        }
        .map_err(diagnose)?;
        #[cfg(feature = "mail")]
        if status.used_mail_layout.get() && block.is_none() {
            return Err(diagnose(fault("mail finalization cannot preserve marked HTML")).into());
        }
        Ok(RenderProduct::Marked(marked))
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn render_operation_view<'a>(
        env: &Environment<FinderLoader<'_>>,
        name: &str,
        operation: &Operation,
        each: Option<&'a EachInput>,
        layers: Vec<ValueMap<'a>>,
        request: &RequestContext<'a>,
        plain_text: bool,
        status: &crate::finder::RenderStatus,
        path: &Path,
    ) -> laravel::Result<RenderProduct> {
        let diagnose = |error| {
            status
                .diagnosis
                .take()
                .unwrap_or_else(|| TemplateError::new(message(&error), path).caused_by(error))
        };
        let rendered = match operation {
            Operation::Sections => {
                let sections = env
                    .render_section_layers(name, layers, request)
                    .map_err(diagnose)?;
                let wire = serde_json::to_string(&sections.into_iter().collect::<Vec<_>>())?;
                return Ok(render_value_product(operation_response(wire), plain_text));
            }
            Operation::Fragments(names) => {
                let names = names
                    .as_ref()
                    .map(|names| names.iter().map(String::as_str).collect::<Vec<_>>());
                env.render_fragment_layers(name, layers, request, names.as_deref())
            }
            Operation::Each => {
                let Some(EachInput::Items { items, binding }) = each else {
                    return Err(fault("missing repeated view collection").into());
                };
                env.render_each_layers(name, Value::Json(items), binding, None, layers, request)
            }
        }
        .map_err(diagnose)?;
        Ok(render_value_product(
            operation_response(rendered),
            plain_text,
        ))
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn render_response_view<'a>(
        env: &Environment<FinderLoader<'_>>,
        name: &str,
        layers: Vec<ValueMap<'a>>,
        request: &RequestContext<'a>,
        status: &crate::finder::RenderStatus,
        path: &Path,
    ) -> laravel::Result<String> {
        let diagnose = |error| {
            status
                .diagnosis
                .take()
                .unwrap_or_else(|| TemplateError::new(message(&error), path).caused_by(error))
        };
        env.__adapter_prepare_response(name, layers, request, None)
            .and_then(|prepared| {
                #[cfg(feature = "mail")]
                if status.used_mail_layout.get() {
                    return Ok(prepared.__adapter_discard_markers());
                }
                response_body_text(prepared)
            })
            .map_err(|error| diagnose(error).into())
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn render_plain_view<'a>(
        env: &Environment<FinderLoader<'_>>,
        name: &str,
        layers: Vec<ValueMap<'a>>,
        native_values: Option<ValueMap<'static>>,
        request: &RequestContext<'a>,
        block: Option<&str>,
        status: &crate::finder::RenderStatus,
        path: &Path,
    ) -> laravel::Result<String> {
        let diagnose = |error| {
            status
                .diagnosis
                .take()
                .unwrap_or_else(|| TemplateError::new(message(&error), path).caused_by(error))
        };
        if let Some(values) = native_values.filter(|values| !values.is_empty()) {
            let top_level = oxblade::value::__rebind_static_layer(values).map_err(diagnose)?;
            env.__adapter_render_layers_with_top_level(name, layers, top_level, request, block)
        } else {
            env.render_layers(name, layers, request, block)
        }
        .map_err(|error| diagnose(error).into())
    }

    #[cfg(feature = "mail")]
    #[inline(never)]
    fn finalize_mail_output(
        rendered: &str,
        source_layers: Layers<'_>,
        mail: MailFormat,
        budget: &RenderBudget,
        status: &crate::finder::RenderStatus,
        path: &Path,
    ) -> laravel::Result<String> {
        let diagnose = |error| {
            status
                .diagnosis
                .take()
                .unwrap_or_else(|| TemplateError::new(message(&error), path).caused_by(error))
        };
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
            .finish_bounded(rendered, theme, budget.remaining_output())
            .map_err(|_| diagnose(LimitDiagnostic::MailFinalization.error(None)))?;
        budget.charge_output(finished.len()).map_err(diagnose)?;
        Ok(finished)
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn record_capture(
        &self,
        capture: &Capture,
        finder: &Arc<ViewFinder>,
        source: crate::finder::LocatedSource,
        rendered: &str,
        name: &str,
        path: &Path,
        block: Option<&str>,
        plain_text: bool,
        bind_region_selections: bool,
        source_layers: Layers<'_>,
        old_input: Option<&Map<String, Json>>,
        saved_snapshot: Option<Map<String, Json>>,
        token_snapshot: Option<String>,
        session: Map<String, Json>,
        context: Map<String, Json>,
        locale: Option<String>,
    ) {
        if Context::current().is_some_and(|context| context.is_request())
            && input::validate_map(&session).is_ok()
            && input::validate_map(&context).is_ok()
        {
            capture.record(CapturedRecipe {
                body: BodyFingerprint::new(rendered.as_bytes()),
                engine: self.for_replay(),
                data: RecipeData {
                    name: name.into(),
                    path: path.into(),
                    finder: Arc::clone(finder),
                    source,
                    config: laravel::config(),
                    block: block.map(str::to_owned),
                    plain_text,
                    bind_region_selections,
                    shared: source_layers.shared.clone(),
                    request: source_layers.request.clone(),
                    view: source_layers.view.clone(),
                    markup: source_layers.markup.to_vec(),
                    old_input: old_input.cloned(),
                    saved_input: saved_snapshot,
                    token: token_snapshot,
                    session,
                    context,
                    locale,
                },
            });
        }
    }

    #[inline(never)]
    fn prepare_session_and_context<'a>(
        replay: Option<&'a RecipeData>,
        framework: Option<&Template<'_>>,
    ) -> SessionAndContext<'a> {
        if let Some(data) = replay {
            (Cow::Borrowed(&data.session), Cow::Borrowed(&data.context))
        } else {
            let session = framework
                .and_then(Template::session)
                .map(|session| {
                    let mut fields = session.all();
                    fields.insert("_token".into(), Json::String(session.token()));
                    fields
                })
                .unwrap_or_default();
            let context = Context::current()
                .map(|_| context::all())
                .unwrap_or_default();
            (Cow::Owned(session), Cow::Owned(context))
        }
    }

    #[inline(never)]
    fn prepare_view_render<'a>(
        &self,
        input: Box<RenderInput<'a, '_>>,
    ) -> laravel::Result<PreparedRender<'a>> {
        let RenderInput {
            loader,
            name,
            path,
            block,
            plain_text,
            layers: source_layers,
            config,
            old_input,
            framework,
            replay,
            inherited_budget,
            native_values,
            capture,
            selected,
            bind_region_selections,
            mode,
        } = *input;
        let mail = loader.mail;
        let status = loader.status.clone();
        let source = capture.as_ref().and_then(|_| loader.recorded_source());
        for fields in [
            source_layers.shared,
            source_layers.request,
            source_layers.view,
        ]
        .into_iter()
        .chain(old_input)
        {
            input::validate_map(fields)?;
        }
        let session_handle = framework.and_then(Template::session);
        let token = replay.map_or_else(
            || session_handle.as_ref().map(|session| session.token()),
            |data| data.token.clone(),
        );
        let saved_input = replay
            .map_or_else(
                || {
                    session_handle
                        .as_ref()
                        .and_then(|session| session.get::<Map<String, Json>>("_old_input"))
                },
                |data| data.saved_input.clone(),
            )
            .map(Arc::new);
        let capture = capture.filter(|_| {
            mail == MailFormat::Html
                && saved_input
                    .as_ref()
                    .is_none_or(|saved| input::validate_map(saved).is_ok())
        });
        let saved_snapshot = capture
            .as_ref()
            .and_then(|_| saved_input.as_deref().cloned());
        let token_snapshot = capture.as_ref().and_then(|_| token.clone());
        // Configure the builder once, preserving application helper overrides.
        // Selected facts are installed only after the final work ceiling is known.
        let facts = Arc::new(if selected.is_some() {
            OnceLock::new()
        } else {
            OnceLock::from(HelperFacts::from_view(
                source_layers,
                &self.auth_user,
                old_input,
                saved_input,
                token,
            ))
        });
        let env = self.build_render_environment(
            loader,
            config,
            &facts,
            plain_text,
            mail,
            bind_region_selections,
            replay.is_some() || selected.is_some(),
            path,
        )?;
        let plain_text = env.is_plain_text();
        #[cfg(feature = "mail")]
        let plain_text = plain_text || mail == MailFormat::Text;
        if let Some(selected) = selected {
            return Ok(PreparedRender::Done(self.render_selected_region(
                &env,
                &facts,
                selected,
                native_values,
                mode,
                plain_text,
                &status,
                path,
            )?));
        }
        if source_layers
            .markup
            .iter()
            .any(|(name, _)| name == COMPILE_ONLY)
        {
            return Ok(PreparedRender::Done(Self::compile_only_view(
                &env, &facts, name, plain_text, &status, path,
            )?));
        }
        let operation = source_layers
            .markup
            .iter()
            .find(|(name, _)| name == VIEW_OPERATION)
            .map(|(_, markup)| serde_json::from_str::<Operation>(markup.as_str()))
            .transpose()?;
        // Keep the effective work ceiling through pagination and replay. Only shared
        // budgets carry the extra structural ceiling outside the renderer.
        let budget = env.render_budget(inherited_budget, self.options.limits);
        let each = if matches!(operation, Some(Operation::Each)) {
            Some(take_each_input().ok_or_else(|| fault("missing repeated view data"))?)
        } else {
            None
        };
        if let Some(EachInput::Html(html)) = &each {
            budget.charge_output(html.as_str().len())?;
            return Ok(PreparedRender::Done(render_value_product(
                operation_response(html.as_str().to_owned()),
                plain_text,
            )));
        }
        let trust = TrustedNodes::resolve(source_layers);
        let (session, context) = Self::prepare_session_and_context(replay, framework);
        Ok(PreparedRender::Ready(Box::new(PreparedView {
            env,
            facts,
            name,
            path,
            block,
            plain_text,
            mail,
            status,
            source,
            source_layers,
            config,
            old_input,
            replay,
            native_values,
            capture,
            saved_snapshot,
            token_snapshot,
            bind_region_selections,
            mode,
            operation,
            budget,
            each,
            trust,
            session,
            context,
        })))
    }

    #[inline(never)]
    fn dispatch_prepared_render<'a>(
        prepared: &'a PreparedView<'_>,
        layers: Vec<ValueMap<'a>>,
        native_values: Option<ValueMap<'static>>,
        request: &RequestContext<'a>,
    ) -> laravel::Result<std::ops::ControlFlow<RenderProduct, String>> {
        if prepared.mode == RenderMode::Marked {
            return Ok(std::ops::ControlFlow::Break(Self::render_marked_view(
                &prepared.env,
                prepared.name,
                layers,
                native_values,
                request,
                prepared.block,
                prepared.plain_text,
                prepared.mail,
                prepared.operation.is_some(),
                &prepared.status,
                prepared.path,
            )?));
        }
        if let Some(ref operation) = prepared.operation {
            return Ok(std::ops::ControlFlow::Break(Self::render_operation_view(
                &prepared.env,
                prepared.name,
                operation,
                prepared.each.as_ref(),
                layers,
                request,
                prepared.plain_text,
                &prepared.status,
                prepared.path,
            )?));
        }
        let rendered = if prepared.mode == RenderMode::Response
            && !prepared.plain_text
            && prepared.mail == MailFormat::Html
            && prepared.block.is_none()
        {
            Self::render_response_view(
                &prepared.env,
                prepared.name,
                layers,
                request,
                &prepared.status,
                prepared.path,
            )?
        } else {
            Self::render_plain_view(
                &prepared.env,
                prepared.name,
                layers,
                native_values,
                request,
                prepared.block,
                &prepared.status,
                prepared.path,
            )?
        };
        Ok(std::ops::ControlFlow::Continue(rendered))
    }

    #[inline(never)]
    fn finish_template_render(
        &self,
        prepared: Box<PreparedView<'_>>,
        rendered: String,
        locale: Option<String>,
    ) -> laravel::Result<RenderProduct> {
        let prepared = *prepared;
        #[cfg(feature = "mail")]
        let rendered = if prepared.status.used_mail_layout.get() && prepared.block.is_none() {
            Self::finalize_mail_output(
                &rendered,
                prepared.source_layers,
                prepared.mail,
                &prepared.budget,
                &prepared.status,
                prepared.path,
            )?
        } else {
            rendered
        };
        if let (Some((capture, finder)), Some(source), Cow::Owned(session), Cow::Owned(context)) = (
            prepared.capture,
            prepared.source,
            prepared.session,
            prepared.context,
        ) {
            self.record_capture(
                &capture,
                finder,
                source,
                &rendered,
                prepared.name,
                prepared.path,
                prepared.block,
                prepared.plain_text,
                prepared.bind_region_selections,
                prepared.source_layers,
                prepared.old_input,
                prepared.saved_snapshot,
                prepared.token_snapshot,
                session,
                context,
                locale,
            );
        }
        Ok(render_value_product(
            Html::raw(rendered),
            prepared.plain_text,
        ))
    }

    #[inline(never)]
    fn render_template(&self, input: Box<RenderInput<'_, '_>>) -> laravel::Result<RenderProduct> {
        let mut prepared = match self.prepare_view_render(input)? {
            PreparedRender::Done(product) => return Ok(product),
            PreparedRender::Ready(prepared) => prepared,
        };
        let trust = std::mem::take(&mut prepared.trust);
        let native_values = prepared.native_values.take();
        let (rendered, locale) = {
            let facts = helpers::prepared_facts(&prepared.facts)?;
            let _route_alias =
                crate::routing::RouteAliasScope::enter(facts.route_alias().map(str::to_owned));
            let links = Box::new(RenderContext {
                env: &prepared.env,
                layers: prepared.source_layers,
                trust,
                session: &prepared.session,
                context: &prepared.context,
                environment: prepared.config.app.env.as_str(),
                auth_user: &self.auth_user,
                facts,
                budget: &prepared.budget,
                limits: self.options.limits,
                recorded_locale: prepared.replay.map(|data| data.locale.as_deref()),
                marked: !prepared.plain_text
                    && prepared.mail == MailFormat::Html
                    && prepared.operation.is_none()
                    && (prepared.mode == RenderMode::Marked
                        || (prepared.mode == RenderMode::Response && prepared.block.is_none())),
            });
            let layers = Self::collect_view_layers(prepared.config, prepared.source_layers, &links);
            let request = links.request_boxed();
            let rendered =
                match Self::dispatch_prepared_render(&prepared, layers, native_values, &request)? {
                    std::ops::ControlFlow::Break(product) => return Ok(product),
                    std::ops::ControlFlow::Continue(rendered) => rendered,
                };
            let locale = prepared
                .capture
                .as_ref()
                .and_then(|_| request.locale.clone());
            (rendered, locale)
        };
        self.finish_template_render(prepared, rendered, locale)
    }
}

type SessionAndContext<'a> = (Cow<'a, Map<String, Json>>, Cow<'a, Map<String, Json>>);

enum PreparedRender<'a> {
    Done(RenderProduct),
    Ready(Box<PreparedView<'a>>),
}

struct PreparedView<'a> {
    env: Box<Environment<FinderLoader<'a>>>,
    facts: Arc<OnceLock<HelperFacts>>,
    name: &'a str,
    path: &'a Path,
    block: Option<&'a str>,
    plain_text: bool,
    mail: MailFormat,
    status: std::rc::Rc<crate::finder::RenderStatus>,
    source: Option<crate::finder::LocatedSource>,
    source_layers: Layers<'a>,
    config: &'a Config,
    old_input: Option<&'a Map<String, Json>>,
    replay: Option<&'a RecipeData>,
    native_values: Option<ValueMap<'static>>,
    capture: Option<(Capture, &'a Arc<ViewFinder>)>,
    saved_snapshot: Option<Map<String, Json>>,
    token_snapshot: Option<String>,
    bind_region_selections: bool,
    mode: RenderMode,
    operation: Option<Operation>,
    budget: RenderBudget,
    each: Option<EachInput>,
    trust: TrustedNodes<'a>,
    session: Cow<'a, Map<String, Json>>,
    context: Cow<'a, Map<String, Json>>,
}

fn render_value_product(html: Html, plain_text: bool) -> RenderProduct {
    RenderProduct::Value(if plain_text {
        RenderedView::PlainText(html.into_string())
    } else {
        RenderedView::Html(html)
    })
}

struct RenderContext<'a, 'loader> {
    env: &'a Environment<FinderLoader<'loader>>,
    layers: Layers<'a>,
    trust: TrustedNodes<'a>,
    session: &'a Map<String, Json>,
    context: &'a Map<String, Json>,
    environment: &'a str,
    auth_user: &'a str,
    facts: &'a HelperFacts,
    budget: &'a RenderBudget,
    limits: Limits,
    recorded_locale: Option<Option<&'a str>>,
    marked: bool,
}

impl<'a> RenderContext<'a, '_> {
    #[inline(never)]
    fn request_boxed(&self) -> Box<RequestContext<'a>> {
        Box::new(self.request())
    }

    fn request(&self) -> RequestContext<'a> {
        let mut request = request_context(
            self.layers,
            self.auth_user,
            self.environment,
            self.session,
            self.context,
            self.recorded_locale
                .map_or_else(crate::translation::request_locale, |locale| {
                    locale.map(str::to_owned)
                }),
        );
        // Any callback can update a previously minted selection. Forward view
        // facts separately from permission to mint during this render.
        request.budget = Some(
            self.budget
                .clone()
                .with_region_facts(self.facts.view_facts(&request)),
        );
        request
    }

    fn link_layers(&self, data: ValueMap<'a>) -> [ValueMap<'a>; 4] {
        [
            ValueMap::new(),
            borrowed_map(self.layers.shared),
            borrowed_map(self.layers.request),
            data,
        ]
    }
}

pub(crate) fn request_context<'a>(
    layers: Layers<'a>,
    auth_user: &str,
    environment: &str,
    session: &'a Map<String, Json>,
    context: &'a Map<String, Json>,
    locale: Option<String>,
) -> RequestContext<'a> {
    let mut errors = data_field(layers, "form_errors")
        .and_then(Json::as_object)
        .map(borrowed_map)
        .unwrap_or_default();
    if let Some(default) = data_field(layers, "errors") {
        errors.insert("default".into(), Value::Json(default));
    }
    let mut request = RequestContext::default();
    request.environment = environment.to_owned();
    request.locale = locale;
    request.user = data_field(layers, auth_user)
        .filter(|user| !user.is_null())
        .map(Value::Json);
    request.session = borrowed_map(session);
    request.context = borrowed_map(context);
    request.errors = errors;
    request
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
        self.limits
            .with_output(self.budget.remaining_output())
            .with_expansion(self.budget.remaining_expansion())
            .with_work(self.budget.remaining_work())
    }

    fn render_links(&self, name: &str, data: ValueMap<'a>) -> oxblade::error::Result<String> {
        self.env.render_layers_without_bound_region_selections(
            name,
            self.link_layers(data),
            &self.request(),
        )
    }

    fn render_links_value(
        &self,
        name: &str,
        data: ValueMap<'a>,
    ) -> oxblade::error::Result<Value<'a>> {
        if !self.marked {
            return self.render_links(name, data).map(Value::html);
        }
        self.env
            .render_marked_layers_without_bound_region_selections(
                name,
                self.link_layers(data),
                &self.request(),
            )
            .map(Value::marked_html)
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
/// Laravel 0.4 does not expose its generated text format to custom engines. This uses a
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn exhausted_region_identities_do_not_grow_the_registry_across_renders() {
        let root = tempfile::tempdir().unwrap();
        let views_dir = root.path().join("resources/views");
        fs::create_dir_all(&views_dir).unwrap();
        fs::write(views_dir.join("page.blade.html"), "@piece()@endpiece").unwrap();
        let app = laravel::Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                providers.add(crate::BladeServiceProvider::new(|_| {
                    let engine = BladeEngine {
                        cache: Arc::new(Cache::exhausted()),
                        ..BladeEngine::new()
                    };
                    engine
                        .extend(|builder| builder.region_view("page"))
                        .region_fn(
                            "piece",
                            "endpiece",
                            oxblade::region::Registration::new("test", "1"),
                            |region| {
                                assert!(region.selection().is_some());
                                assert!(region.bound_selection().is_none());
                                region.out().raw("page")
                            },
                        )
                }));
            })
            .create();
        app.scope(async || {
            let config = laravel::config();
            let entries = RegionOrigins::entries_for(&config);
            for _ in 0..3 {
                assert_eq!(
                    crate::render_view_with_request(
                        &laravel::view::view("page", ()),
                        &RequestContext::default(),
                    )
                    .unwrap(),
                    RenderedView::Html(Html::raw("page"))
                );
                assert_eq!(RegionOrigins::entries_for(&config), entries);
            }
        })
        .await;
    }

    #[tokio::test]
    async fn changing_template_expansions_replace_the_compiled_finder_entry() {
        let root = tempfile::tempdir().unwrap();
        let views_dir = root.path().join("resources/views");
        fs::create_dir_all(&views_dir).unwrap();
        fs::write(views_dir.join("page.blade.html"), "@revision()").unwrap();

        let revision = Arc::new(AtomicUsize::new(0));
        let current = Arc::clone(&revision);
        let engine = Arc::new(BladeEngine::new().extend(move |builder| {
            builder
                .directive(
                    "revision",
                    format!("<p>{}</p>", current.load(Ordering::Relaxed)),
                )
                .unwrap()
        }));
        let cache = Arc::clone(&engine.cache);
        let app = laravel::Application::configure()
            .for_testing(root.path())
            .with_views(move |views, _| {
                views.engine("blade.html", Arc::clone(&engine));
            })
            .create();

        app.scope(async || {
            let page = laravel::view::view("page", ());
            for number in (0..1_000).chain([0]) {
                revision.store(number, Ordering::Relaxed);
                assert_eq!(page.render().unwrap().as_str(), format!("<p>{number}</p>"));
                assert_eq!(cache.compiled_count(), 1);
            }
        })
        .await;
    }
}
