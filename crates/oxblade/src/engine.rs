//! Public configuration and entry points for the template engine.

use std::sync::Arc;

use crate::{
    error::Result,
    eval::{Evaluator, Helper, Services},
    lexer::DirectiveTable,
    loader::Loader,
    render::Renderer,
    value::{Value, ValueMap},
};

/// Per-render resource limits.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum nested view renders, including the entry view.
    pub depth: usize,
    /// Maximum HTML bytes written, including intermediate captures.
    pub output: usize,
    /// Total loop iterations across the render.
    pub iterations: usize,
    /// Maximum items in an expanded collection.
    pub expansion: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: 64,
            output: 8 * 1024 * 1024,
            iterations: 100_000,
            expansion: 100_000,
        }
    }
}

/// Options shared by renders from one environment.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Whether escaped echoes encode existing HTML entities again.
    pub double_encode: bool,
    /// Resource limits.
    pub limits: Limits,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            double_encode: true,
            limits: Limits::default(),
        }
    }
}

/// Request state supplied explicitly by the caller.
#[derive(Clone, Debug)]
pub struct RequestContext<'a> {
    /// Current application environment.
    pub environment: String,
    /// Session values, including the optional CSRF token at `_token`.
    pub session: ValueMap<'a>,
    /// Previously submitted form fields.
    pub old_input: ValueMap<'a>,
    /// Request context keys.
    pub context: ValueMap<'a>,
    /// Validation errors by bag and field, with a list of messages per field.
    pub errors: ValueMap<'a>,
    /// Current authenticated user, if any.
    pub user: Option<Value<'a>>,
    /// Explicit results of application ability checks.
    pub abilities: indexmap::IndexMap<String, bool>,
}

impl Default for RequestContext<'_> {
    fn default() -> Self {
        Self {
            environment: "production".into(),
            session: Default::default(),
            old_input: Default::default(),
            context: Default::default(),
            errors: Default::default(),
            user: None,
            abilities: Default::default(),
        }
    }
}

/// An environment with its own view loader, registry and rendering options.
pub struct Environment<L> {
    pub(crate) loader: L,
    pub(crate) options: Options,
    pub(crate) directives: DirectiveTable,
    pub(crate) aliases: indexmap::IndexMap<String, String>,
    pub(crate) helpers: Arc<indexmap::IndexMap<String, Helper>>,
    pub(crate) injections: indexmap::IndexMap<String, Helper>,
    #[cfg(feature = "dev-wpfmt")]
    pub(crate) clock: Option<crate::eval::Clock>,
}

impl<L: Loader> Environment<L> {
    /// Starts configuring an environment for the supplied loader.
    pub fn builder(loader: L) -> EnvironmentBuilder<L> {
        EnvironmentBuilder(Self {
            loader,
            options: Options::default(),
            directives: DirectiveTable::new(),
            aliases: Default::default(),
            helpers: Arc::default(),
            injections: Default::default(),
            #[cfg(feature = "dev-wpfmt")]
            clock: None,
        })
    }

    /// Renders a view with one layer of values and default request context.
    pub fn render<'a>(&self, name: &str, data: ValueMap<'a>) -> Result<String> {
        self.render_layers(name, [data], &RequestContext::default(), None)
    }

    /// Renders a view with layers in ascending priority and an optional fragment.
    ///
    /// An absent fragment returns the complete rendered view.
    pub fn render_layers<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
        fragment: Option<&str>,
    ) -> Result<String> {
        let mut shared = ValueMap::new();
        shared.insert(
            "errors".into(),
            crate::render::errors::error_bag(request.errors.clone(), "default"),
        );
        if let Some(user) = &request.user {
            shared.insert("user".into(), user.clone());
        }
        let layers = std::iter::once(shared).chain(layers).collect();
        let services = Services {
            helpers: Arc::clone(&self.helpers),
            session: request.session.clone(),
            old_input: request.old_input.clone(),
            context: request.context.clone(),
            #[cfg(feature = "dev-wpfmt")]
            clock: self.clock.clone(),
        };
        let eval = Evaluator::configured(
            layers,
            services,
            self.options.limits.iterations,
            self.options.limits.expansion,
            self.options.limits.output,
        );
        Renderer::new(self, request).render(name, eval, fragment)
    }
}

/// Configures the loader's engine before rendering.
pub struct EnvironmentBuilder<L>(Environment<L>);

impl<L: Loader> EnvironmentBuilder<L> {
    /// Sets rendering options.
    pub fn options(mut self, options: Options) -> Self {
        self.0.options = options;
        self
    }

    /// Registers a custom function.
    pub fn helper(mut self, name: impl Into<String>, helper: Helper) -> Self {
        Arc::make_mut(&mut self.0.helpers).insert(name.into(), helper);
        self
    }

    /// Registers a factory for the type named in an `@inject` declaration.
    pub fn service(mut self, ty: impl Into<String>, factory: Helper) -> Self {
        self.0.injections.insert(ty.into(), factory);
        self
    }

    /// Registers an include directive with the specified alias.
    pub fn alias_include(mut self, view: impl Into<String>, alias: &str) -> Self {
        self.0.directives.register_directive(alias, true);
        self.0
            .aliases
            .insert(alias.to_ascii_lowercase(), view.into());
        self
    }

    /// Registers a custom directive backed by a helper of the same name.
    pub fn directive(mut self, name: &str, consumes_newline: bool) -> Self {
        self.0.directives.register_directive(name, consumes_newline);
        self
    }

    /// Registers a custom block condition backed by a boolean helper.
    pub fn condition(mut self, name: &str) -> Self {
        self.0.directives.register_condition(name);
        self
    }

    /// Uses an application-supplied clock for date helpers.
    #[cfg(feature = "dev-wpfmt")]
    pub fn clock(mut self, clock: crate::eval::Clock) -> Self {
        self.0.clock = Some(clock);
        self
    }

    /// Builds the environment.
    pub fn build(self) -> Environment<L> {
        self.0
    }
}
