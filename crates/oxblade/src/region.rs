//! Package extension points for independently renderable template bodies.

use std::{
    any::Any,
    fmt,
    hash::{Hash, Hasher},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{
    Html,
    ast::Expr,
    engine::{BudgetIdentity, Environment, EnvironmentBuilder, RenderBudget, RequestContext},
    error::{Error, ErrorKind, LimitDiagnostic, Result},
    eval::Eval,
    extend::{DirectiveArgs, DirectiveOutput, EvaluatedDirectiveArgs},
    loader::{CompileConfig, Loader, Source},
    render::Renderer,
    span::{SourceMap, Span},
    value::{Value, ValueMap, check_owned_layer},
};

mod descriptor;

pub use descriptor::SelectionDescriptor;

/// What a region callback may ask of an evaluator, whatever render the evaluator is bound to.
pub(crate) trait RegionEvaluator<'a> {
    /// Evaluates directive arguments in this scope.
    fn directive_arguments<'p>(
        &mut self,
        expressions: &'p [Expr],
    ) -> Result<EvaluatedDirectiveArgs<'p, 'a>>;
    /// Evaluates directive arguments with the caller's shared budget in effect.
    fn shared_directive_arguments<'p>(
        &mut self,
        expressions: &'p [Expr],
    ) -> Result<EvaluatedDirectiveArgs<'p, 'a>>;
    /// Binds a name in the current scope.
    fn bind_overlay(&mut self, name: String, value: Value<'a>);
    /// Reads a visible binding.
    fn visible(&self, name: &str) -> Option<Value<'a>>;
}

impl<'a, 'h> RegionEvaluator<'a> for Eval<'a, 'h> {
    fn directive_arguments<'p>(
        &mut self,
        expressions: &'p [Expr],
    ) -> Result<EvaluatedDirectiveArgs<'p, 'a>> {
        Eval::directive_arguments(self, expressions)
    }

    fn shared_directive_arguments<'p>(
        &mut self,
        expressions: &'p [Expr],
    ) -> Result<EvaluatedDirectiveArgs<'p, 'a>> {
        self.with_shared_budget(|eval| eval.directive_arguments(expressions))
    }

    fn bind_overlay(&mut self, name: String, value: Value<'a>) {
        self.bind(name, value, false);
    }

    fn visible(&self, name: &str) -> Option<Value<'a>> {
        self.lookup(name)
    }
}

/// A stable identity for a package's compiler extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Registration {
    id: &'static str,
    version: &'static str,
    early_completion: bool,
}

impl Registration {
    /// Identifies a compiler extension and the version of its compilation rules.
    pub const fn new(id: &'static str, version: &'static str) -> Self {
        Self {
            id,
            version,
            early_completion: false,
        }
    }

    /// Allows function directives to finish this region body early.
    ///
    /// This capability is off by default and participates in the compile cache key.
    pub const fn allow_early_completion(mut self) -> Self {
        self.early_completion = true;
        self
    }

    pub(crate) const fn early_completion_allowed(&self) -> bool {
        self.early_completion
    }

    /// The package-qualified identity of the extension.
    pub const fn id(&self) -> &'static str {
        self.id
    }

    /// The version to bump when the extension's compilation rules change.
    pub const fn version(&self) -> &'static str {
        self.version
    }
}

/// An opaque loader key from an environment's trusted source catalogue.
///
/// This type has no string constructor or deserializer.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TrustedViewKey(pub(crate) Arc<str>);

/// A process-local identity for adapters that rebuild environments per request.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RegionIdentity(Option<usize>);

impl RegionIdentity {
    /// Allocates a distinct identity. Never share it across independent engines.
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self::allocate(&NEXT)
    }

    fn allocate(next: &AtomicUsize) -> Self {
        Self(
            next.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                .ok(),
        )
    }

    /// An identity that cannot authorize a selected render.
    pub fn unavailable() -> Self {
        Self(None)
    }

    /// Compares live identities. Unavailable identities never match.
    pub fn matches(self, other: Self) -> bool {
        self.0.is_some() && self == other
    }
}

impl Default for RegionIdentity {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BoundRegion {
    pub(crate) identity: RegionIdentity,
    pub(crate) plain_text: bool,
    pub(crate) root_lookup: bool,
}

struct RegionTarget<'a> {
    view: &'a str,
    source_revision: [u8; 32],
    revision: [u8; 32],
    kind: &'a str,
    entry: usize,
    opener: (u32, u32),
    closer: (u32, u32),
    root_lookup: bool,
}

/// An expansion unit already spent before adapter region preparation.
#[doc(hidden)]
pub struct RegionEntry(RenderBudget);

impl RegionEntry {
    /// Charges the entry against the region operation’s budget.
    pub fn charge(budget: RenderBudget) -> Result<Self> {
        budget.charge_expansion(1)?;
        Ok(Self(budget))
    }
    /// Binds the request to the charged budget before adapter preparation.
    ///
    /// An implicit request acquires this budget. A supplied budget must share
    /// the charged response counters or the request is rejected.
    #[doc(hidden)]
    pub fn bind_request<'a>(&self, request: &RequestContext<'a>) -> Result<RequestContext<'a>> {
        Self::copy_request(request, self.request_budget(request)?)
    }

    /// Binds and meters the request under the configured adapter environment.
    #[doc(hidden)]
    pub fn bind_request_for_render<'a, L: Loader>(
        &self,
        environment: &Environment<L>,
        request: &RequestContext<'a>,
        defaults: crate::engine::Limits,
    ) -> Result<RequestContext<'a>> {
        let budget = self.request_budget(request)?;
        Self::copy_request(request, environment.render_budget(Some(&budget), defaults))
    }

    fn copy_request<'a>(
        request: &RequestContext<'a>,
        budget: RenderBudget,
    ) -> Result<RequestContext<'a>> {
        request.charge_copy(&budget)?;
        budget.charge_work(request.environment.len())?;
        if let Some(locale) = &request.locale {
            budget.charge_work(locale.len())?;
        }
        let mut request = request.bound_owned_inputs().into_owned();
        request.budget = Some(budget);
        Ok(request)
    }

    fn request_budget(&self, request: &RequestContext<'_>) -> Result<RenderBudget> {
        let Some(budget) = &request.budget else {
            return Ok(self.0.clone());
        };

        if !self.0.identity().matches(budget) {
            return Err(Error::new(
                ErrorKind::Render,
                "region entry belongs to a different render budget",
                None,
            ));
        }
        Ok(budget.inherit_ceiling(&self.0))
    }

    /// Revalidates a trusted descriptor after the adapter charged the entry.
    #[doc(hidden)]
    pub fn remint<L: Loader>(
        self,
        environment: &Environment<L>,
        descriptor: &SelectionDescriptor,
    ) -> Result<RegionSelection> {
        let budget = self.preflight_budget(environment)?;
        environment.remint_region_selection(descriptor, &budget)
    }

    fn preflight_budget<L: Loader>(self, environment: &Environment<L>) -> Result<RenderBudget> {
        let mut limits = environment.limits();
        limits.expansion = limits
            .expansion
            .checked_sub(1)
            .ok_or_else(|| LimitDiagnostic::Expansion.error(None))?;
        let (budget, _) = environment.prepare_budget(Some(&self.0.with_ceiling(limits)), limits);
        Ok(budget)
    }

    /// Checks a live bound selection after the adapter charged the preflight entry.
    #[doc(hidden)]
    pub fn check_selection<L: Loader>(
        self,
        environment: &Environment<L>,
        selection: &RegionSelection,
    ) -> Result<()> {
        let bound = selection.bound.as_ref().ok_or_else(invalid_selection)?;
        if !environment
            .region_identity
            .is_some_and(|identity| selection.belongs_to(identity))
            || environment.is_plain_text() != bound.plain_text
            || environment.directives.compile_config != selection.config
        {
            return Err(invalid_selection());
        }
        let budget = self.preflight_budget(environment)?;
        budget.charge_work(1)?;
        environment
            .validate_region_target(
                RegionTarget {
                    view: &selection.view.0,
                    source_revision: selection.source_revision,
                    revision: selection.revision,
                    kind: &selection.kind,
                    entry: selection.entry,
                    opener: selection.opener,
                    closer: selection.closer,
                    root_lookup: bound.root_lookup,
                },
                &budget,
            )
            .map(drop)
    }

    /// Consumes the opaque entry and renders only the selected region.
    ///
    /// The request must carry the budget returned by binding this entry, or a
    /// handle sharing its counters. The environment still applies its ceiling.
    #[doc(hidden)]
    pub fn render<'a, L: Loader>(
        self,
        environment: &Environment<L>,
        selection: &RegionSelection,
        state: &RegionState,
        request: &RequestContext<'a>,
    ) -> Result<String> {
        self.prepare(environment, selection, state, request, false, None)
            .map(crate::engine::PreparedResponse::into_clean_text)
    }

    /// Consumes the opaque entry and renders only the selected region with top-level native values.
    #[doc(hidden)]
    pub fn __adapter_render_with_top_level<'a, L: Loader>(
        self,
        environment: &Environment<L>,
        selection: &RegionSelection,
        state: &RegionState,
        top_level: ValueMap<'a>,
        request: &RequestContext<'a>,
    ) -> Result<String> {
        let top_level = crate::value::check_owned_layer(top_level)?;
        self.prepare(
            environment,
            selection,
            state,
            request,
            false,
            Some(top_level),
        )
        .map(crate::engine::PreparedResponse::into_clean_text)
    }

    /// Prepares a precharged selected region for an explicit HTTP response.
    #[doc(hidden)]
    pub fn __adapter_prepare_response<'a, L: Loader>(
        self,
        environment: &Environment<L>,
        selection: &RegionSelection,
        state: &RegionState,
        request: &RequestContext<'a>,
    ) -> Result<crate::engine::PreparedResponse> {
        self.prepare(environment, selection, state, request, true, None)
    }

    /// Prepares a precharged selected region for an explicit HTTP response with top-level native values.
    #[doc(hidden)]
    pub fn __adapter_prepare_response_with_top_level<'a, L: Loader>(
        self,
        environment: &Environment<L>,
        selection: &RegionSelection,
        state: &RegionState,
        top_level: ValueMap<'a>,
        request: &RequestContext<'a>,
    ) -> Result<crate::engine::PreparedResponse> {
        let top_level = crate::value::check_owned_layer(top_level)?;
        self.prepare(
            environment,
            selection,
            state,
            request,
            true,
            Some(top_level),
        )
    }

    /// Enters a precharged selected region to produce deferred marker sites.
    #[doc(hidden)]
    pub fn render_marked<'a, L: Loader>(
        self,
        environment: &Environment<L>,
        selection: &RegionSelection,
        state: &RegionState,
        request: &RequestContext<'a>,
    ) -> Result<crate::MarkedHtml> {
        if environment.is_plain_text() {
            return Err(crate::library::fault(
                "cannot render marked HTML in plain text",
            ));
        }
        self.__adapter_prepare_response(environment, selection, state, request)
            .map(crate::engine::PreparedResponse::into_marked)
    }

    /// Enters a precharged selected region with top-level native values to produce deferred marker sites.
    #[doc(hidden)]
    pub fn __adapter_render_marked_with_top_level<'a, L: Loader>(
        self,
        environment: &Environment<L>,
        selection: &RegionSelection,
        state: &RegionState,
        top_level: ValueMap<'a>,
        request: &RequestContext<'a>,
    ) -> Result<crate::MarkedHtml> {
        let top_level = crate::value::check_owned_layer(top_level)?;
        if environment.is_plain_text() {
            return Err(crate::library::fault(
                "cannot render marked HTML in plain text",
            ));
        }
        self.prepare(
            environment,
            selection,
            state,
            request,
            true,
            Some(top_level),
        )
        .map(crate::engine::PreparedResponse::into_marked)
    }

    fn prepare<'a, L: Loader>(
        self,
        environment: &Environment<L>,
        selection: &RegionSelection,
        state: &RegionState,
        request: &RequestContext<'a>,
        response: bool,
        top_level: Option<ValueMap<'a>>,
    ) -> Result<crate::engine::PreparedResponse> {
        if request.budget.is_none() {
            return Err(Error::new(
                ErrorKind::Render,
                "precharged region requires its render budget",
                None,
            ));
        }
        let budget = self.request_budget(request)?;
        environment
            .prepare_precharged_region(selection, state, request, budget, response, top_level)
    }
}

/// A mount-time binding to one region in a specific source revision.
///
/// Store this value in trusted host state, associated with the authenticated mount.
/// It is not a wire token and cannot be deserialized from request input.
///
/// ```compile_fail
/// let _ = oxblade::region::RegionSelection::from("a-request-parameter");
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct RegionSelection {
    pub(crate) bound: Option<BoundRegion>,
    pub(crate) view: TrustedViewKey,
    pub(crate) source_revision: [u8; 32],
    pub(crate) revision: [u8; 32],
    pub(crate) kind: Arc<str>,
    pub(crate) entry: usize,
    pub(crate) config: CompileConfig,
    pub(crate) opener: (u32, u32),
    pub(crate) closer: (u32, u32),
}

impl fmt::Debug for RegionSelection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("RegionSelection");
        if self.bound.is_some() {
            debug.field("bound", &self.bound);
        }
        debug
            .field("view", &self.view)
            .field("source_revision", &self.source_revision)
            .field("revision", &self.revision)
            .field("kind", &self.kind)
            .field("entry", &self.entry)
            .field("config", &self.config)
            .field("opener", &self.opener)
            .field("closer", &self.closer)
            .finish()
    }
}

impl Hash for RegionSelection {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Keep the 0.3.2 input to the hasher for an unbound selection.
        self.view.hash(state);
        self.source_revision.hash(state);
        self.revision.hash(state);
        self.kind.hash(state);
        self.entry.hash(state);
        self.config.hash(state);
        self.opener.hash(state);
        self.closer.hash(state);
        if let Some(bound) = &self.bound {
            bound.hash(state);
        }
    }
}

impl RegionSelection {
    /// Whether this bound selection was minted by a plain-text environment.
    pub fn is_plain_text(&self) -> bool {
        self.bound.as_ref().is_some_and(|origin| origin.plain_text)
    }

    /// Checks the origin without opening or compiling a source.
    #[doc(hidden)]
    pub fn belongs_to(&self, identity: RegionIdentity) -> bool {
        self.bound
            .as_ref()
            .is_some_and(|origin| origin.identity.matches(identity))
    }

    /// Returns the opaque key for the defining loader source.
    pub fn view(&self) -> &TrustedViewKey {
        &self.view
    }

    /// Returns the opening directive spelling.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// Returns the one-based declaration index within this program, including nested regions.
    pub fn entry(&self) -> usize {
        self.entry + 1
    }
}

/// Host-owned invocation data, separate from template bindings.
#[derive(Clone, Default)]
pub struct RegionState(Option<Rc<dyn Any>>);

impl RegionState {
    /// Carries a host value to callbacks. It is not exposed as template data.
    pub fn new<T: 'static>(value: T) -> Self {
        Self(Some(Rc::new(value)))
    }

    /// Recovers a value of the type originally supplied by the host.
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.0.as_deref()?.downcast_ref()
    }
}

/// Whether the engine entered the region from its caller or a stored selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegionMode {
    /// An invocation encountered while rendering a template.
    Inline,
    /// An independently selected entry without a caller evaluator.
    Standalone,
}

/// A captured body whose HTML has already been charged to the render budget.
///
/// It can be inspected, dropped, or forwarded once with `DirectiveOutput::write_body`.
pub struct RenderedBody {
    pub(crate) html: Html,
    pub(crate) parents: Vec<usize>,
    pub(crate) budget: BudgetIdentity,
}

impl RenderedBody {
    /// Borrows the already escaped HTML.
    pub fn html(&self) -> &Html {
        &self.html
    }
}

pub(crate) type RegionCallback =
    Arc<dyn for<'r, 'a> Fn(&mut Region<'r, 'a>) -> Result<()> + Send + Sync>;

pub(crate) type Prologue<'p, 'a> = dyn FnMut(&mut RegionPrologue<'_, 'a>) -> Result<()> + 'p;

pub(crate) type RenderBody<'r, 'a> =
    dyn FnMut(ValueMap<'a>, Option<&mut Prologue<'_, 'a>>, bool) -> Result<RenderedRegionBody> + 'r;

pub(crate) struct RenderedRegionBody {
    pub(crate) output: crate::engine::PreparedResponse,
    pub(crate) parents: Vec<usize>,
    pub(crate) budget: BudgetIdentity,
}

impl RenderedRegionBody {
    fn into_plain(self) -> RenderedBody {
        RenderedBody {
            html: Html::new(self.output.into_clean_text()),
            parents: self.parents,
            budget: self.budget,
        }
    }
}

/// The active invocation of a package's registered region callback.
pub struct Region<'r, 'a> {
    pub(crate) kind: &'r str,
    pub(crate) mode: RegionMode,
    pub(crate) selection: Option<&'r RegionSelection>,
    pub(crate) bound_selection: Option<&'r RegionSelection>,
    pub(crate) state: &'r RegionState,
    pub(crate) request: &'r RequestContext<'a>,
    pub(crate) span: Span,
    pub(crate) args: &'r [Expr],
    pub(crate) caller: Option<&'r mut dyn RegionEvaluator<'a>>,
    pub(crate) render: &'r mut RenderBody<'r, 'a>,
    pub(crate) output: DirectiveOutput<'r>,
}

impl<'r, 'a> Region<'r, 'a> {
    /// The opener spelling, without the @.
    pub fn kind(&self) -> &str {
        self.kind
    }

    /// The opening directive's source span.
    pub fn span(&self) -> Span {
        self.span
    }

    /// Returns the unbound selector for a trusted catalogue source.
    ///
    /// This is the same selector in both ordinary and explicit renders. The
    /// Laravel update API requires [Self::bound_selection] instead.
    pub fn selection(&self) -> Option<&RegionSelection> {
        self.selection
    }

    /// Returns the origin-bound selector, if this render can issue one.
    ///
    /// Use this accessor for Laravel selected updates. The directly registered
    /// Blade engine issues bound selectors during explicit response renders,
    /// eligible replays and selected updates, not ordinary views or pagination.
    /// Use [RegionSelection::descriptor] to save it across engine lifetimes.
    /// Core environments can opt in with [EnvironmentBuilder::bind_region_selections].
    pub fn bound_selection(&self) -> Option<&RegionSelection> {
        self.bound_selection
    }

    /// Identifies inline and standalone entry.
    pub fn mode(&self) -> RegionMode {
        self.mode
    }

    /// Returns the effective package state for this invocation.
    pub fn state(&self) -> &RegionState {
        self.state
    }

    /// Returns the request facts and host-set request extensions.
    pub fn request(&self) -> &RequestContext<'a> {
        self.request
    }

    /// Returns the effective budget, including when the request supplied no budget.
    pub fn budget(&self) -> &RenderBudget {
        self.output.budget.response_budget()
    }

    /// Evaluates the opener in the caller's scope, or errors on a standalone entry.
    pub fn eval_caller_args(&mut self) -> Result<EvaluatedArgs<'r, 'a>> {
        let caller = self.caller.as_deref_mut().ok_or_else(|| {
            Error::new(
                ErrorKind::Render,
                "standalone region has no caller scope",
                self.span,
            )
        })?;
        caller
            .shared_directive_arguments(self.args)
            .map(EvaluatedArgs)
    }

    /// Renders the body in a fresh scope after running an optional package prologue.
    ///
    /// Capturing a region body in a plain-text environment is a render error.
    pub fn render_body(
        &mut self,
        scope: ValueMap<'a>,
        prologue: impl FnOnce(&mut RegionPrologue<'_, 'a>) -> Result<()>,
    ) -> Result<RenderedBody> {
        let mut prologue = Some(prologue);
        let mut invoke = |ctx: &mut RegionPrologue<'_, 'a>| {
            prologue.take().map_or(Ok(()), |prologue| prologue(ctx))
        };
        (self.render)(scope, Some(&mut invoke), false).map(RenderedRegionBody::into_plain)
    }

    /// Renders the body without a package prologue.
    ///
    /// Like [`Self::render_body`], this cannot capture HTML in a plain-text environment.
    pub fn render_body_plain(&mut self, scope: ValueMap<'a>) -> Result<RenderedBody> {
        (self.render)(scope, None, false).map(RenderedRegionBody::into_plain)
    }

    /// Renders the body in a fresh scope with deferred response marker sites.
    ///
    /// Sites are recorded only within a marked response render. Forward the
    /// result with [DirectiveOutput::write_marked], which also replays deferred
    /// `@parent` section-inheritance positions when written into an enclosing
    /// section. Other sinks (such as [MarkedResponse](crate::extend::MarkedResponse),
    /// [`Value::marked_html`](crate::value::Value::marked_html), or
    /// [`MarkedHtml::to_bytes`](crate::MarkedHtml::to_bytes)) ignore deferred
    /// section-parent positions.
    pub fn render_body_marked(
        &mut self,
        scope: ValueMap<'a>,
        prologue: impl FnOnce(&mut RegionPrologue<'_, 'a>) -> Result<()>,
    ) -> Result<crate::MarkedHtml> {
        let mut prologue = Some(prologue);
        let mut invoke = |ctx: &mut RegionPrologue<'_, 'a>| {
            prologue.take().map_or(Ok(()), |prologue| prologue(ctx))
        };
        (self.render)(scope, Some(&mut invoke), true)
            .map(|body| body.output.into_marked_with_parents(body.parents))
    }

    /// Writes the callback's output against the enclosing render's budget.
    pub fn out(&mut self) -> &mut DirectiveOutput<'r> {
        &mut self.output
    }
}

/// Owns evaluated opener values, exposing the same arguments as a function directive.
pub struct EvaluatedArgs<'r, 'a>(EvaluatedDirectiveArgs<'r, 'a>);

impl<'a> EvaluatedArgs<'_, 'a> {
    /// Borrows the evaluated arguments in source order.
    pub fn args(&self) -> DirectiveArgs<'_, 'a> {
        self.0.as_args()
    }
}

/// A package hook that runs in the fresh body evaluator before any body nodes.
pub struct RegionPrologue<'r, 'a> {
    pub(crate) evaluator: &'r mut dyn RegionEvaluator<'a>,
    pub(crate) args: &'r [Expr],
    pub(crate) state: &'r mut RegionState,
}

impl<'r, 'a> RegionPrologue<'r, 'a> {
    /// Evaluates the authored opener in the body scope, not the caller's scope.
    pub fn eval_opener(&mut self) -> Result<EvaluatedArgs<'r, 'a>> {
        self.evaluator
            .directive_arguments(self.args)
            .map(EvaluatedArgs)
    }

    /// Adds or shadows body bindings, including bindings from earlier overlays.
    pub fn overlay(&mut self, data: ValueMap<'a>) -> Result<()> {
        for (name, value) in check_owned_layer(data)? {
            self.evaluator.bind_overlay(name, value);
        }
        Ok(())
    }

    /// Reads a visible body binding.
    pub fn get(&self, name: &str) -> Option<Value<'a>> {
        self.evaluator.visible(name)
    }

    /// Replaces the state inherited by invocations inside this body.
    pub fn set_body_state(&mut self, state: RegionState) {
        *self.state = state;
    }
}

impl<L: Loader> EnvironmentBuilder<L> {
    /// Registers a case-sensitive region pair. A later overlapping region pair replaces it.
    ///
    /// Openers and closers consume their following newline.
    ///
    /// # Errors
    ///
    /// Rejects identical names or names already used by a non-region directive.
    pub fn region_fn(
        mut self,
        open: &str,
        close: &str,
        registration: Registration,
        callback: impl for<'r, 'a> Fn(&mut Region<'r, 'a>) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Self> {
        use crate::ast::DirectiveName::{RegionClose, RegionOpen};

        if open == close {
            return Err(Error::new(
                ErrorKind::Compile,
                format!("region directive `@{open}` cannot close with its own name"),
                None,
            ));
        }
        for name in [open, close] {
            if matches!(self.0.directives.resolve(name), Some(directive)
                if !matches!(directive, RegionOpen(..) | RegionClose(_)))
            {
                return Err(Error::new(
                    ErrorKind::Compile,
                    format!("cannot register region `@{open}`: `@{name}` is already a directive"),
                    None,
                ));
            }
        }
        self.0.directives.register_region(open, close, registration);
        let extensions = Arc::make_mut(&mut self.0.extensions);
        extensions.regions.retain(|name, _| {
            self.0
                .directives
                .compile_config
                .regions()
                .contains_key(name)
        });
        extensions
            .regions
            .insert(open.to_owned(), Arc::new(callback));
        Ok(self)
    }

    /// Registers a logical loader key in the trusted source catalogue.
    ///
    /// Use boot-time application or package configuration, never request data. The loader
    /// must serve the key even when a worker has not rendered the caller before.
    pub fn region_view(mut self, key: impl Into<Arc<str>>) -> Self {
        Arc::make_mut(&mut self.0.extensions)
            .region_views
            .insert(key.into());
        self
    }

    /// Declares the fields a region's package scope and prologue supply to static checking.
    ///
    /// This is the complete body scope, with no caller bindings inherited by the checker.
    #[cfg(feature = "check")]
    pub fn region_scope(mut self, kind: impl Into<String>, scope: crate::check::Scope) -> Self {
        Arc::make_mut(&mut self.0.extensions)
            .region_scopes
            .insert(kind.into(), scope);
        self
    }
}

impl<L: Loader> Environment<L> {
    /// Whether this environment can produce region selections.
    #[doc(hidden)]
    pub fn has_region_support(&self) -> bool {
        self.directives.has_regions()
    }

    /// Returns the declared scope and overlay types for one registered region kind.
    #[cfg(feature = "check")]
    pub fn region_scope(&self, kind: &str) -> Option<&crate::check::Scope> {
        self.extensions.region_scopes.get(kind)
    }

    fn remint_region_selection(
        &self,
        descriptor: &SelectionDescriptor,
        budget: &RenderBudget,
    ) -> Result<RegionSelection> {
        budget.charge_work(1)?;
        let identity = self
            .region_identity
            .filter(|identity| identity.matches(*identity))
            .ok_or_else(invalid_selection)?;
        let config = &self.directives.compile_config;
        if self.is_plain_text() != descriptor.plain_text
            || config.selection_identity() != descriptor.config
        {
            return Err(invalid_selection());
        }
        let view = self.validate_region_target(
            RegionTarget {
                view: &descriptor.view,
                source_revision: descriptor.source_revision,
                revision: descriptor.revision,
                kind: &descriptor.kind,
                entry: descriptor.entry,
                opener: descriptor.opener,
                closer: descriptor.closer,
                root_lookup: descriptor.root_lookup,
            },
            budget,
        )?;
        Ok(RegionSelection {
            bound: Some(BoundRegion {
                identity,
                plain_text: descriptor.plain_text,
                root_lookup: descriptor.root_lookup,
            }),
            view: TrustedViewKey(Arc::clone(view)),
            source_revision: descriptor.source_revision,
            revision: descriptor.revision,
            kind: Arc::clone(&descriptor.kind),
            entry: descriptor.entry,
            config: config.clone(),
            opener: descriptor.opener,
            closer: descriptor.closer,
        })
    }

    fn validate_region_target(
        &self,
        target: RegionTarget<'_>,
        budget: &RenderBudget,
    ) -> Result<&Arc<str>> {
        let _depth = budget.enter_view(None)?;
        budget.charge_work(target.view.len())?;
        let view = self
            .extensions
            .region_views
            .get(target.view)
            .ok_or_else(invalid_selection)?;
        let source = self
            .loader
            .load_region_source_bounded(view, target.root_lookup, budget)
            .map_err(remint_error)?;
        if source_revision(&source) != target.source_revision {
            return Err(invalid_selection());
        }
        let program = self
            .compile_region_source(&source, &mut SourceMap::new(), budget)
            .map_err(remint_error)?;
        if program.revision != Some((target.source_revision, target.revision)) {
            return Err(invalid_selection());
        }
        let syntax = &program
            .regions(false)
            .and_then(|regions| regions.entry(target.entry))
            .ok_or_else(invalid_selection)?
            .syntax;
        if syntax.kind != target.kind
            || (syntax.opener.start, syntax.opener.end) != target.opener
            || (syntax.closer.start, syntax.closer.end) != target.closer
        {
            return Err(invalid_selection());
        }
        Ok(view)
    }

    /// Reopens the trusted source and renders only the selected entry.
    ///
    /// Missing, stale, and invalid selections are load errors. This never falls back to
    /// rendering the full view. Sections always start fresh. The request's shared
    /// render state supplies the stacks and once keys when attached, otherwise those
    /// start fresh as well.
    pub fn render_region<'a>(
        &self,
        selection: &RegionSelection,
        state: &RegionState,
        request: &RequestContext<'a>,
    ) -> Result<String> {
        let request = request.bound_owned_inputs();
        Renderer::new(self, &request)
            .prepare_region(selection, state, false)
            .map(crate::engine::PreparedResponse::into_clean_text)
    }

    /// Reopens only the selected region and records its deferred marker sites.
    ///
    /// The same selection checks as [Self::render_region] apply. Plain-text
    /// environments cannot produce marked HTML.
    pub fn render_region_marked<'a>(
        &self,
        selection: &RegionSelection,
        state: &RegionState,
        request: &RequestContext<'a>,
    ) -> Result<crate::MarkedHtml> {
        if self.is_plain_text() {
            return Err(crate::library::fault(
                "cannot render marked HTML in plain text",
            ));
        }
        let request = request.bound_owned_inputs();
        Renderer::new(self, &request)
            .response_mode()?
            .prepare_region(selection, state, false)
            .map(crate::engine::PreparedResponse::into_marked)
    }

    /// Enters only the selected region after an adapter spent its entry unit.
    #[doc(hidden)]
    fn prepare_precharged_region<'a>(
        &self,
        selection: &RegionSelection,
        state: &RegionState,
        request: &RequestContext<'a>,
        budget: RenderBudget,
        response: bool,
        top_level: Option<ValueMap<'a>>,
    ) -> Result<crate::engine::PreparedResponse> {
        let mut limits = self.limits();
        limits.expansion = limits
            .expansion
            .checked_sub(1)
            .ok_or_else(|| LimitDiagnostic::Expansion.error(None))?;
        let budget = self.render_budget(Some(&budget.with_ceiling(limits)), limits);
        let request = RegionEntry::copy_request(request, budget)?;
        let renderer = Renderer::new(self, &request).with_top_level(top_level);
        let renderer = if response {
            renderer.response_mode()?
        } else {
            renderer
        };
        renderer.prepare_region(selection, state, true)
    }
}

pub(crate) fn invalid_selection() -> Error {
    Error::new(ErrorKind::Load, "missing or stale region selection", None)
}

fn remint_error(error: Error) -> Error {
    if error.kind == ErrorKind::Limit {
        error
    } else {
        invalid_selection()
    }
}

pub(crate) fn hash_field(hash: &mut blake3::Hasher, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

pub(crate) fn source_revision(source: &Source) -> [u8; 32] {
    let mut digest = blake3::Hasher::new();
    hash_field(&mut digest, source.name.as_bytes());
    hash_field(&mut digest, source.text.as_bytes());
    *digest.finalize().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::unwrap_used)]
    fn precharged_entry_rejects_another_budget() {
        let source = crate::loader::MemoryLoader::new().view("page", "@part()@endpart");
        let (send, receive) = std::sync::mpsc::channel();
        let env = Environment::builder(source)
            .region_view("page")
            .region_fn(
                "part",
                "endpart",
                Registration::new("test", "1"),
                move |region| {
                    send.send(region.selection().cloned()).unwrap();
                    Ok(())
                },
            )
            .unwrap()
            .build();
        env.render("page", ValueMap::new()).unwrap();
        let selection = receive.recv().unwrap().unwrap();
        let first = RenderBudget::new(Default::default());
        let second = RenderBudget::new(Default::default());
        let entry = RegionEntry::charge(first.clone()).unwrap();
        let request = RequestContext::default().with_budget(second.clone());
        let error = entry
            .render(&env, &selection, &RegionState::default(), &request)
            .unwrap_err();
        assert!(error.message.contains("different render budget"));
        assert_eq!(
            first.remaining_expansion() + 1,
            second.remaining_expansion()
        );
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn remint_rejects_a_different_catalogued_view_kind_or_entry() {
        let text =
            "@part()<b>one</b>@endpart @part()<b>two</b>@endpart @other()<b>three</b>@endother";
        let (send, receive) = std::sync::mpsc::channel();
        let configure = |loader, send: std::sync::mpsc::Sender<SelectionDescriptor>| {
            Environment::builder(loader)
                .region_view("page")
                .region_view("other")
                .region_fn(
                    "other",
                    "endother",
                    Registration::new("test.other", "1"),
                    |_| Ok(()),
                )
                .unwrap()
                .region_fn(
                    "part",
                    "endpart",
                    Registration::new("test.part", "1"),
                    move |region| {
                        send.send(region.bound_selection().unwrap().descriptor().unwrap())
                            .unwrap();
                        Ok(())
                    },
                )
                .unwrap()
                .bind_region_selections()
                .build()
        };
        let loader = crate::loader::MemoryLoader::new()
            .view("page", text)
            .view("other", text);
        configure(loader.clone(), send.clone())
            .render("page", ValueMap::new())
            .unwrap();
        let descriptor = receive.recv().unwrap();
        let env = configure(loader, send);
        let budget = RenderBudget::new(Default::default());
        let remint = |descriptor: &SelectionDescriptor| {
            RegionEntry::charge(budget.clone())
                .unwrap()
                .remint(&env, descriptor)
        };
        let selection = remint(&descriptor).unwrap();
        let check = |selection: &RegionSelection| {
            RegionEntry::charge(budget.clone())
                .unwrap()
                .check_selection(&env, selection)
        };
        assert!(check(&selection).is_ok());
        for invalid in [
            RegionSelection {
                kind: "other".into(),
                ..selection.clone()
            },
            RegionSelection {
                entry: 1,
                ..selection.clone()
            },
        ] {
            let error = check(&invalid).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Load);
            assert_eq!(error.message, "missing or stale region selection");
        }
        for altered in [
            SelectionDescriptor {
                view: "other".into(),
                ..descriptor.clone()
            },
            SelectionDescriptor {
                kind: "other".into(),
                ..descriptor.clone()
            },
            SelectionDescriptor {
                entry: 1,
                ..descriptor.clone()
            },
            SelectionDescriptor {
                entry: 99,
                ..descriptor.clone()
            },
        ] {
            let decoded = SelectionDescriptor::from_trusted_bytes(&altered.to_bytes()).unwrap();
            let error = remint(&decoded).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Load);
            assert_eq!(error.message, "missing or stale region selection");
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn live_preflight_does_not_require_a_wire_sized_key() {
        let key = "a".repeat(16 * 1024);
        let (send, receive) = std::sync::mpsc::channel();
        let env = Environment::builder(
            crate::loader::MemoryLoader::new().view(&key, "@part()<b>ok</b>@endpart"),
        )
        .region_view(key.as_str())
        .region_fn(
            "part",
            "endpart",
            Registration::new("test.part", "1"),
            move |region| {
                if region.mode() == RegionMode::Inline {
                    send.send(region.bound_selection().unwrap().clone())
                        .unwrap();
                }
                Ok(())
            },
        )
        .unwrap()
        .bind_region_selections()
        .build();
        env.render(&key, ValueMap::new()).unwrap();
        let selection = receive.recv().unwrap();
        assert!(selection.descriptor().is_none());
        RegionEntry::charge(RenderBudget::new(Default::default()))
            .unwrap()
            .check_selection(&env, &selection)
            .unwrap();
        env.render_region(
            &selection,
            &RegionState::default(),
            &RequestContext::default(),
        )
        .unwrap();
    }

    #[test]
    fn region_identity_exhaustion_never_matches() {
        let next = AtomicUsize::new(usize::MAX - 1);
        let last = RegionIdentity::allocate(&next);
        assert!(last.matches(last));
        let saturated = RegionIdentity::allocate(&next);
        assert!(!last.matches(saturated));
        assert!(!saturated.matches(saturated));
        assert!(!saturated.matches(RegionIdentity::allocate(&next)));
        assert_eq!(next.load(Ordering::Relaxed), usize::MAX);
    }
}
