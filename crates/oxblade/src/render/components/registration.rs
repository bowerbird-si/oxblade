use std::{
    any::{Any, TypeId},
    cell::{OnceCell, RefCell},
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

use serde::{Serialize, de::DeserializeOwned};

use crate::{
    attributes::AttributeBag,
    error::{Error, LimitDiagnostic, Result},
    library::fault,
    shape::{Direction, Shape, TypeDesc, TypeRegistry},
    value::{Arg, Object, Value, ValueMap},
};

use super::{decode, snake_case};
use crate::extend::{DirectiveSource, Site, StackContext};

type Constructor =
    for<'a> fn(ValueMap<'a>, &ComponentServices) -> Result<Option<Box<dyn ComponentInstance>>>;

pub(crate) type PrefixComponent = Arc<
    dyn Fn(&str, &str, &ComponentContext<'_, '_>, &mut Output) -> Result<PrefixComponentRender>
        + Send
        + Sync,
>;

/// Compilation and slot-capture options for a [`component_prefix`](crate::engine::EnvironmentBuilder::component_prefix) handler.
///
/// The default matches stock Blade component tag semantics: slot names are
/// normalized to snake case, slot bodies are trimmed, closing `</x-slot>` tags
/// lower like Blade's `@endslot`, and paired closing component tags consume a
/// following line ending.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct PrefixComponentOptions {
    preserve_slots: bool,
    preserve_closing_newline: bool,
}

impl PrefixComponentOptions {
    /// Creates default prefix component options matching stock Blade component tags.
    pub fn new() -> Self {
        Self::default()
    }

    /// Preserves authored slot names and untrimmed slot bodies for this prefix.
    ///
    /// When enabled, `<x-slot>` tags inside components matched by this prefix do
    /// not inject synthetic Blade tag-compiler spaces, `</x-slot>` preserves a
    /// following structural directive's opening marker boundary, [`Slots::names`]
    /// yields the authored slot names, and [`Slots::marked`] returns untrimmed
    /// slot HTML and marker sites. [`Slots::text`] and view bindings keep stock
    /// snake-case, trimmed Blade slot semantics.
    pub fn preserve_slots(mut self, preserve: bool) -> Self {
        self.preserve_slots = preserve;
        self
    }

    /// Keeps a line ending immediately after a paired closing tag for this prefix.
    ///
    /// Self-closing tags keep stock Blade newline consumption.
    pub fn preserve_closing_newline(mut self, preserve: bool) -> Self {
        self.preserve_closing_newline = preserve;
        self
    }

    pub(crate) fn preserves_slots(self) -> bool {
        self.preserve_slots
    }

    pub(crate) fn preserves_closing_newline(self) -> bool {
        self.preserve_closing_newline
    }

    pub(crate) fn is_default(self) -> bool {
        !self.preserve_slots && !self.preserve_closing_newline
    }
}

#[derive(Clone)]
pub(crate) struct RegisteredPrefixComponent {
    pub(crate) render: PrefixComponent,
    pub(crate) options: PrefixComponentOptions,
}

/// Constructor and view name for a registered class component.
#[derive(Clone, Copy)]
pub struct ComponentRegistration {
    /// Tag name without the `x-` prefix.
    pub name: &'static str,
    #[doc(hidden)]
    pub fields: fn(&mut TypeRegistry) -> TypeDesc,
    #[doc(hidden)]
    pub construct: Constructor,
}

#[derive(Clone)]
pub(crate) struct RegisteredComponent {
    pub(crate) registration: ComponentRegistration,
    schema: Arc<ComponentSchema>,
}

struct ComponentSchema {
    types: TypeRegistry,
    shape: TypeDesc,
}

impl RegisteredComponent {
    pub(crate) fn new(registration: ComponentRegistration) -> Self {
        let mut types = TypeRegistry::default();
        let shape = (registration.fields)(&mut types);
        Self {
            registration,
            schema: Arc::new(ComponentSchema { types, shape }),
        }
    }
    pub(crate) fn marker_parameters(&self) -> std::collections::BTreeSet<String> {
        fn collect(
            out: &mut std::collections::BTreeSet<String>,
            shape: &TypeDesc,
            types: &TypeRegistry,
            depth: usize,
        ) {
            if depth >= 64 {
                return;
            }
            match shape {
                TypeDesc::Ref(name) => {
                    if let Some(ty) = types.get(name, Direction::Deserialize) {
                        collect(out, &ty.ty, types, depth + 1);
                    }
                }
                TypeDesc::Struct(fields) => {
                    for field in fields {
                        if field.flatten {
                            collect(out, &field.ty, types, depth + 1);
                        } else {
                            out.extend(
                                std::iter::once(field.name)
                                    .chain(field.aliases.iter().copied())
                                    .map(crate::lexer::component_parameter),
                            );
                        }
                    }
                }
                TypeDesc::Option(ty) | TypeDesc::Display { ty, .. } => {
                    collect(out, ty, types, depth + 1)
                }
                _ => {}
            }
        }
        let mut names = Default::default();
        collect(&mut names, &self.schema.shape, &self.schema.types, 0);
        names
    }
}

inventory::collect!(ComponentRegistration);

/// Iterates over class components linked into the application.
pub fn components() -> impl Iterator<Item = ComponentRegistration> {
    inventory::iter::<ComponentRegistration>
        .into_iter()
        .copied()
}

/// Already-built services made available to Rust component constructors.
#[derive(Clone, Default)]
pub struct ComponentServices(HashMap<TypeId, Arc<dyn Any + Send + Sync>>);

impl ComponentServices {
    pub(crate) fn insert<T: Send + Sync + 'static>(&mut self, service: T) {
        self.0.insert(TypeId::of::<T>(), Arc::new(service));
    }

    /// Clones a value registered under its concrete Rust type.
    pub fn get<T: Clone + Send + Sync + 'static>(&self) -> Result<T> {
        self.0
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
            .cloned()
            .ok_or_else(|| {
                fault(format!(
                    "no component service registered for `{}`",
                    std::any::type_name::<T>()
                ))
            })
    }
}

/// Borrowed slot storage passed from component dispatch to [`ComponentContext`].
#[derive(Clone, Copy)]
pub(super) struct ComponentSlots<'cx, 'a> {
    pub(super) slots: &'cx ValueMap<'a>,
    pub(super) raw_slots: Option<&'cx ValueMap<'a>>,
    pub(super) default_slot: &'cx Value<'a>,
    pub(super) had_named_default: bool,
}

/// Opening tag metadata for a template component invocation.
///
/// Reflects the tag written in the calling template even when an alias or
/// `<x-dynamic-component>` resolves to another target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ComponentOpener<'a> {
    name: &'a str,
    source_name: &'a str,
    self_closing: bool,
    dynamic: bool,
}

impl<'a> ComponentOpener<'a> {
    pub(crate) const fn new(
        name: &'a str,
        source_name: &'a str,
        self_closing: bool,
        dynamic: bool,
    ) -> Self {
        Self {
            name,
            source_name,
            self_closing,
            dynamic,
        }
    }

    /// Canonical component tag name from the caller (without `x-`, and with any
    /// registered tag namespace expanded to its component prefix).
    ///
    /// For `<x-dynamic-component ...>`, this is `"dynamic-component"`.
    pub const fn name(self) -> &'a str {
        self.name
    }

    /// Tag name as written in the calling template source (without `<` or `>`, and
    /// with any embedded Blade comments removed).
    ///
    /// For `<widgets:foo />`, this is `"widgets:foo"`; for `<x-oxwire-foo />`, this is
    /// `"x-oxwire-foo"`; for `<x-dynamic-component ... />`, this is `"x-dynamic-component"`.
    /// Preserved across component aliases and `<x-dynamic-component>` dispatch.
    pub const fn source_name(self) -> &'a str {
        self.source_name
    }

    /// Custom tag namespace written in the calling template, if any.
    ///
    /// Returns `Some("widgets")` for `<widgets:foo />` (registered via
    /// [`EnvironmentBuilder::tag_namespace`](crate::engine::EnvironmentBuilder::tag_namespace)),
    /// and `None` for standard `<x-...>` / `<x:...>` tags (including `<x-dynamic-component>`).
    /// Preserved across component aliases.
    pub fn namespace(self) -> Option<&'a str> {
        if self.source_name.starts_with("x-") || self.source_name.starts_with("x:") {
            return None;
        }
        self.source_name.split_once(':').map(|(ns, _)| ns)
    }

    /// Whether the calling tag was written in self-closing form (`<x-... />`).
    pub const fn self_closing(self) -> bool {
        self.self_closing
    }

    /// Whether this invocation arrived through Blade's `<x-dynamic-component>`.
    pub const fn is_dynamic(self) -> bool {
        self.dynamic
    }
}

/// Provenance of attribute keys contributed by spread (`{{ attributes }}`) or `:attributes`
/// [`AttributeBag`] values on a component's opening tag.
///
/// Explicitly distinguishes a tag invocation where provenance was captured (even if no keys were
/// forwarded) from an invocation where provenance could not be captured (such as a direct Rust
/// invocation without a template tag, or a legacy `@component` block).
///
/// Recorded keys match the exact post-merge keys present in [`ComponentContext::attributes`] —
/// including integer-named attributes re-indexed alongside local attributes during forwarding,
/// and excluding the routing `"component"` attribute stripped by `<x-dynamic-component>`.
///
/// ```
/// use oxblade::{
///     engine::Environment,
///     extend::{ForwardedKeys, PrefixComponentRender},
///     loader::MemoryLoader,
/// };
/// use serde_json::json;
///
/// let views = MemoryLoader::new()
///     .view(
///         "components.wrapper",
///         r#"<widgets:item id="local" {{ attributes }} />"#,
///     )
///     .view("page", r#"<x-wrapper data-extra="yes" />"#);
///
/// let env = Environment::builder(views)
///     .tag_namespace("widgets", "widgets")?
///     .component_prefix("widgets", |_, suffix, cx, out| {
///         let forwarded = match cx.forwarded_keys() {
///             ForwardedKeys::Recorded(keys) => keys.contains("data-extra") && !keys.contains("id"),
///             _ => false,
///         };
///         out.escaped(&format!("{suffix}:{forwarded}"))?;
///         Ok(PrefixComponentRender::Direct)
///     })
///     .build();
///
/// assert_eq!(env.render_json("page", &json!({}))?, "item:true");
/// # Ok::<(), oxblade::error::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ForwardedKeys<'a> {
    /// Forwarded-key provenance could not be captured for this invocation.
    Unavailable,
    /// Exact attribute keys contributed by spread or `:attributes` bags on the opening tag
    /// (may be empty).
    Recorded(&'a BTreeSet<String>),
}

impl<'a> ForwardedKeys<'a> {
    /// Returns the recorded forwarded-key set, or `None` when provenance is unavailable.
    pub const fn as_recorded(self) -> Option<&'a BTreeSet<String>> {
        match self {
            Self::Recorded(keys) => Some(keys),
            Self::Unavailable => None,
        }
    }

    /// Returns `true` when forwarded-key provenance is [`Self::Unavailable`].
    pub const fn is_unavailable(self) -> bool {
        matches!(self, Self::Unavailable)
    }

    /// Checks whether `key` was forwarded from a spread or `:attributes` bag, returning `None`
    /// when provenance is unavailable.
    pub fn contains(self, key: &str) -> Option<bool> {
        self.as_recorded().map(|keys| keys.contains(key))
    }
}

/// Data available after the caller's slots have rendered.
pub struct ComponentContext<'cx, 'a> {
    attributes: &'cx AttributeBag,
    data: &'cx ValueMap<'a>,
    slots: ComponentSlots<'cx, 'a>,
    services: &'cx ComponentServices,
    stacks: StackContext<'cx>,
    request: &'cx crate::engine::RequestContext<'a>,
    opener: Option<(&'cx DirectiveSource<'cx>, u32)>,
    opener_tag: Option<ComponentOpener<'cx>>,
    forwarded_keys: Option<&'cx BTreeSet<String>>,
    plain_text: bool,
    mount: Option<crate::extend::MountSite<'cx>>,
    structural: Option<&'cx crate::extend::FrameFacts>,
}

/// Where a component was invoked from and how its render escapes echoes.
pub(crate) struct ComponentOrigin<'cx> {
    pub(crate) opener: Option<(&'cx DirectiveSource<'cx>, u32)>,
    pub(crate) opener_tag: Option<ComponentOpener<'cx>>,
    pub(crate) forwarded_keys: Option<&'cx BTreeSet<String>>,
    pub(crate) plain_text: bool,
    pub(crate) mount: Option<crate::extend::MountSite<'cx>>,
    pub(crate) structural: Option<&'cx crate::extend::FrameFacts>,
}

impl<'cx, 'a> ComponentContext<'cx, 'a> {
    pub(super) fn new(
        attributes: &'cx AttributeBag,
        data: &'cx ValueMap<'a>,
        slots: ComponentSlots<'cx, 'a>,
        services: &'cx ComponentServices,
        stacks: StackContext<'cx>,
        request: &'cx crate::engine::RequestContext<'a>,
        origin: ComponentOrigin<'cx>,
    ) -> Self {
        Self {
            attributes,
            data,
            slots,
            services,
            stacks,
            request,
            opener: origin.opener,
            opener_tag: origin.opener_tag,
            forwarded_keys: origin.forwarded_keys,
            plain_text: origin.plain_text,
            mount: origin.mount,
            structural: origin.structural,
        }
    }

    /// Identifies this component when selected as a compiled mount site.
    pub fn mount_site(&self) -> Option<crate::extend::MountSite<'_>> {
        self.mount
    }

    /// Returns the read-only frames from before dispatch, when tracking is enabled.
    pub fn structural_frames(&self) -> Option<crate::extend::StructuralFrames<'_>> {
        self.structural.map(crate::extend::StructuralFrames)
    }

    /// Extra attributes from a class component tag, or all attributes from a prefix component tag.
    pub fn attributes(&self) -> &AttributeBag {
        self.attributes
    }

    /// Props, exposed methods, slots and attributes available to the view.
    pub fn data(&self) -> &ValueMap<'a> {
        self.data
    }

    /// Clones an already-built service registered under its type.
    pub fn service<T: Clone + Send + Sync + 'static>(&self) -> Result<T> {
        self.services.get()
    }

    /// Accesses the current render's stacks and explicit `@once` keys.
    pub fn stacks(&self) -> &StackContext<'_> {
        &self.stacks
    }

    /// Returns the request facts for this render, using defaults if none were supplied.
    pub fn request(&self) -> &'cx crate::engine::RequestContext<'a> {
        self.request
    }

    /// Identifies the calling component tag's opener using the same key derivation
    /// as [`DirectiveContext::site`](crate::extend::DirectiveContext::site).
    ///
    /// For an alias or dynamic component this is the tag in the caller, not
    /// the resolved component's view. Returns `None` if Rust invoked the component
    /// directly without a tag.
    pub fn site(&self) -> Option<Site> {
        self.opener.map(|(source, offset)| source.site(offset))
    }

    /// Returns metadata about the calling template tag that opened this component.
    ///
    /// For an alias or `<x-dynamic-component>`, this describes the tag written in the
    /// caller rather than the resolved target. Returns `None` if Rust invoked the
    /// component directly without a tag.
    pub fn opener(&self) -> Option<ComponentOpener<'cx>> {
        self.opener_tag
    }

    /// Returns the provenance of attribute keys contributed to this opening tag by spread
    /// (`{{ attributes }}`) or `:attributes` bags.
    ///
    /// Recorded keys match the exact keys produced in [`Self::attributes`] from forwarded bags
    /// (accounting for integer-key re-indexing during forwarding, and excluding the routing
    /// `"component"` key stripped by `<x-dynamic-component>`). Returns [`ForwardedKeys::Recorded`]
    /// (which may be empty) for every template-tag opener, including aliases,
    /// `<x-dynamic-component>`, and tags emitted by template directives. Returns
    /// [`ForwardedKeys::Unavailable`] when the component was invoked directly from Rust without
    /// a template tag or via a legacy `@component` block.
    pub fn forwarded_keys(&self) -> ForwardedKeys<'cx> {
        match self.forwarded_keys {
            Some(keys) => ForwardedKeys::Recorded(keys),
            None => ForwardedKeys::Unavailable,
        }
    }

    /// Returns whether the current render disables HTML escaping for ordinary echoes.
    pub fn plain_text(&self) -> bool {
        self.plain_text
    }

    /// Reads the rendered default and named slots.
    pub fn slots(&self) -> Slots<'cx, 'a> {
        Slots {
            slots: self.slots.slots,
            raw_slots: self.slots.raw_slots,
            default_slot: self.slots.default_slot,
            had_named_default: self.slots.had_named_default,
            budget: self.stacks.budget(),
            marked: self.stacks.marked(),
        }
    }
}

/// Access to rendered component slots by name.
pub struct Slots<'cx, 'a> {
    slots: &'cx ValueMap<'a>,
    raw_slots: Option<&'cx ValueMap<'a>>,
    default_slot: &'cx Value<'a>,
    had_named_default: bool,
    budget: &'cx crate::engine::RenderBudget,
    marked: bool,
}

impl<'cx, 'a> Slots<'cx, 'a> {
    /// Iterates over the names of all captured slots (`"slot"` and named slots).
    ///
    /// Stock components normalize names to snake case. Prefix components
    /// configured with [`PrefixComponentOptions::preserve_slots`] yield the
    /// authored slot names in capture order.
    pub fn names(&self) -> impl Iterator<Item = &'cx str> + use<'cx, 'a> {
        self.raw_slots
            .unwrap_or(self.slots)
            .keys()
            .map(String::as_str)
    }

    /// Iterates over only the explicitly authored named slots (`<x-slot>` / `@slot`)
    /// in capture order, excluding the implicit default body.
    ///
    /// `"slot"` is yielded if and only if the template explicitly authored a named
    /// slot called `"slot"`. Stock components normalize names to snake case; prefix
    /// components configured with [`PrefixComponentOptions::preserve_slots`] yield
    /// the authored names unchanged.
    pub fn named_names(&self) -> impl Iterator<Item = &'cx str> + use<'cx, 'a> {
        let had_named_default = self.had_named_default;
        self.raw_slots
            .unwrap_or(self.slots)
            .keys()
            .map(String::as_str)
            .filter(move |name| had_named_default || *name != crate::implicit::SLOT)
    }

    /// Returns the rendered slot contents, or an empty string if it was omitted.
    ///
    /// Plain-text renders return unescaped text. Use an escaped writer when forwarding
    /// it into HTML.
    pub fn text(&self, name: &str) -> String {
        self.slots
            .get(snake_case(name).as_ref())
            .and_then(|value| value.display().ok())
            .unwrap_or_default()
    }

    /// Returns the implicit default component body (outside any `<x-slot>` or `@slot`
    /// blocks), independent of any authored slot named `"slot"`.
    ///
    /// Plain-text renders return unescaped text. Use an escaped writer when forwarding
    /// it into HTML.
    pub fn default_text(&self) -> String {
        self.default_slot.display().unwrap_or_default()
    }

    /// Returns the rendered slot contents as a forwardable [`MarkedHtml`](crate::MarkedHtml)
    /// carrier, or `None` if the slot was omitted.
    ///
    /// Prefix components configured with [`PrefixComponentOptions::preserve_slots`]
    /// match authored slot names first (falling back to snake case) and preserve
    /// untrimmed slot bytes and marker sites.
    ///
    /// Structural marker sites survive only when the active render writes markers and the
    /// slot is trusted HTML. Clean value renders and unmarked captures receive clean
    /// [`MarkedHtml`](crate::MarkedHtml) with no marker sites. Charges copy work and output
    /// bytes against the active render's budget before cloning.
    ///
    /// # Errors
    ///
    /// Returns a render error when called in a plain-text render or if the slot holds a
    /// non-HTML value, or a limit error when copying the slot exceeds the active render's
    /// work or output budget.
    pub fn marked(&self, name: &str) -> Result<Option<crate::MarkedHtml>> {
        let value = self
            .raw_slots
            .and_then(|raw| raw.get(name))
            .or_else(|| self.slots.get(snake_case(name).as_ref()));
        let Some(value) = value else {
            return Ok(None);
        };
        self.value_to_marked(value).map(Some)
    }

    /// Returns the implicit default component body (outside any `<x-slot>` or `@slot`
    /// blocks) as a forwardable [`MarkedHtml`](crate::MarkedHtml) carrier, independent
    /// of any authored slot named `"slot"`.
    ///
    /// Prefix components configured with [`PrefixComponentOptions::preserve_slots`]
    /// preserve untrimmed bytes and marker sites, matching [`Slots::marked`].
    ///
    /// # Errors
    ///
    /// Returns a render error when called in a plain-text render or if the slot holds a
    /// non-HTML value, or a limit error when copying the slot exceeds the active render's
    /// work or output budget.
    pub fn default_marked(&self) -> Result<crate::MarkedHtml> {
        self.value_to_marked(self.default_slot)
    }

    fn value_to_marked(&self, value: &Value<'a>) -> Result<crate::MarkedHtml> {
        let Some((content, trusted_html, ledger)) = super::slot_parts(value) else {
            return Err(crate::library::fault("slot value is not trusted HTML"));
        };
        if !trusted_html {
            return Err(crate::library::fault(
                "a plain-text slot is not trusted HTML",
            ));
        }
        crate::MarkedHtml::from_slot(content, ledger, self.budget, self.marked)
    }
}

/// Bounded buffer for direct-render components.
pub struct Output {
    text: String,
    remaining: usize,
    overflow: bool,
    work: Option<SiteWork>,
    markers: Option<Box<crate::render::marked::MarkerLedger>>,
}

// Like its provisional byte limit, this allowance travels with Output even
// if a component hands it to a scoped worker. Settle it on every callback exit.
struct SiteWork {
    limit: usize,
    spent: usize,
}

impl SiteWork {
    fn charge(&mut self, amount: usize) -> Result<()> {
        self.spent = self
            .spent
            .checked_add(amount)
            .filter(|&spent| spent <= self.limit)
            .ok_or_else(|| LimitDiagnostic::Work.error(None))?;
        Ok(())
    }
}

impl Output {
    pub(super) fn new(limit: usize, work_limit: Option<usize>) -> Self {
        Self {
            text: String::new(),
            remaining: limit,
            overflow: false,
            work: work_limit.map(|limit| SiteWork { limit, spent: 0 }),
            markers: None,
        }
    }

    pub(super) fn site_work(&self) -> usize {
        self.work.as_ref().map_or(0, |work| work.spent)
    }

    /// Writes HTML already known to be safe.
    pub fn raw(&mut self, html: &str) -> Result<()> {
        self.reserve(html.len())?;
        if let Some((ledger, work)) = self.markers.as_mut().zip(self.work.as_mut()) {
            ledger.literal(self.text.len(), html, |amount| work.charge(amount))?;
        }
        self.text.push_str(html);
        Ok(())
    }

    /// Splices trusted marked HTML into a direct component's output.
    ///
    /// Sites survive whenever the component writes into a marked response
    /// (including captures within it). Ordinary value renders get only clean HTML.
    pub fn write_marked(&mut self, mut html: crate::MarkedHtml) -> Result<()> {
        // This work occurs even if the callback discards the buffer by
        // returning a view instead of direct output.
        if let Some(work) = &mut self.work {
            work.charge(html.copy_site_work())?;
        }
        self.reserve(html.copy_bytes(self.work.is_some()))?;
        if self.work.is_some() {
            html.strip_parents();
        }
        html.append_to(
            &mut self.text,
            self.work.is_some().then_some(&mut self.markers),
        );
        Ok(())
    }

    /// Escapes and writes a string.
    pub fn escaped(&mut self, text: &str) -> Result<()> {
        if let Some(ledger) = &mut self.markers {
            ledger.break_boundary();
        }
        self.raw(&crate::encode::e(text))
    }

    pub(super) fn finish(self) -> Result<super::Buffer> {
        if self.overflow {
            Err(Self::limit_error())
        } else {
            Ok(super::Buffer {
                text: self.text,
                markers: self.markers,
                ..super::Buffer::default()
            })
        }
    }

    fn reserve(&mut self, bytes: usize) -> Result<()> {
        let Some(remaining) = self.remaining.checked_sub(bytes) else {
            self.overflow = true;
            return Err(Self::limit_error());
        };
        self.remaining = remaining;
        Ok(())
    }

    fn limit_error() -> Error {
        LimitDiagnostic::Output.error(None)
    }
}

/// How a class component produces its HTML.
pub enum ComponentRender {
    /// A named view rendered with the component data.
    View(String),
    /// Blade source compiled and rendered with the component data.
    Template(&'static str),
    /// The output was written directly to the buffer.
    Direct,
}

/// How a prefix component produces its HTML.
#[non_exhaustive]
pub enum PrefixComponentRender {
    /// A named view rendered with the component data.
    View(String),
    /// The output was written directly to the buffer.
    Direct,
}

impl From<PrefixComponentRender> for ComponentRender {
    fn from(render: PrefixComponentRender) -> Self {
        match render {
            PrefixComponentRender::View(view) => Self::View(view),
            PrefixComponentRender::Direct => Self::Direct,
        }
    }
}

/// Implementation hooks generated by `#[component]`.
///
/// Component instances and returned view data or method results must be safe to
/// drop even after a serialization error. Projection bounds Serde traversal.
/// Any work performed by application code itself must also use bounded stack space.
#[doc(hidden)]
pub trait ClassComponent: DeserializeOwned + Shape + 'static {
    fn inject(&mut self, _services: &ComponentServices) -> Result<()> {
        Ok(())
    }
    fn enabled(&self) -> bool {
        true
    }
    fn with_attributes(&mut self, _attributes: &mut AttributeBag) -> Result<()> {
        Ok(())
    }
    fn fields<'a>(&self) -> Result<ValueMap<'a>>;
    fn methods() -> &'static [&'static str] {
        &[]
    }
    fn call<'a>(&self, name: &str, _args: &[Value<'a>]) -> Result<Value<'a>> {
        Err(fault(format!("unknown component method `{name}`")))
    }
    fn view_data<'a>(&self, _cx: &ComponentContext<'_, '_>) -> Result<ValueMap<'a>> {
        Ok(ValueMap::new())
    }
    fn render(&self, cx: &ComponentContext<'_, '_>, out: &mut Output) -> Result<ComponentRender>;
}

/// Erased class component instance used by the renderer.
#[doc(hidden)]
pub trait ComponentInstance {
    fn receiver<'a>(&self, fields: ValueMap<'a>) -> Value<'a>
    where
        Self: 'a;
    fn data<'a>(&self) -> Result<ValueMap<'a>>
    where
        Self: 'a;
    fn with_attributes(&mut self, attributes: &mut AttributeBag) -> Result<()>;
    fn view_data<'a>(&self, cx: &ComponentContext<'_, '_>) -> Result<ValueMap<'a>>
    where
        Self: 'a;
    fn render(&self, cx: &ComponentContext<'_, '_>, out: &mut Output) -> Result<ComponentRender>;
}

/// Deserializes constructor props, injects registered services and checks visibility.
#[doc(hidden)]
pub fn construct<T: ClassComponent>(
    input: ValueMap<'_>,
    services: &ComponentServices,
) -> Result<Option<Box<dyn ComponentInstance>>> {
    let mut instance: T = decode::from_value(&Value::Map(input))?;
    instance.inject(services)?;
    Ok(instance
        .enabled()
        .then(|| Box::new(Instance(Rc::new(instance))) as Box<_>))
}

struct Instance<T>(Rc<T>);

impl<T: ClassComponent> ComponentInstance for Instance<T> {
    fn receiver<'a>(&self, fields: ValueMap<'a>) -> Value<'a>
    where
        Self: 'a,
    {
        Value::object(Receiver {
            instance: Rc::clone(&self.0),
            fields,
        })
    }

    fn data<'a>(&self) -> Result<ValueMap<'a>>
    where
        Self: 'a,
    {
        let mut fields = self.0.fields()?;
        for &name in T::methods() {
            fields.insert(
                name.into(),
                Value::object(Exposed(Rc::clone(&self.0), name)),
            );
        }
        Ok(fields)
    }

    fn with_attributes(&mut self, attributes: &mut AttributeBag) -> Result<()> {
        Rc::get_mut(&mut self.0)
            .ok_or_else(|| fault("component already shared"))?
            .with_attributes(attributes)
    }

    fn view_data<'a>(&self, cx: &ComponentContext<'_, '_>) -> Result<ValueMap<'a>>
    where
        Self: 'a,
    {
        self.0.view_data(cx)
    }

    fn render(&self, cx: &ComponentContext<'_, '_>, out: &mut Output) -> Result<ComponentRender> {
        self.0.render(cx, out)
    }
}

struct Receiver<'a, T> {
    instance: Rc<T>,
    fields: ValueMap<'a>,
}

impl<T> std::fmt::Debug for Receiver<'_, T> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(std::any::type_name::<T>())
    }
}

impl<'a, T: ClassComponent> Object<'a> for Receiver<'a, T> {
    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        self.fields.get(name).cloned()
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        T::methods().contains(&name).then(|| {
            let args = args
                .into_iter()
                .map(|arg| match arg {
                    Arg::Value(value) => Ok(value),
                    Arg::Closure(_) => Err(fault("component methods require value arguments")),
                })
                .collect::<Result<Vec<_>>>()?;
            self.instance.call(name, &args)
        })
    }
}

struct Exposed<T>(Rc<T>, &'static str);

impl<T> std::fmt::Debug for Exposed<T> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.1)
    }
}

impl<'a, T: ClassComponent> Object<'a> for Exposed<T> {
    fn type_name(&self) -> &'static str {
        "component method"
    }

    fn call(&self, args: &[Value<'a>]) -> Option<Result<Value<'a>>> {
        Some(self.0.call(self.1, args))
    }
}

/// Converts a Rust return value to an engine value.
///
/// An owned result must be safe to drop even when serialization rejects it.
#[doc(hidden)]
pub fn serialize_value<'a>(value: impl Serialize) -> Result<Value<'a>> {
    decode::serialize_value(value)
}

/// Converts a Rust view model to its named fields.
#[doc(hidden)]
pub fn serialize_fields<'a>(value: impl Serialize) -> Result<ValueMap<'a>> {
    let Value::Map(fields) = serialize_value(value)? else {
        return Err(fault(
            "component view() must return a model with named fields",
        ));
    };
    Ok(fields)
}

/// Deserializes a value argument for a component or receiver method.
#[doc(hidden)]
pub fn argument<T: DeserializeOwned>(value: &Value<'_>) -> Result<T> {
    decode::from_value(value)
}

/// Accepts HTML returned directly or through a closure over render data.
#[doc(hidden)]
pub trait RenderOutput<'a, Kind> {
    fn write(self, data: &ValueMap<'a>, out: &mut Output) -> Result<()>;
}

impl<'a> RenderOutput<'a, ()> for String {
    fn write(self, _data: &ValueMap<'a>, out: &mut Output) -> Result<()> {
        out.raw(&self)
    }
}

impl<'a> RenderOutput<'a, ()> for &str {
    fn write(self, _data: &ValueMap<'a>, out: &mut Output) -> Result<()> {
        out.raw(self)
    }
}

impl<'a> RenderOutput<'a, ()> for crate::shape::Html {
    fn write(self, _data: &ValueMap<'a>, out: &mut Output) -> Result<()> {
        out.raw(self.as_str())
    }
}

impl<'a, T: RenderOutput<'a, ()>> RenderOutput<'a, ()> for Result<T> {
    fn write(self, data: &ValueMap<'a>, out: &mut Output) -> Result<()> {
        self?.write(data, out)
    }
}

impl<'a, F, T> RenderOutput<'a, (T,)> for F
where
    F: FnOnce(&ValueMap<'a>) -> T,
    T: RenderOutput<'a, ()>,
{
    fn write(self, data: &ValueMap<'a>, out: &mut Output) -> Result<()> {
        self(data).write(data, out)
    }
}

/// Writes the result of a class component's render hook.
#[doc(hidden)]
pub fn render_output<'a, Kind>(
    value: impl RenderOutput<'a, Kind>,
    data: &ValueMap<'a>,
    out: &mut Output,
) -> Result<ComponentRender> {
    value.write(data, out)?;
    Ok(ComponentRender::Direct)
}

/// Description and runtime dispatcher for a registered receiver type.
#[derive(Clone, Copy)]
pub struct MethodRegistration {
    /// Qualified receiver type.
    pub type_name: fn() -> &'static str,
    /// Names this receiver supports.
    pub names: &'static [&'static str],
    #[doc(hidden)]
    pub invoke: for<'a> fn(&MethodCache<'a>, &Value<'a>, &str, &[Value<'a>]) -> Result<Value<'a>>,
    #[doc(hidden)]
    pub wrap: for<'a> fn(Value<'a>) -> Result<Value<'a>>,
}

inventory::collect!(MethodRegistration);

/// Iterates over method registrations linked into the application.
pub fn methods() -> impl Iterator<Item = MethodRegistration> {
    inventory::iter::<MethodRegistration>.into_iter().copied()
}

/// Per-render cache for immutable, borrowed JSON receivers.
#[doc(hidden)]
#[derive(Default)]
pub struct MethodCache<'a>(
    RefCell<HashMap<(TypeId, *const serde_json::Value), CachedReceiver<'a>>>,
);

struct CachedReceiver<'a> {
    _source: &'a serde_json::Value,
    receiver: Rc<dyn Any>,
}

impl<'a> MethodCache<'a> {
    fn receiver<T: DeserializeOwned + 'static>(&self, value: &Value<'a>) -> Result<Rc<T>> {
        let Value::Json(value) = value else {
            return decode::from_value(value).map(Rc::new);
        };
        let key = (TypeId::of::<T>(), std::ptr::from_ref(*value));
        if let Some(entry) = self.0.borrow().get(&key) {
            return entry
                .receiver
                .clone()
                .downcast()
                .map_err(|_| fault("incompatible cached method receiver"));
        }
        let receiver = Rc::new(decode::from_value::<T>(&Value::Json(value))?);
        self.0.borrow_mut().insert(
            key,
            CachedReceiver {
                _source: value,
                receiver: receiver.clone(),
            },
        );
        Ok(receiver)
    }
}

/// Method dispatcher implemented by `#[oxblade::methods]` for both deserialized
/// and native or borrowed receivers.
///
/// Unlike [`MethodReceiver`], this trait requires neither `Deserialize` nor `'static`,
/// allowing borrowed structs and non-deserializable types to dispatch template method
/// calls directly against `&self`.
pub trait MethodInvoke {
    /// Exposed method names supported by this receiver type.
    const METHODS: &'static [&'static str];

    /// Invokes an exposed method by name with evaluated template arguments.
    fn invoke<'a>(&self, name: &str, args: &[Value<'a>]) -> Result<Value<'a>>;
}

/// Receiver adapter implemented by `#[methods]`.
#[doc(hidden)]
pub trait MethodReceiver: DeserializeOwned + 'static {
    const METHODS: &'static [&'static str];
    fn invoke<'a>(&self, name: &str, args: &[Value<'a>]) -> Result<Value<'a>>;
}

/// Dispatches through a native downcast when available, otherwise deserializes and caches.
#[doc(hidden)]
pub fn call_method<'a, T: MethodReceiver>(
    cache: &MethodCache<'a>,
    value: &Value<'a>,
    name: &str,
    args: &[Value<'a>],
) -> Result<Value<'a>> {
    if let Value::Object(object) = value
        && let Some(receiver) = crate::value::downcast_object::<T>(object.as_ref())
    {
        return receiver.invoke(name, args);
    }
    cache.receiver::<T>(value)?.invoke(name, args)
}

/// Dispatches a native `'static` receiver via `Object::as_any`, without JSON deserialization.
#[doc(hidden)]
pub fn call_native_method<'a, T: MethodInvoke + 'static>(
    _cache: &MethodCache<'a>,
    value: &Value<'a>,
    name: &str,
    args: &[Value<'a>],
) -> Result<Value<'a>> {
    if let Value::Object(object) = value
        && let Some(receiver) = crate::value::downcast_object::<T>(object.as_ref())
    {
        return receiver.invoke(name, args);
    }
    Err(fault(format!(
        "receiver `{}` uses native method dispatch and must be passed as a native or borrowed receiver",
        std::any::type_name::<T>()
    )))
}

/// Fallback dispatcher for borrowed native receivers when invoked on raw JSON data.
#[doc(hidden)]
pub fn call_borrowed_native_method<'a>(
    _cache: &MethodCache<'a>,
    value: &Value<'a>,
    name: &str,
    _args: &[Value<'a>],
) -> Result<Value<'a>> {
    Err(fault(format!(
        "method `{name}` on {} requires a native or borrowed receiver",
        value.type_name()
    )))
}

/// Leaves values untouched for native-only method registrations during shape annotation.
#[doc(hidden)]
pub fn wrap_native_receiver<'a>(value: Value<'a>) -> Result<Value<'a>> {
    Ok(value)
}

/// Wraps a borrowed Rust receiver for direct, zero-deserialization method dispatch while
/// lazily projecting fields, display text, iteration, and JSON through `Serialize` on demand.
pub fn borrowed_receiver<'a, T: MethodInvoke + Serialize + ?Sized>(receiver: &'a T) -> Value<'a> {
    Value::object(BorrowedReceiver {
        receiver,
        projected: OnceCell::new(),
    })
}

/// Wraps an owned Rust receiver for direct, zero-deserialization method dispatch while
/// lazily projecting fields, display text, iteration, and JSON through `Serialize` on demand.
pub fn owned_receiver<'a, T: MethodInvoke + Serialize + 'a>(receiver: T) -> Value<'a> {
    Value::object(OwnedReceiver {
        receiver,
        projected: OnceCell::new(),
    })
}

/// Wraps a borrowed Rust receiver for direct method dispatch without requiring `Serialize`
/// or `Deserialize`.
pub fn borrowed_methods<'a, T: MethodInvoke + ?Sized>(receiver: &'a T) -> Value<'a> {
    Value::object(BorrowedMethods { receiver })
}

/// Wraps an owned Rust receiver for direct method dispatch without requiring `Serialize`
/// or `Deserialize`.
pub fn owned_methods<'a, T: MethodInvoke + 'a>(receiver: T) -> Value<'a> {
    Value::object(OwnedMethods { receiver })
}

/// Autoref helper for converting exposed method return values: wraps returned `MethodInvoke`
/// receivers directly (for unambiguous, zero-deserialization chaining) and serializes other
/// `Serialize` values.
#[doc(hidden)]
pub struct ReturnProbe<T>(pub std::cell::Cell<Option<T>>);

#[doc(hidden)]
pub trait ReturnOwnedReceiver {
    fn convert_method_return<'a>(&self) -> Result<Value<'a>>;
}

impl<T: MethodInvoke + Serialize + 'static> ReturnOwnedReceiver for &&ReturnProbe<T> {
    fn convert_method_return<'a>(&self) -> Result<Value<'a>> {
        let value = self
            .0
            .take()
            .ok_or_else(|| fault("method return value already consumed"))?;
        Ok(owned_receiver(value))
    }
}

#[doc(hidden)]
pub trait ReturnOwnedMethods {
    fn convert_method_return<'a>(&self) -> Result<Value<'a>>;
}

impl<T: MethodInvoke + 'static> ReturnOwnedMethods for &ReturnProbe<T> {
    fn convert_method_return<'a>(&self) -> Result<Value<'a>> {
        let value = self
            .0
            .take()
            .ok_or_else(|| fault("method return value already consumed"))?;
        Ok(owned_methods(value))
    }
}

#[doc(hidden)]
pub trait ReturnSerializeValue {
    fn convert_method_return<'a>(&self) -> Result<Value<'a>>;
}

impl<T: Serialize> ReturnSerializeValue for ReturnProbe<T> {
    fn convert_method_return<'a>(&self) -> Result<Value<'a>> {
        let value = self
            .0
            .take()
            .ok_or_else(|| fault("method return value already consumed"))?;
        serialize_value(value)
    }
}

/// Associates an engine value with a known receiver type.
#[doc(hidden)]
pub fn wrap_method_receiver<'a, T: MethodReceiver>(value: Value<'a>) -> Result<Value<'a>> {
    Ok(Value::object(Typed::<T> {
        value,
        receiver: OnceCell::new(),
    }))
}

fn value_args<'a>(args: Vec<Arg<'a, '_>>) -> Result<Vec<Value<'a>>> {
    args.into_iter()
        .map(|arg| match arg {
            Arg::Value(value) => Ok(value),
            Arg::Closure(_) => Err(fault("registered methods require value arguments")),
        })
        .collect()
}

fn finalize_method_result<'a>(
    mut value: Value<'a>,
    limits: crate::library::CallLimits<'_>,
) -> Result<Value<'a>> {
    let bag_limits = super::BagLimits::from_call_limits(limits);
    if let Err(error) = super::bind_attribute_bags_checked(&mut value, &bag_limits) {
        value.discard_deep_owned();
        return Err(error);
    }
    Ok(value)
}

pub(crate) fn invoke_receiver_with_limits<'a, T: MethodInvoke + ?Sized>(
    receiver: &T,
    name: &str,
    args: Vec<Arg<'a, '_>>,
    limits: crate::library::CallLimits<'_>,
) -> Option<Result<Value<'a>>> {
    if !T::METHODS.contains(&name) {
        return None;
    }
    Some((|| {
        let args = value_args(args)?;
        let value = receiver.invoke(name, &args)?;
        finalize_method_result(value, limits)
    })())
}

struct ProjectedReceiver<'a> {
    json: serde_json::Value,
    value: Value<'a>,
}

impl<'a> ProjectedReceiver<'a> {
    fn build<T: Serialize + ?Sized>(receiver: &T) -> Result<Self> {
        let (json, value) = decode::serialize_tree(receiver)?;
        Ok(Self { json, value })
    }
}

struct BorrowedReceiver<'a, T: ?Sized> {
    receiver: &'a T,
    projected: OnceCell<Result<ProjectedReceiver<'a>>>,
}

impl<T: ?Sized> std::fmt::Debug for BorrowedReceiver<'_, T> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(std::any::type_name::<T>())
    }
}

impl<'a, T: Serialize + ?Sized> BorrowedReceiver<'a, T> {
    fn projected(&self) -> Result<&ProjectedReceiver<'a>> {
        self.projected
            .get_or_init(|| ProjectedReceiver::build(self.receiver))
            .as_ref()
            .map_err(Clone::clone)
    }
}

impl<'a, T: MethodInvoke + Serialize + ?Sized> Object<'a> for BorrowedReceiver<'a, T> {
    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }
    fn field(&self, name: &str) -> Option<Value<'a>> {
        match self.projected() {
            Ok(projected) => projected.value.field(name),
            Err(error) => Some(Value::rejected_value(error)),
        }
    }
    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        invoke_receiver_with_limits(
            self.receiver,
            name,
            args,
            crate::library::CallLimits::default(),
        )
    }
    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        invoke_receiver_with_limits(self.receiver, name, args, limits)
    }
    fn display(&self) -> Result<String> {
        self.projected()?.value.display()
    }
    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        self.projected()?.value.entries(limit)
    }
    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        match self.projected() {
            Ok(projected) => crate::encode::JsonValue::json_kind(&projected.json),
            Err(_) => crate::encode::JsonKind::Null,
        }
    }
    fn json_error(&self) -> Option<crate::error::Error> {
        self.projected().err()
    }
}

struct OwnedReceiver<'a, T> {
    receiver: T,
    projected: OnceCell<Result<ProjectedReceiver<'a>>>,
}

impl<T> std::fmt::Debug for OwnedReceiver<'_, T> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(std::any::type_name::<T>())
    }
}

impl<'a, T: Serialize> OwnedReceiver<'a, T> {
    fn projected(&self) -> Result<&ProjectedReceiver<'a>> {
        self.projected
            .get_or_init(|| ProjectedReceiver::build(&self.receiver))
            .as_ref()
            .map_err(Clone::clone)
    }
}

impl<'a, T: MethodInvoke + Serialize + 'a> Object<'a> for OwnedReceiver<'a, T> {
    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }
    fn field(&self, name: &str) -> Option<Value<'a>> {
        match self.projected() {
            Ok(projected) => projected.value.field(name),
            Err(error) => Some(Value::rejected_value(error)),
        }
    }
    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        invoke_receiver_with_limits(
            &self.receiver,
            name,
            args,
            crate::library::CallLimits::default(),
        )
    }
    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        invoke_receiver_with_limits(&self.receiver, name, args, limits)
    }
    fn display(&self) -> Result<String> {
        self.projected()?.value.display()
    }
    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        self.projected()?.value.entries(limit)
    }
    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        match self.projected() {
            Ok(projected) => crate::encode::JsonValue::json_kind(&projected.json),
            Err(_) => crate::encode::JsonKind::Null,
        }
    }
    fn json_error(&self) -> Option<crate::error::Error> {
        self.projected().err()
    }
}

struct BorrowedMethods<'a, T: ?Sized> {
    receiver: &'a T,
}

impl<T: ?Sized> std::fmt::Debug for BorrowedMethods<'_, T> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(std::any::type_name::<T>())
    }
}

impl<'a, T: MethodInvoke + ?Sized> Object<'a> for BorrowedMethods<'a, T> {
    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }
    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        invoke_receiver_with_limits(
            self.receiver,
            name,
            args,
            crate::library::CallLimits::default(),
        )
    }
    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        invoke_receiver_with_limits(self.receiver, name, args, limits)
    }
}

struct OwnedMethods<T> {
    receiver: T,
}

impl<T> std::fmt::Debug for OwnedMethods<T> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(std::any::type_name::<T>())
    }
}

impl<'a, T: MethodInvoke + 'a> Object<'a> for OwnedMethods<T> {
    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }
    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        invoke_receiver_with_limits(
            &self.receiver,
            name,
            args,
            crate::library::CallLimits::default(),
        )
    }
    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        invoke_receiver_with_limits(&self.receiver, name, args, limits)
    }
}

struct Typed<'a, T> {
    value: Value<'a>,
    receiver: OnceCell<Result<T>>,
}

impl<T> std::fmt::Debug for Typed<'_, T> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.fmt(out)
    }
}

impl<'a, T: MethodReceiver> Object<'a> for Typed<'a, T> {
    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }
    fn field(&self, name: &str) -> Option<Value<'a>> {
        self.value.field(name)
    }
    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        self.method_with_limits(name, args, crate::library::CallLimits::default())
    }
    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        if !T::METHODS.contains(&name) {
            return None;
        }
        Some((|| {
            let args = value_args(args)?;
            let receiver = self
                .receiver
                .get_or_init(|| decode::from_value(&self.value));
            let value = receiver
                .as_ref()
                .map_err(Clone::clone)?
                .invoke(name, &args)?;
            finalize_method_result(value, limits)
        })())
    }
    fn display(&self) -> Result<String> {
        self.value.display()
    }
    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        self.value.entries(limit)
    }
    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        crate::encode::JsonValue::json_kind(&self.value)
    }
    fn json_error(&self) -> Option<crate::error::Error> {
        if let Value::Object(object) = &self.value {
            return object.json_error();
        }
        None
    }
    fn native_seq_len(&self) -> Option<usize> {
        if let Value::Object(object) = &self.value {
            return object.native_seq_len();
        }
        None
    }
    fn native_seq_get(&self, index: usize) -> Option<Value<'a>> {
        if let Value::Object(object) = &self.value {
            return object.native_seq_get(index);
        }
        None
    }
    fn native_seq_field(&self, index: usize, field: &str) -> Option<Value<'a>> {
        if let Value::Object(object) = &self.value {
            return object.native_seq_field(index, field);
        }
        None
    }
    fn native_seq_item_len(&self, index: usize) -> Option<usize> {
        if let Value::Object(object) = &self.value {
            return object.native_seq_item_len(index);
        }
        None
    }
    fn is_native_map(&self) -> bool {
        matches!(&self.value, Value::Object(object) if object.is_native_map())
    }
    fn native_map_len(&self) -> Option<usize> {
        if let Value::Object(object) = &self.value {
            return object.native_map_len();
        }
        None
    }
    fn native_map_endpoint(&self, last: bool) -> Option<Value<'a>> {
        if let Value::Object(object) = &self.value {
            return object.native_map_endpoint(last);
        }
        None
    }
    fn native_field_names(&self) -> Option<Vec<std::borrow::Cow<'_, str>>> {
        if let Value::Object(object) = &self.value {
            return object.native_field_names();
        }
        None
    }
    fn native_json_entries(
        &self,
        max_entries: usize,
        max_output: usize,
    ) -> Option<std::result::Result<crate::value::NativeJsonEntries<'a>, crate::encode::EncodeError>>
    {
        if let Value::Object(object) = &self.value {
            return object.native_json_entries(max_entries, max_output);
        }
        None
    }
}

impl<'a> super::Markup<'a> {
    pub(super) fn take_props(&mut self, class: &RegisteredComponent) -> ValueMap<'a> {
        let mut output = ValueMap::new();
        self.take_shape_props(&mut output, &class.schema.shape, &class.schema.types, 0);
        output
    }

    fn take_shape_props(
        &mut self,
        output: &mut ValueMap<'a>,
        shape: &TypeDesc,
        registry: &TypeRegistry,
        depth: usize,
    ) {
        if depth >= 64 {
            return;
        }
        match shape {
            TypeDesc::Ref(name) => {
                if let Some(ty) = registry.get(name, Direction::Deserialize) {
                    self.take_shape_props(output, &ty.ty, registry, depth + 1);
                }
            }
            TypeDesc::Struct(fields) => {
                for field in fields {
                    if field.flatten {
                        self.take_shape_props(output, &field.ty, registry, depth + 1);
                        continue;
                    }
                    let matched = self.supplied.keys().find(|supplied| {
                        std::iter::once(field.name)
                            .chain(field.aliases.iter().copied())
                            .any(|candidate| snake_case(candidate) == snake_case(supplied))
                    });
                    if let Some(name) = matched.cloned() {
                        self.bag.offset_unset(&name);
                        if let Some(value) = self.supplied.get(&name) {
                            let value = if self.literals.contains(&name) {
                                decode::coerce_shape(value.clone(), &field.ty)
                            } else {
                                value.clone()
                            };
                            output.insert(field.name.into(), value);
                        }
                    }
                }
            }
            TypeDesc::Option(ty) | TypeDesc::Display { ty, .. } => {
                self.take_shape_props(output, ty, registry, depth + 1);
            }
            _ => {}
        }
    }
}

pub(crate) fn annotate_methods<'a>(
    data: &mut ValueMap<'a>,
    shape: &TypeDesc,
    types: &TypeRegistry,
    registrations: &[MethodRegistration],
) -> Result<()> {
    let dispatch = MethodShapes {
        types,
        registrations,
    };
    dispatch.fields(data, shape, 0)
}

struct MethodShapes<'a> {
    types: &'a TypeRegistry,
    registrations: &'a [MethodRegistration],
}

impl MethodShapes<'_> {
    fn fields(&self, data: &mut ValueMap<'_>, shape: &TypeDesc, depth: usize) -> Result<()> {
        if depth >= 64 {
            return Ok(());
        }
        match shape {
            TypeDesc::Ref(name) => {
                if let Some(ty) = self.types.get(name, Direction::Serialize) {
                    self.fields(data, &ty.ty, depth + 1)?;
                }
            }
            TypeDesc::Struct(fields) => {
                for field in fields {
                    if field.flatten {
                        self.fields(data, &field.ty, depth + 1)?;
                    } else if let Some(value) = data.get_mut(field.name) {
                        *value = self.value(
                            std::mem::replace(value, Value::Null),
                            &field.ty,
                            depth + 1,
                        )?;
                    }
                }
            }
            TypeDesc::Display { ty, .. } | TypeDesc::Option(ty) => {
                self.fields(data, ty, depth + 1)?
            }
            _ => {}
        }
        Ok(())
    }

    fn value<'v>(&self, value: Value<'v>, ty: &TypeDesc, depth: usize) -> Result<Value<'v>> {
        if depth >= 64 || value.is_null() || matches!(value, Value::Object(_)) {
            return Ok(value);
        }
        Ok(match ty {
            TypeDesc::Ref(name) => {
                if let Some(method) = self
                    .registrations
                    .iter()
                    .find(|method| (method.type_name)() == *name)
                {
                    return (method.wrap)(value);
                }
                if let Some(ty) = self.types.get(name, Direction::Serialize) {
                    return self.value(value, &ty.ty, depth + 1);
                }
                value
            }
            TypeDesc::Option(ty) | TypeDesc::Display { ty, .. } => {
                self.value(value, ty, depth + 1)?
            }
            TypeDesc::List { element, .. } => match value {
                Value::List(items) => Value::List(
                    items
                        .into_iter()
                        .map(|value| self.value(value, element, depth + 1))
                        .collect::<Result<_>>()?,
                ),
                Value::Json(serde_json::Value::Array(items)) => Value::List(
                    items
                        .iter()
                        .map(|value| self.value(Value::Json(value), element, depth + 1))
                        .collect::<Result<_>>()?,
                ),
                value => value,
            },
            TypeDesc::Tuple(types) => match value {
                Value::List(items) => Value::List(
                    items
                        .into_iter()
                        .enumerate()
                        .map(|(index, value)| match types.get(index) {
                            Some(ty) => self.value(value, &ty.ty, depth + 1),
                            None => Ok(value),
                        })
                        .collect::<Result<_>>()?,
                ),
                value => value,
            },
            TypeDesc::Struct(_) => match value {
                Value::Map(mut fields) => {
                    self.fields(&mut fields, ty, depth + 1)?;
                    Value::Map(fields)
                }
                Value::Json(serde_json::Value::Object(fields)) => {
                    let mut fields = fields
                        .iter()
                        .map(|(name, value)| (name.clone(), Value::Json(value)))
                        .collect();
                    self.fields(&mut fields, ty, depth + 1)?;
                    Value::Map(fields)
                }
                value => value,
            },
            TypeDesc::Map { value: ty, .. } => match value {
                Value::Map(fields) => Value::Map(
                    fields
                        .into_iter()
                        .map(|(name, value)| Ok((name, self.value(value, ty, depth + 1)?)))
                        .collect::<Result<_>>()?,
                ),
                value => value,
            },
            _ => value,
        })
    }
}
