//! Application-defined directives, conditions, source transforms, and view data hooks.

#[cfg(feature = "check")]
mod bag_methods;
mod data;
mod source;
pub(crate) mod structural;
#[cfg(feature = "check")]
pub use bag_methods::{AttributeBagMethod, AttributeBagMethodContext};
#[cfg(feature = "structural")]
pub use structural::StructuralInstrumentation;
pub use structural::{
    AttributeQuote, LoopLeave, LoopPhase, MountSelection, MountSite, ObservedAttribute,
    StructuralEvent, StructuralFrame, StructuralFrameState, StructuralFrames, StructuralLoop,
    StructuralRender,
};
pub(crate) use structural::{FrameFacts, KeyConfig, MarkerConfig, OwnedAttribute};
mod views;

pub(crate) use source::{compile, compile_program};

#[cfg(feature = "check")]
use std::collections::HashMap;
use std::{
    cell::{Cell, OnceCell},
    sync::Arc,
};

use indexmap::{IndexMap, IndexSet};

use crate::{
    ast::{Expr, ExprKind},
    engine::{RenderBudget, RequestContext},
    error::{Error, ErrorKind, Result},
    eval::Helper,
    library::{boolean, fault, integer, string},
    loader::Source,
    shape::{Html, TypeDesc},
    span::Span,
    value::Value,
};

use crate::render::components::RegisteredPrefixComponent;
pub use crate::render::components::{
    ComponentContext, ComponentOpener, ForwardedKeys, MethodInvoke, Output, PrefixComponentOptions,
    PrefixComponentRender, Slots, borrowed_methods, borrowed_receiver, owned_methods,
    owned_receiver,
};
pub use crate::render::marked::{MarkedHtml, MarkedResponse};
pub use crate::render::stacks::StackContext;
pub use data::ViewData;
pub(crate) use data::{DisplayHandler, ViewEvent, display_data, matching, normalize};

type SourceHook = Arc<dyn Fn(&str) -> String + Send + Sync>;
pub(crate) type PrecompilerHook =
    Arc<dyn for<'a> Fn(&str, PrecompilerContext<'a>) -> String + Send + Sync>;
pub(crate) type EchoSource = Arc<dyn Fn(&str) -> Result<Option<String>> + Send + Sync>;

/// Compilation context passed to context-aware precompilers.
///
/// Reflects the finalized environment configuration (including custom tag namespaces registered
/// after the precompiler itself).
#[derive(Clone, Copy, Debug)]
pub struct PrecompilerContext<'a> {
    tag_namespaces: &'a std::collections::BTreeMap<String, String>,
}

impl<'a> PrecompilerContext<'a> {
    pub(crate) const fn new(
        tag_namespaces: &'a std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self { tag_namespaces }
    }

    /// Returns all registered custom tag namespaces mapped to their component prefixes
    /// (for example, `"widgets"` -> `"oxwire"`).
    pub const fn tag_namespaces(self) -> &'a std::collections::BTreeMap<String, String> {
        self.tag_namespaces
    }

    /// Looks up the component prefix registered for `namespace`, if any.
    pub fn tag_namespace(self, namespace: &str) -> Option<&'a str> {
        self.tag_namespaces.get(namespace).map(String::as_str)
    }
}

#[derive(Clone, Default)]
pub(crate) struct Extensions {
    pub(crate) regions: IndexMap<String, crate::region::RegionCallback>,
    pub(crate) region_views: IndexSet<Arc<str>>,
    #[cfg(feature = "check")]
    pub(crate) region_scopes: IndexMap<String, crate::check::Scope>,
    pub(crate) function_directives: IndexMap<String, FunctionDirective>,
    pub(crate) block_directives: IndexMap<String, BlockCallback>,
    #[cfg(feature = "check")]
    pub(crate) helper_signatures: IndexMap<String, crate::check::Signature>,
    #[cfg(feature = "check")]
    pub(crate) directive_signatures: IndexMap<String, crate::check::Signature>,
    pub(crate) conditions: IndexMap<String, (Helper, Vec<TypeDesc>)>,
    pub(crate) legacy_conditions: IndexSet<String>,
    pub(crate) prepare: Vec<SourceHook>,
    pub(crate) precompilers: Vec<PrecompilerHook>,
    pub(crate) echo_sources: Vec<EchoSource>,
    pub(crate) has_unkeyed_source_hook: bool,
    pub(crate) creators: Vec<ViewEvent>,
    pub(crate) composers: Vec<ViewEvent>,
    pub(crate) display: IndexMap<String, DisplayHandler>,
    pub(crate) component_prefixes: IndexMap<String, RegisteredPrefixComponent>,
    #[cfg(feature = "check")]
    pub(crate) attribute_bag_methods: Arc<HashMap<String, AttributeBagMethod>>,
    #[cfg(feature = "check")]
    pub(crate) template_checks: Vec<crate::check::TemplateCheck>,
}

pub(crate) type FunctionDirective = Arc<
    dyn for<'r, 'a> Fn(
            DirectiveArgs<'r, 'a>,
            &mut DirectiveOutput<'_>,
            &DirectiveContext<'r, 'a>,
        ) -> Result<()>
        + Send
        + Sync,
>;

type BlockDirective = Arc<
    dyn for<'r, 'a> Fn(
            DirectiveArgs<'r, 'a>,
            &Html,
            &mut DirectiveOutput<'_>,
            &DirectiveContext<'r, 'a>,
        ) -> Result<()>
        + Send
        + Sync,
>;

type LazyBlockDirective = Arc<
    dyn for<'r, 'a> Fn(
            DirectiveArgs<'r, 'a>,
            Body<'_>,
            &mut DirectiveOutput<'_>,
            &DirectiveContext<'r, 'a>,
        ) -> Result<()>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub(crate) enum BlockCallback {
    Eager(BlockDirective),
    Lazy(LazyBlockDirective),
}

#[cfg(feature = "check")]
fn default_block_signature() -> crate::check::Signature {
    crate::check::Signature {
        parameters: Vec::new(),
        variadic: Some(TypeDesc::Any),
        returns: TypeDesc::Null,
    }
}

/// Single-use access to the body of a lazy block directive.
///
/// The handle borrows the active render and cannot escape its callback. The owned
/// [`Html`] returned by [`Self::render`] can be stored, for example in a cache.
/// Check [`Self::interrupted`] and [`Self::has_deferred_parent`] after rendering.
/// Forward the original HTML as usual, but don't store it when either is true.
/// Replaying cached HTML would lose the loop control or section inheritance
/// that the renderer still needs to apply.
///
/// ```compile_fail
/// use oxblade::extend::Body;
///
/// fn retain(body: Body<'_>) -> Body<'static> {
///     body
/// }
/// ```
pub struct Body<'r> {
    render: Cell<Option<&'r mut RenderBody<'r>>>,
    interrupted: Cell<bool>,
    has_deferred_parent: Cell<bool>,
}

type RenderBody<'r> = dyn FnMut(bool) -> Result<BodyCapture> + 'r;

pub(crate) enum BodyCaptureHtml {
    Clean(Html),
    Marked(MarkedHtml),
}

pub(crate) struct BodyCapture {
    pub(crate) html: BodyCaptureHtml,
    pub(crate) interrupted: bool,
    pub(crate) has_deferred_parent: bool,
}

impl<'r> Body<'r> {
    pub(crate) fn new(render: &'r mut RenderBody<'r>) -> Self {
        Self {
            render: Cell::new(Some(render)),
            interrupted: Cell::new(false),
            has_deferred_parent: Cell::new(false),
        }
    }

    /// Renders the body now, in a nested scope of the current view.
    ///
    /// Not calling this method skips the body and its effects entirely. In a plain-text
    /// render this method returns an error before executing the body. A second call
    /// returns a render error, even if the first call failed.
    ///
    /// Catching a body error discards its captured output but does not roll back
    /// completed effects such as stack pushes or recorded `@once` keys. Work
    /// already charged to the render budget stays charged. A top-level callback
    /// must render its body before requesting region completion. Trying to render
    /// afterward returns an error without clearing the completion request.
    pub fn render(&self) -> Result<Html> {
        let render = self
            .render
            .take()
            .ok_or_else(|| fault("a block directive body can only be rendered once"))?;
        let capture = render(false)?;
        self.interrupted.set(capture.interrupted);
        self.has_deferred_parent.set(capture.has_deferred_parent);
        match capture.html {
            BodyCaptureHtml::Clean(html) => Ok(html),
            BodyCaptureHtml::Marked(marked) => Ok(marked.freeze()),
        }
    }

    /// Renders the body now as a forwardable [`MarkedHtml`] carrier.
    ///
    /// Structural marker sites survive only when the active render writes
    /// markers; clean renders receive clean [`MarkedHtml`] with no marker
    /// sites. Unlike [`Self::render`], the returned carrier can be carried out
    /// of the callback (for example into a detached [`MarkedResponse`]) or
    /// forwarded into [`DirectiveOutput::write_marked`] (which also preserves
    /// deferred `@parent` positions).
    ///
    /// Shares the single-use restriction and error rules of [`Self::render`]:
    /// calling either method consumes the body handle, and plain-text renders
    /// return an error before executing the body.
    pub fn render_marked(&self) -> Result<MarkedHtml> {
        let render = self
            .render
            .take()
            .ok_or_else(|| fault("a block directive body can only be rendered once"))?;
        let capture = render(true)?;
        self.interrupted.set(capture.interrupted);
        self.has_deferred_parent.set(capture.has_deferred_parent);
        match capture.html {
            BodyCaptureHtml::Marked(marked) => Ok(marked),
            BodyCaptureHtml::Clean(_) => Err(fault("expected marked block directive capture")),
        }
    }

    /// Returns whether [`Self::render`] or [`Self::render_marked`] stopped at a `@break` or `@continue` that left the body.
    ///
    /// Returns false before rendering, when the body completes normally, or when
    /// its first render returns an error.
    pub fn interrupted(&self) -> bool {
        self.interrupted.get()
    }

    /// Returns whether a successful [`Self::render`] or [`Self::render_marked`] captured unresolved `@parent` markers.
    ///
    /// Returns false before rendering or if the first render fails. When true, forward
    /// the original HTML to the active directive output instead of storing it for reuse.
    pub fn has_deferred_parent(&self) -> bool {
        self.has_deferred_parent.get()
    }
}

/// Evaluated arguments of a registered inline or block function directive.
pub struct DirectiveArgs<'r, 'a> {
    // Borrow both fields of the backing storage through thin references so this
    // remains the size and alignment of the original slice reference.
    values: &'r Vec<Value<'a>>,
    expressions: &'r &'r [Expr],
}

pub(crate) struct EvaluatedDirectiveArgs<'p, 'a> {
    pub(crate) values: Vec<Value<'a>>,
    pub(crate) expressions: &'p [Expr],
}

impl<'a> EvaluatedDirectiveArgs<'_, 'a> {
    pub(crate) fn as_args(&self) -> DirectiveArgs<'_, 'a> {
        DirectiveArgs {
            values: &self.values,
            expressions: &self.expressions,
        }
    }
}

impl<'r, 'a> DirectiveArgs<'r, 'a> {
    /// Returns all evaluated arguments in source order.
    pub fn values(&self) -> &'r [Value<'a>] {
        self.values
    }

    /// Iterates over each optional label and its evaluated value in source order.
    ///
    /// Positional arguments have no label. Repeated labels are returned separately,
    /// and labels never affect argument positions or evaluation order.
    ///
    /// ```
    /// # fn main() -> oxblade::error::Result<()> {
    /// use oxblade::{engine::Environment, loader::MemoryLoader};
    ///
    /// let blade = Environment::builder(MemoryLoader::new())
    ///     .directive_fn("badge", |args, out, _| {
    ///         for (label, value) in args.iter_labeled() {
    ///             if label == Some("text") {
    ///                 out.escaped(&value.display()?)?;
    ///             }
    ///         }
    ///         Ok(())
    ///     })?
    ///     .build();
    ///
    /// assert_eq!(
    ///     blade.render_str("@badge(text: '<new>')", Default::default())?,
    ///     "&lt;new&gt;"
    /// );
    /// # Ok(())
    /// # }
    /// ```
    pub fn iter_labeled(&self) -> impl Iterator<Item = (Option<&'r str>, &'r Value<'a>)> {
        self.iter_spanned().map(|(label, value, _)| (label, value))
    }

    /// Iterates as in [`Self::iter_labeled`], also returning each argument's span.
    ///
    /// The span is in the compiled template source and includes the label and colon,
    /// if present. For `@badge(text: 'new')` it covers `text: 'new'`.
    pub fn iter_spanned(&self) -> impl Iterator<Item = (Option<&'r str>, &'r Value<'a>, Span)> {
        self.expressions
            .iter()
            .zip(self.values)
            .map(|(expr, value)| {
                let label = match &expr.kind {
                    ExprKind::NamedArgument { name, .. } => Some(name.as_str()),
                    _ => None,
                };
                (label, value, expr.span)
            })
    }

    /// Returns an argument or a render error reporting its position.
    pub fn get(&self, index: usize) -> Result<&'r Value<'a>> {
        self.values
            .get(index)
            .ok_or_else(|| fault(format!("missing directive argument {index}")))
    }

    /// Reads a plain string argument.
    pub fn string(&self, index: usize) -> Result<&'r str> {
        string(self.get(index)?)
    }

    /// Reads an integer argument.
    pub fn integer(&self, index: usize) -> Result<i64> {
        integer(self.get(index)?)
    }

    /// Reads a date accepted by the engine's formatting bridge.
    pub fn date(&self, index: usize) -> Result<&'r Value<'a>> {
        self.get(index)
    }
}

/// Writes a directive's output against the enclosing render's output budget.
pub struct DirectiveOutput<'a> {
    pub(crate) text: &'a mut String,
    pub(crate) budget: &'a dyn DirectiveBudget,
    pub(crate) parents: &'a mut Vec<usize>,
    pub(crate) markers: Option<&'a mut Option<Box<crate::render::marked::MarkerLedger>>>,
    pub(crate) double_encode: bool,
}

pub(crate) fn charge_literal_write(
    budget: &RenderBudget,
    html: &str,
    markers: Option<&mut Option<Box<crate::render::marked::MarkerLedger>>>,
    offset: usize,
) -> Result<()> {
    let work = markers
        .as_deref()
        .and_then(Option::as_deref)
        .map_or(0, |ledger| ledger.literal_work(offset, html));
    if work != 0 {
        budget.charge_work(work)?;
    }
    budget.charge_output(html.len())?;
    if let Some(ledger) = markers.and_then(Option::as_deref_mut) {
        ledger.apply_literal(offset, html);
    }
    Ok(())
}

pub(crate) trait DirectiveBudget {
    fn charge_write(
        &self,
        html: &str,
        parents: &mut Vec<usize>,
        markers: Option<&mut Option<Box<crate::render::marked::MarkerLedger>>>,
        offset: usize,
    ) -> Result<()>;
    fn response_budget(&self) -> &RenderBudget;
}

impl DirectiveBudget for RenderBudget {
    fn charge_write(
        &self,
        html: &str,
        _: &mut Vec<usize>,
        markers: Option<&mut Option<Box<crate::render::marked::MarkerLedger>>>,
        offset: usize,
    ) -> Result<()> {
        charge_literal_write(self, html, markers, offset)
    }

    fn response_budget(&self) -> &RenderBudget {
        self
    }
}

impl DirectiveOutput<'_> {
    /// Writes text using the same HTML escaping as a regular echo.
    pub fn escaped(&mut self, text: &str) -> Result<()> {
        if let Some(ledger) = self.markers.as_deref_mut().and_then(Option::as_deref_mut) {
            ledger.break_boundary();
        }
        self.raw(&crate::encode::e_with_double_encode(
            text,
            self.double_encode,
        ))
    }

    /// Forwards an already charged capture, consuming it so it cannot be forwarded again.
    ///
    /// A capture sent to a different response budget charges both the HTML bytes
    /// and any deferred parent markers there.
    pub fn write_body(&mut self, body: crate::region::RenderedBody) -> Result<()> {
        let budget = self.budget.response_budget();
        if !body.budget.matches(budget) {
            budget.charge_buffer_copy(body.html.as_str(), &body.parents)?;
        }
        let offset = self.text.len();
        if let Some(target) = self.markers.as_deref_mut() {
            crate::render::marked::MarkerLedger::push_parents(
                target,
                &body.parents,
                offset,
                budget,
            )?;
        }
        self.text.push_str(body.html.as_str());
        self.parents
            .extend(body.parents.into_iter().map(|pos| pos + offset));
        Ok(())
    }

    /// Splices trusted marked HTML into the output, consuming the carrier.
    ///
    /// A marked response writer (including captures within a marked response)
    /// preserves the child's original site payloads. An ordinary value render
    /// writes only the clean HTML. Deferred `@parent` section-inheritance
    /// positions captured from a region or lazy block body are preserved in
    /// both marked and clean renders.
    pub fn write_marked(&mut self, html: MarkedHtml) -> Result<()> {
        let budget = self.budget.response_budget();
        html.write_to_with_parents(
            self.text,
            Some(self.parents),
            self.markers.as_deref_mut(),
            budget,
        )
    }

    /// Writes explicitly trusted markup supplied by the registered application function.
    ///
    /// Every unchanged write of the original block body preserves its deferred
    /// `@parent` markers for section inheritance. The first reuses the capture's
    /// output charge. Later writes charge for both the HTML and the copied markers.
    pub fn raw(&mut self, html: &str) -> Result<()> {
        let offset = self.text.len();
        self.budget
            .charge_write(html, self.parents, self.markers.as_deref_mut(), offset)?;
        self.text.push_str(html);
        Ok(())
    }
}

/// The source location of a function directive or component tag opener.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Site {
    key: String,
}

impl Site {
    /// Returns an opaque key for this opener in this template revision.
    ///
    /// The key is stable across independent renders and processes using the same
    /// loader name, source revision, and opener byte offset. Sources without a
    /// loader name use their diagnostic name. Editing the view can change its keys,
    /// even if an opener does not move. Repeated execution uses the same key.
    pub fn key(&self) -> &str {
        &self.key
    }
}

pub(crate) struct DirectiveSource<'a> {
    pub(crate) source: &'a Source,
    pub(crate) loader_key: Option<&'a str>,
    revision: OnceCell<blake3::Hash>,
}

impl<'a> DirectiveSource<'a> {
    pub(crate) fn new(source: &'a Source, loader_key: Option<&'a str>) -> Self {
        Self {
            source,
            loader_key,
            revision: OnceCell::new(),
        }
    }

    pub(crate) fn site(&self, offset: u32) -> Site {
        let name = self.loader_key.unwrap_or(&self.source.name);
        let revision = self
            .revision
            .get_or_init(|| blake3::hash(self.source.text.as_bytes()));
        let mut digest = blake3::Hasher::new();
        digest.update(b"oxblade:directive-site:v1");
        crate::region::hash_field(&mut digest, name.as_bytes());
        digest.update(&offset.to_le_bytes());
        digest.update(revision.as_bytes());
        Site {
            key: digest.finalize().to_hex().to_string(),
        }
    }
}

/// Source, request and helper access made available to a function directive.
pub struct DirectiveContext<'r, 'a> {
    pub(crate) opener: (&'r DirectiveSource<'r>, u32),
    pub(crate) request: &'r RequestContext<'a>,
    pub(crate) region_state: Option<&'r crate::region::RegionState>,
    pub(crate) region_completion: Option<&'r Cell<bool>>,
    pub(crate) completion_rejection: Option<&'r crate::error::CompletionRejection>,
    pub(crate) region_output: bool,
    pub(crate) span: Span,
    pub(crate) helper_call: &'r DirectiveHelperCall<'r, 'a>,
    pub(crate) stacks: StackContext<'r>,
    pub(crate) plain_text: bool,
    pub(crate) body_has_deferred_parent: bool,
    pub(crate) mount: Option<MountSite<'r>>,
    pub(crate) structural: Option<&'r FrameFacts>,
}

type DirectiveHelperCall<'r, 'a> = dyn Fn(&str, Vec<Value<'a>>) -> Result<Value<'a>> + 'r;

impl<'r, 'a> DirectiveContext<'r, 'a> {
    /// Identifies this directive when selected as a compiled mount site.
    pub fn mount_site(&self) -> Option<MountSite<'_>> {
        self.mount
    }

    /// Returns the read-only frames from before dispatch, when tracking is enabled.
    pub fn structural_frames(&self) -> Option<StructuralFrames<'_>> {
        self.structural.map(StructuralFrames)
    }

    /// Identifies the opener of this inline, eager block, or lazy block directive.
    ///
    /// This describes where the directive was compiled, not where its view was called.
    ///
    /// ```
    /// use oxblade::{engine::Environment, loader::MemoryLoader};
    ///
    /// let blade = Environment::builder(MemoryLoader::new())
    ///     .directive_fn("site_key", |_, out, cx| out.escaped(cx.site().key()))?
    ///     .build();
    /// let first = blade.render_str("@site_key", Default::default())?;
    /// let second = blade.render_str("@site_key", Default::default())?;
    /// assert_eq!(first, second);
    /// # Ok::<(), oxblade::error::Error>(())
    /// ```
    pub fn site(&self) -> Site {
        self.opener.0.site(self.opener.1)
    }

    /// Returns the request facts for this render.
    pub fn request(&self) -> &'r RequestContext<'a> {
        self.request
    }

    /// Returns whether the current render disables HTML escaping for ordinary echoes.
    pub fn plain_text(&self) -> bool {
        self.plain_text
    }

    /// Returns whether the eager block's body contains unresolved `@parent` markers.
    ///
    /// When true, forward the original HTML to the active directive output instead of
    /// storing it for reuse. Returns false for inline or lazy callbacks. Use
    /// [`Body::has_deferred_parent`] after rendering a lazy body.
    pub fn body_has_deferred_parent(&self) -> bool {
        self.body_has_deferred_parent
    }

    /// Returns host state while executing a region body.
    pub fn region_state(&self) -> Option<&crate::region::RegionState> {
        self.region_state
    }

    /// Requests early completion of the innermost active region body.
    ///
    /// The template stops after the callback returns successfully. Written bytes
    /// and completed effects remain. If the callback returns an error, the request
    /// still takes effect if an enclosing callback catches that error and recovers.
    ///
    /// The directive must write directly to the region body's output. Ordinary
    /// control flow is allowed, but captures (including Rust stack writers) and
    /// separately rendered views are not.
    /// A top-level lazy callback can render its body and then request completion.
    ///
    /// Returns a render error at the directive outside a region body, inside a
    /// capture, or when the region did not opt in through
    /// [`crate::region::Registration::allow_early_completion`].
    ///
    /// ```
    /// # fn main() -> oxblade::error::Result<()> {
    /// use oxblade::{engine::Environment, loader::MemoryLoader, region::Registration};
    ///
    /// let blade = Environment::builder(MemoryLoader::new())
    ///     .region_fn(
    ///         "panel", "endpanel",
    ///         Registration::new("example.panel", "1").allow_early_completion(),
    ///         |region| {
    ///             let capture = region.render_body_plain(Default::default())?;
    ///             region.out().write_body(capture)
    ///         },
    ///     )?
    ///     .block_directive_fn_lazy("placeholder", "endplaceholder", |_, body, out, cx| {
    ///         let html = body.render()?;
    ///         out.raw(html.as_str())?;
    ///         cx.complete_region()
    ///     })?
    ///     .build();
    ///
    /// let html = blade.render_str(
    ///     "@panel()@placeholder()<loading/>@endplaceholder\n<expensive/>@endpanel",
    ///     Default::default(),
    /// )?;
    /// assert_eq!(html, "<loading/>");
    /// # Ok(())
    /// # }
    /// ```
    pub fn complete_region(&self) -> Result<()> {
        let error = |message| Error::new(ErrorKind::Render, message, Some(self.span));
        if self.region_state.is_none() {
            return Err(error("cannot complete a region outside a region body"));
        }
        if !self.region_output || self.stacks.is_capturing() {
            return Err(crate::error::CompletionRejection::reject(
                self.completion_rejection,
                self.span,
            ));
        }
        let completion = self
            .region_completion
            .ok_or_else(|| error("this region does not allow early completion"))?;
        completion.set(true);
        Ok(())
    }

    /// Accesses the current render's stacks and explicit `@once` keys.
    pub fn stacks(&self) -> &StackContext<'_> {
        &self.stacks
    }

    /// Calls an application helper or built-in function with evaluated values.
    pub fn call(&self, name: &str, values: Vec<Value<'a>>) -> Result<Value<'a>> {
        (self.helper_call)(name, values)
    }

    /// Translates a message through the registered application translator.
    pub fn translate(&self, message: impl Into<String>) -> Result<String> {
        self.call("__", vec![Value::string(message.into())])?
            .display()
    }

    /// Formats a date with the engine's PHP-compatible date formatting helper.
    #[cfg(feature = "format")]
    pub fn format_date(&self, date: &Value<'a>, format: &str) -> Result<String> {
        let date = self.call("date", vec![date.clone()])?;
        crate::formatting::method(
            "format",
            &date,
            vec![crate::value::Arg::Value(Value::string(format.to_owned()))],
        )
        .ok_or_else(|| fault("date formatting is unavailable"))??
        .display()
    }
}

/// A typed argument accepted by a custom condition.
pub trait ConditionArgument {
    /// Whether a trailing argument can be omitted.
    const OPTIONAL: bool = false;

    /// Argument representation borrowed for one invocation.
    type Borrowed<'a>;

    /// Reads the runtime argument without implicit type coercion.
    fn read<'a>(value: &'a Value<'_>) -> Result<Self::Borrowed<'a>>;

    /// Describes the argument to the static checker.
    fn shape() -> TypeDesc;
}

macro_rules! condition_arg {
    ($ty:ty, $borrowed:ty, $read:ident, $shape:ident) => {
        impl ConditionArgument for $ty {
            type Borrowed<'a> = $borrowed;
            fn read<'a>(value: &'a Value<'_>) -> Result<Self::Borrowed<'a>> {
                $read(value)
            }
            fn shape() -> TypeDesc {
                TypeDesc::$shape
            }
        }
    };
}

condition_arg!(&'static str, &'a str, string, String);
condition_arg!(String, String, owned_string, String);

fn owned_string(value: &Value<'_>) -> Result<String> {
    string(value).map(str::to_owned)
}
condition_arg!(i64, i64, integer, Int);
condition_arg!(bool, bool, boolean, Bool);

fn float(value: &Value<'_>) -> Result<f64> {
    match value.scalar() {
        Value::Float(value) => Ok(value),
        _ => Err(fault(format!("expected float, got {}", value.type_name()))),
    }
}

condition_arg!(f64, f64, float, Float);

impl<T: ConditionArgument> ConditionArgument for Option<T> {
    const OPTIONAL: bool = true;

    type Borrowed<'a> = Option<T::Borrowed<'a>>;

    fn read<'a>(value: &'a Value<'_>) -> Result<Self::Borrowed<'a>> {
        (!value.is_null()).then(|| T::read(value)).transpose()
    }

    fn shape() -> TypeDesc {
        TypeDesc::Option(Box::new(T::shape()))
    }
}

/// Converts a typed Rust closure to a condition usable from Blade.
pub trait Condition<Args> {
    /// Returns the runtime handler and the types expected by its parameters.
    fn into_condition(self) -> (Helper, Vec<TypeDesc>);
}

impl<F> Condition<()> for F
where
    F: Fn() -> bool + Send + Sync + 'static,
{
    fn into_condition(self) -> (Helper, Vec<TypeDesc>) {
        (
            Arc::new(move |args| {
                if !args.is_empty() {
                    return Err(fault("condition expects no arguments"));
                }
                Ok(Value::Bool(self()))
            }),
            Vec::new(),
        )
    }
}

macro_rules! condition {
    ($($arg:ident : $value:ident),+) => {
        impl<F, $($arg),+> Condition<($($arg,)+)> for F
        where
            $($arg: ConditionArgument + 'static,)+
            F: Fn($($arg),+) -> bool + for<'v> Fn($($arg::Borrowed<'v>),+) -> bool
                + Send + Sync + 'static,
        {
            fn into_condition(self) -> (Helper, Vec<TypeDesc>) {
                (Arc::new(move |args| {
                    let optional = [$($arg::OPTIONAL),+];
                    let max = optional.len();
                    let min = optional.iter().rposition(|optional| !optional).map_or(0, |index| index + 1);
                    if !(min..=max).contains(&args.len()) {
                        return Err(fault(format!("condition expects {min} to {max} arguments, got {}", args.len())));
                    }
                    let mut args = args.iter();
                    $(let $value = $arg::read(args.next().unwrap_or(&Value::Null))?;)+
                    Ok(Value::Bool(self($($value),+)))
                }), vec![$($arg::shape()),+])
            }
        }
    };
}

condition!(A: a);
condition!(A: a, B: b);
condition!(A: a, B: b, C: c);
condition!(A: a, B: b, C: c, D: d);
condition!(A: a, B: b, C: c, D: d, E: e);
condition!(A: a, B: b, C: c, D: d, E: e, G: g);

impl<L: crate::loader::Loader> crate::engine::EnvironmentBuilder<L> {
    /// Registers a template expansion with positional placeholders (`{0}`, `{1}`, …) and an
    /// optional `{args}`.
    ///
    /// Returns an error if the name is reserved as a block directive's closer.
    ///
    /// ```
    /// use oxblade::{engine::Environment, loader::MemoryLoader};
    /// use serde_json::json;
    ///
    /// let views = MemoryLoader::new().view("v", "@shout(name)");
    /// let env = Environment::builder(views)
    ///     .directive("shout", "<strong>{{ {0} }}!</strong>")?
    ///     .build();
    /// assert_eq!(
    ///     env.render_json("v", &json!({ "name": "Ada" }))?,
    ///     "<strong>Ada!</strong>"
    /// );
    /// # Ok::<(), oxblade::error::Error>(())
    /// ```
    pub fn directive(mut self, name: &str, template: impl Into<String>) -> Result<Self> {
        self.clear_inline(name)?;
        self.0.directives.register_exact_directive(name, true);
        self.0
            .directives
            .compile_config
            .set_template(name, Arc::from(template.into()));
        Ok(self)
    }

    /// Registers a function directive that writes output with access to the request and helpers.
    ///
    /// Use [`DirectiveArgs::iter_labeled`] to read optional labels such as `text: 'new'`.
    ///
    /// Returns an error if the name is reserved as a block directive's closer.
    pub fn directive_fn<F>(mut self, name: &str, callback: F) -> Result<Self>
    where
        F: for<'r, 'a> Fn(
                DirectiveArgs<'r, 'a>,
                &mut DirectiveOutput<'_>,
                &DirectiveContext<'r, 'a>,
            ) -> Result<()>
            + Send
            + Sync
            + 'static,
    {
        self.clear_inline(name)?;
        self.0.directives.register_exact_directive(name, true);
        Arc::make_mut(&mut self.0.extensions)
            .function_directives
            .insert(name.to_owned(), Arc::new(callback));
        Ok(self)
    }

    /// Registers matching case-sensitive block directives, without their leading `@`.
    ///
    /// The callback receives the evaluated arguments, rendered body, output writer and context.
    /// Use [`DirectiveArgs::iter_labeled`] to read optional labels on the opener.
    /// Openers and closers consume the following newline like inline function directives.
    ///
    /// Returns an error if the closer is already an opener or another kind of directive,
    /// or if the opener is already a closer. Closing names may be shared by multiple blocks.
    ///
    /// The body is trusted HTML. Forward it as-is with `out.raw(body.as_str())`. Its first
    /// unchanged write to this output is already charged, while any further writes cost bytes.
    /// A body that is discarded still costs the bytes it took to render.
    /// Eager blocks return an error in plain-text renders instead of capturing unescaped text as HTML.
    pub fn block_directive_fn<F>(self, name: &str, end: &str, callback: F) -> Result<Self>
    where
        F: for<'r, 'a> Fn(
                DirectiveArgs<'r, 'a>,
                &Html,
                &mut DirectiveOutput<'_>,
                &DirectiveContext<'r, 'a>,
            ) -> Result<()>
            + Send
            + Sync
            + 'static,
    {
        #[cfg(feature = "check")]
        {
            self.block_directive_fn_with_signature(name, end, callback, default_block_signature())
        }
        #[cfg(not(feature = "check"))]
        {
            self.register_block(name, end, BlockCallback::Eager(Arc::new(callback)))
        }
    }

    /// Registers a block function directive with an explicit argument signature for the checker.
    ///
    /// The function writes its output directly, so the signature's return type is not used.
    /// The signature checks argument positions. Labels are metadata for the callback.
    /// Returns the same registration errors as [`Self::block_directive_fn`].
    #[cfg(feature = "check")]
    pub fn block_directive_fn_with_signature<F>(
        self,
        name: &str,
        end: &str,
        callback: F,
        signature: crate::check::Signature,
    ) -> Result<Self>
    where
        F: for<'r, 'a> Fn(
                DirectiveArgs<'r, 'a>,
                &Html,
                &mut DirectiveOutput<'_>,
                &DirectiveContext<'r, 'a>,
            ) -> Result<()>
            + Send
            + Sync
            + 'static,
    {
        self.register_block(
            name,
            end,
            BlockCallback::Eager(Arc::new(callback)),
            signature,
        )
    }

    /// Registers a block whose callback decides whether to render its body.
    ///
    /// The opener arguments are evaluated before the callback. Call [`Body::render`]
    /// at most once to capture the body as trusted HTML. Its first unchanged write
    /// through `out.raw(html.as_str())` is already charged, just as for an eager block.
    ///
    /// Syntax and registration errors are the same as for [`Self::block_directive_fn`].
    /// The checker always visits the body, even if the callback never renders it.
    ///
    /// ```
    /// # fn main() -> oxblade::error::Result<()> {
    /// use oxblade::{engine::Environment, extend::Body, loader::MemoryLoader};
    ///
    /// let blade = Environment::builder(MemoryLoader::new())
    ///     .block_directive_fn_lazy("show_when", "endshow_when", |args, body: Body, out, _| {
    ///         if args.string(0)? == "yes" {
    ///             out.raw(body.render()?.as_str())?;
    ///         }
    ///         Ok(())
    ///     })?
    ///     .build();
    /// assert_eq!(
    ///     blade.render_str("@show_when('no'){{ not_evaluated() }}@endshow_when", Default::default())?,
    ///     ""
    /// );
    /// # Ok(())
    /// # }
    /// ```
    pub fn block_directive_fn_lazy<F>(self, name: &str, end: &str, callback: F) -> Result<Self>
    where
        F: for<'r, 'a> Fn(
                DirectiveArgs<'r, 'a>,
                Body<'_>,
                &mut DirectiveOutput<'_>,
                &DirectiveContext<'r, 'a>,
            ) -> Result<()>
            + Send
            + Sync
            + 'static,
    {
        #[cfg(feature = "check")]
        {
            self.block_directive_fn_lazy_with_signature(
                name,
                end,
                callback,
                default_block_signature(),
            )
        }
        #[cfg(not(feature = "check"))]
        {
            self.register_block(name, end, BlockCallback::Lazy(Arc::new(callback)))
        }
    }

    /// Registers a lazy block function directive with an explicit argument signature.
    ///
    /// The signature is for static checking and its return type is not used.
    /// Returns the same registration errors as [`Self::block_directive_fn_lazy`].
    #[cfg(feature = "check")]
    pub fn block_directive_fn_lazy_with_signature<F>(
        self,
        name: &str,
        end: &str,
        callback: F,
        signature: crate::check::Signature,
    ) -> Result<Self>
    where
        F: for<'r, 'a> Fn(
                DirectiveArgs<'r, 'a>,
                Body<'_>,
                &mut DirectiveOutput<'_>,
                &DirectiveContext<'r, 'a>,
            ) -> Result<()>
            + Send
            + Sync
            + 'static,
    {
        self.register_block(
            name,
            end,
            BlockCallback::Lazy(Arc::new(callback)),
            signature,
        )
    }

    fn register_block(
        mut self,
        name: &str,
        end: &str,
        callback: BlockCallback,
        #[cfg(feature = "check")] signature: crate::check::Signature,
    ) -> Result<Self> {
        use crate::ast::DirectiveName::EndCustomBlock;

        if name == end {
            return Err(Error::new(
                ErrorKind::Compile,
                format!("block directive `@{name}` cannot close with its own name"),
                None,
            ));
        }
        if matches!(self.0.directives.resolve(end), Some(directive) if !matches!(directive, EndCustomBlock(_)))
        {
            return Err(Error::new(
                ErrorKind::Compile,
                format!(
                    "cannot register block directive `@{name}`: closing name `@{end}` is already a directive"
                ),
                None,
            ));
        }
        self.clear_inline(name)?;
        self.0.directives.register_block_directive(
            name,
            end,
            matches!(callback, BlockCallback::Lazy(_)),
        );
        let extensions = Arc::make_mut(&mut self.0.extensions);
        extensions
            .block_directives
            .insert(name.to_owned(), callback);
        #[cfg(feature = "check")]
        extensions
            .directive_signatures
            .insert(name.to_owned(), signature);
        Ok(self)
    }

    pub(crate) fn clear_inline(&mut self, name: &str) -> Result<()> {
        if self.0.directives.is_region_directive(name) {
            return Err(Error::new(
                ErrorKind::Compile,
                format!("cannot register directive `@{name}`: this name belongs to a region"),
                None,
            ));
        }
        if self.0.directives.is_closure_directive(name) {
            return Err(Error::new(
                ErrorKind::Compile,
                format!(
                    "cannot register directive `@{name}`: this name belongs to a closure directive"
                ),
                None,
            ));
        }
        if self.0.directives.is_block_closer(name) {
            return Err(Error::new(
                ErrorKind::Compile,
                format!("cannot register directive `@{name}`: this name closes a block directive"),
                None,
            ));
        }
        let extensions = Arc::make_mut(&mut self.0.extensions);
        self.0.directives.compile_config.remove_template(name);
        extensions.function_directives.shift_remove(name);
        extensions.block_directives.shift_remove(name);
        #[cfg(feature = "check")]
        extensions.directive_signatures.shift_remove(name);
        self.0.aliases.shift_remove(name);
        Ok(())
    }

    pub(crate) fn register_condition_name(&mut self, name: &str) -> Result<()> {
        for candidate in [
            name.to_owned(),
            format!("unless{name}"),
            format!("else{name}"),
            format!("end{name}"),
        ] {
            if self.0.directives.is_region_directive(&candidate) {
                return Err(Error::new(
                    ErrorKind::Compile,
                    format!(
                        "cannot register condition `@{name}`: `@{candidate}` belongs to a region"
                    ),
                    None,
                ));
            }
            if self.0.directives.is_closure_directive(&candidate) {
                return Err(Error::new(
                    ErrorKind::Compile,
                    format!(
                        "cannot register condition `@{name}`: `@{candidate}` belongs to a closure directive"
                    ),
                    None,
                ));
            }
            if self.0.directives.is_block_closer(&candidate) {
                return Err(Error::new(
                    ErrorKind::Compile,
                    format!(
                        "cannot register condition `@{name}`: `@{candidate}` closes a block directive"
                    ),
                    None,
                ));
            }
        }
        self.0.directives.register_condition(name);
        Ok(())
    }

    /// Registers a typed Blade condition (`@<name>`, `@else<name>`, `@unless<name>`, `@end<name>`).
    ///
    /// Returns an error if any of these names already closes a block directive.
    ///
    /// ```
    /// use oxblade::{engine::Environment, loader::MemoryLoader};
    /// use serde_json::json;
    ///
    /// let views = MemoryLoader::new().view(
    ///     "v",
    ///     "@feature('beta')on @elsefeature('alpha')alpha @else off @endfeature",
    /// );
    /// let env = Environment::builder(views)
    ///     .condition("feature", |flag: String| flag == "beta")?
    ///     .build();
    /// assert_eq!(env.render_json("v", &json!({}))?.trim(), "on");
    /// # Ok::<(), oxblade::error::Error>(())
    /// ```
    pub fn condition<Args>(mut self, name: &str, callback: impl Condition<Args>) -> Result<Self> {
        self.register_condition_name(name)?;
        Arc::make_mut(&mut self.0.extensions)
            .conditions
            .insert(name.to_owned(), callback.into_condition());
        Ok(self)
    }

    pub(crate) fn install_condition_check(&mut self) {
        let extensions = &self.0.extensions;
        let mut conditions: IndexMap<_, _> = extensions
            .legacy_conditions
            .iter()
            .filter_map(|name| Some((name.clone(), self.0.helpers.get(name)?.clone())))
            .collect();
        conditions.extend(
            extensions
                .conditions
                .iter()
                .map(|(name, (callback, _))| (name.clone(), callback.clone())),
        );
        if conditions.is_empty() {
            return;
        }
        Arc::make_mut(&mut self.0.helpers).insert(
            "Blade::check".into(),
            Arc::new(move |args| {
                let [name, args @ ..] = args else {
                    return Err(fault("Blade::check requires a condition name"));
                };
                let name = string(name)?;
                let condition = conditions
                    .get(name)
                    .ok_or_else(|| fault(format!("unknown condition `{name}`")))?;
                condition(args)
            }),
        );
    }

    /// Registers a source transform that runs before Blade protects raw regions.
    ///
    /// Without a stable identity, the transform runs again on each render. Use
    /// [`Self::prepare_source_with_registration`] for a deterministic transform.
    pub fn prepare_source(self, callback: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        self.source_hook(None, Arc::new(callback))
    }

    /// Registers a source preparation transform whose result can be cached across renders.
    ///
    /// The callback must be deterministic for its input and registration. Give it a
    /// package-qualified ID and change the version whenever its behavior (including
    /// captured configuration) changes. Hooks run in registration order within each stage.
    pub fn prepare_source_with_registration(
        self,
        registration: crate::region::Registration,
        callback: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> Self {
        self.source_hook(Some(registration), Arc::new(callback))
    }

    /// Registers a source transform that sees opaque markers for raw regions and comments.
    ///
    /// Without a stable identity, the transform runs again on each render. Use
    /// [`Self::precompiler_with_registration`] for a deterministic transform.
    pub fn precompiler(self, callback: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        self.precompiler_hook(None, Arc::new(move |source, _| callback(source)))
    }

    /// Registers a precompiler whose result can be cached across renders.
    ///
    /// The callback sees opaque markers for protected source. The identity and
    /// determinism rules are the same as for [`Self::prepare_source_with_registration`].
    pub fn precompiler_with_registration(
        self,
        registration: crate::region::Registration,
        callback: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> Self {
        self.precompiler_hook(
            Some(registration),
            Arc::new(move |source, _| callback(source)),
        )
    }

    /// Registers a context-aware precompiler that receives the finalized [`PrecompilerContext`].
    ///
    /// The callback sees opaque markers for protected source and can inspect the effective
    /// [`PrecompilerContext::tag_namespaces`] registered on the environment, including namespaces
    /// added after the precompiler itself. Without a stable identity, the transform runs again on
    /// each render; use [`Self::precompiler_with_context_and_registration`] for a cacheable
    /// deterministic transform.
    ///
    /// ```
    /// use oxblade::{engine::Environment, loader::MemoryLoader};
    /// use serde_json::json;
    ///
    /// let views = MemoryLoader::new().view("v", "ns={{ ns }}");
    /// let env = Environment::builder(views)
    ///     .precompiler_with_context(|source, cx| {
    ///         let prefix = cx.tag_namespace("ui").unwrap_or("none");
    ///         source.replace("{{ ns }}", prefix)
    ///     })
    ///     .tag_namespace("ui", "ui::")?
    ///     .build();
    /// assert_eq!(env.render_json("v", &json!({}))?, "ns=ui::");
    /// # Ok::<(), oxblade::error::Error>(())
    /// ```
    pub fn precompiler_with_context(
        self,
        callback: impl for<'a> Fn(&str, PrecompilerContext<'a>) -> String + Send + Sync + 'static,
    ) -> Self {
        self.precompiler_hook(None, Arc::new(callback))
    }

    /// Registers a context-aware precompiler whose result can be cached across renders.
    ///
    /// The callback sees opaque markers for protected source and the finalized
    /// [`PrecompilerContext`]. Because custom tag namespaces are already part of the compile
    /// configuration hash, cached outputs automatically invalidate when tag namespaces change.
    /// Give it a package-qualified ID and change the version whenever its other behavior changes.
    pub fn precompiler_with_context_and_registration(
        self,
        registration: crate::region::Registration,
        callback: impl for<'a> Fn(&str, PrecompilerContext<'a>) -> String + Send + Sync + 'static,
    ) -> Self {
        self.precompiler_hook(Some(registration), Arc::new(callback))
    }

    /// Registers a transform for the source of escaped echoes.
    ///
    /// The callback receives what stands between the braces of each `{{ … }}` echo, in template
    /// text and in component attribute values, with Blade comments removed, before the expression
    /// is parsed. Transforms run in registration order and each one receives the previous result.
    /// Return `None` to keep the source and its exact positions, or `Some(text)` to parse `text`
    /// in its place: the positions reported for it then lie inside the echo. An error fails the
    /// compilation at the echo. Raw echoes, legacy echoes and `@{{ … }}` are not transformed.
    /// The replacements returned by all transforms in one template compilation, including
    /// intermediate results in a chain, may total at most 8 MiB. A budgeted compilation
    /// also charges the replacement bytes to its work allowance before using them.
    ///
    /// The registration identifies the transform in loader cache keys and bound region selections.
    /// The callback must be deterministic for its input and registration. Change the version
    /// whenever its behaviour, including captured configuration, changes.
    ///
    /// ```
    /// use oxblade::{engine::Environment, loader::MemoryLoader, region::Registration};
    ///
    /// let views = MemoryLoader::new().view("page", "Hello, {{ GREETING }}!");
    /// let env = Environment::builder(views)
    ///     .echo_source(Registration::new("example.greeting", "1"), |source| {
    ///         Ok(source.trim().eq("GREETING").then(|| "'ADA'".to_owned()))
    ///     })
    ///     .build();
    /// let html = env.render("page", Default::default()).unwrap();
    /// assert_eq!(html, "Hello, ADA!");
    /// ```
    pub fn echo_source(
        mut self,
        registration: crate::region::Registration,
        callback: impl Fn(&str) -> Result<Option<String>> + Send + Sync + 'static,
    ) -> Self {
        self.0
            .directives
            .compile_config
            .register_echo_source(registration);
        Arc::make_mut(&mut self.0.extensions)
            .echo_sources
            .push(Arc::new(callback));
        self
    }

    fn source_hook(
        mut self,
        registration: Option<crate::region::Registration>,
        callback: SourceHook,
    ) -> Self {
        let extensions = Arc::make_mut(&mut self.0.extensions);
        if let Some(registration) = registration {
            self.0
                .directives
                .compile_config
                .register_source_hook(registration, false);
        } else {
            extensions.has_unkeyed_source_hook = true;
        }
        extensions.prepare.push(callback);
        self
    }

    fn precompiler_hook(
        mut self,
        registration: Option<crate::region::Registration>,
        callback: PrecompilerHook,
    ) -> Self {
        let extensions = Arc::make_mut(&mut self.0.extensions);
        if let Some(registration) = registration {
            self.0
                .directives
                .compile_config
                .register_source_hook(registration, true);
        } else {
            extensions.has_unkeyed_source_hook = true;
        }
        extensions.precompilers.push(callback);
        self
    }

    /// Formats fields marked with the same `#[shape(display = "...")]` in typed view data.
    pub fn stringable(
        mut self,
        name: impl Into<String>,
        callback: impl Fn(&Value<'_>) -> String + Send + Sync + 'static,
    ) -> Self {
        Arc::make_mut(&mut self.0.extensions)
            .display
            .insert(name.into(), Arc::new(callback));
        self
    }

    /// Registers a typed data callback that runs when a matching view is created.
    ///
    /// Returned data must be safe to drop after bounded serialization. See
    /// [`crate::engine::Environment::shape_data`] for the serialization requirements.
    pub fn creator<I, P, F, T>(mut self, patterns: I, callback: F) -> Self
    where
        I: IntoIterator<Item = P>,
        P: AsRef<str>,
        T: crate::Shape + serde::Serialize,
        F: for<'a> Fn(ViewData<'_, 'a>) -> T + Send + Sync + 'static,
    {
        Arc::make_mut(&mut self.0.extensions)
            .creators
            .extend(ViewEvent::register(patterns, callback));
        self
    }

    /// Registers a typed data callback that runs after creators, before a matching view renders.
    ///
    /// Returned data must be safe to drop after bounded serialization. See
    /// [`crate::engine::Environment::shape_data`] for the serialization requirements.
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// use oxblade::{engine::Environment, loader::MemoryLoader};
    /// use serde_json::json;
    ///
    /// let views = MemoryLoader::new().view("posts.index", "{{ app_name }}: {{ heading }}");
    /// let env = Environment::builder(views)
    ///     .composer(["posts.*"], |_| {
    ///         BTreeMap::from([("app_name", "Catalog")])
    ///     })
    ///     .build();
    /// assert_eq!(
    ///     env.render_json("posts.index", &json!({ "heading": "Books" }))?,
    ///     "Catalog: Books"
    /// );
    /// # Ok::<(), oxblade::error::Error>(())
    /// ```
    pub fn composer<I, P, F, T>(mut self, patterns: I, callback: F) -> Self
    where
        I: IntoIterator<Item = P>,
        P: AsRef<str>,
        T: crate::Shape + serde::Serialize,
        F: for<'a> Fn(ViewData<'_, 'a>) -> T + Send + Sync + 'static,
    {
        Arc::make_mut(&mut self.0.extensions)
            .composers
            .extend(ViewEvent::register(patterns, callback));
        self
    }
}
