//! Executes view programs with per-render state and optional request-owned captures.

pub mod components;
mod debug;
mod directives;
pub(crate) mod errors;
mod extension_views;
mod read_only;
mod regions;
mod sections;
pub(crate) mod stacks;
mod structural;

use std::{
    cell::{Cell, OnceCell},
    collections::HashMap,
    fmt::Write as _,
    rc::Rc,
    sync::Arc,
};

use indexmap::IndexMap;

use crate::{
    ast::{BlockKind, EchoKind, LoopKind, Node, NodeKind, SectionEnd},
    compile::{
        Program, RowOp,
        structural::{MarkerKind, Placement},
    },
    engine::{Environment, RequestContext},
    error::{Error, ErrorKind, Frame, LimitDiagnostic, Result},
    eval::{Evaluator, at, equal},
    extend::DirectiveSource,
    library::{boolean, fault, php_space},
    loader::{Loader, Source},
    span::{FileId, SourceMap, Span},
    value::{Value, ValueMap},
};

enum EchoPart<'a> {
    Text(&'a str),
    Number(std::fmt::Arguments<'a>),
}

fn echo_value(
    kind: EchoKind,
    value: &Value<'_>,
    plain_text: bool,
    double_encode: bool,
    mut emit: impl FnMut(EchoPart<'_>) -> Result<()>,
) -> Result<()> {
    let trusted = value.is_trusted_html();
    if kind == EchoKind::Raw && !trusted && !value.is_null() {
        return Err(fault("raw echo requires trusted HTML"));
    }
    match value {
        Value::Null | Value::Json(serde_json::Value::Null) => Ok(()),
        Value::Bool(value) | Value::Json(serde_json::Value::Bool(value)) => {
            emit(EchoPart::Text(if *value { "true" } else { "false" }))
        }
        Value::Int(value) => emit(EchoPart::Number(format_args!("{value}"))),
        Value::Float(value) => emit(EchoPart::Number(format_args!("{value}"))),
        Value::Json(serde_json::Value::Number(number)) => {
            if let Some(value) = number.as_i64() {
                emit(EchoPart::Number(format_args!("{value}")))
            } else {
                let value = number.as_f64().unwrap_or(f64::INFINITY);
                emit(EchoPart::Number(format_args!("{value}")))
            }
        }
        _ => {
            let escape = (!trusted && !value.is_null() && !plain_text)
                .then_some(kind == EchoKind::Legacy || double_encode);
            value.write_text(escape, |part| emit(EchoPart::Text(part)))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Normal,
    CompleteRegion,
    Break(usize),
    Continue(usize),
}

impl Flow {
    fn leave_loop(self) -> Option<Self> {
        match self {
            Self::Normal | Self::Continue(1) => None,
            Self::CompleteRegion => Some(self),
            Self::Break(1) => Some(Self::Normal),
            Self::Break(depth) => Some(Self::Break(depth.saturating_sub(1))),
            Self::Continue(depth) => Some(Self::Continue(depth.saturating_sub(1))),
        }
    }
}

/// A sealed, single-use output plan for a terminal HTML response.
///
/// The plan exposes no template-visible HTML. Only the renderer can construct
/// it, and only finalization turns its deferred sites into comments.
///
/// ```compile_fail
/// use oxblade::engine::PreparedResponse;
/// let _ = PreparedResponse { text: String::new(), sites: Vec::new() };
/// ```
#[must_use]
pub struct PreparedResponse {
    text: String,
    sites: Vec<(usize, Arc<str>)>,
}

impl PreparedResponse {
    pub(crate) fn into_clean_text(self) -> String {
        debug_assert!(
            self.sites.is_empty(),
            "value renders do not record response sites"
        );
        self.text
    }
}

/// A finalized HTTP body, which can contain structural markers.
///
/// Send these bytes as an HTTP body. Never write them into template output.
///
/// ```compile_fail
/// use oxblade::engine::FinalizedResponse;
/// fn as_text(body: FinalizedResponse) -> String { body.to_string() }
/// ```
///
/// ```compile_fail
/// use oxblade::engine::FinalizedResponse;
/// fn as_text(body: &FinalizedResponse) -> &str { body.as_ref() }
/// ```
///
/// ```compile_fail
/// use oxblade::engine::FinalizedResponse;
/// fn as_text(body: &FinalizedResponse) -> &str { body }
/// ```
#[doc(hidden)]
#[must_use]
pub struct FinalizedResponse(Vec<u8>);

impl FinalizedResponse {
    /// Consumes the finalized body for HTTP transport, never for a template.
    pub fn into_response_bytes(self) -> Vec<u8> {
        self.0
    }
}

/// Writes the recorded marker sites for the adapter's terminal HTTP response.
///
/// The compiler has already handled newly consumed line endings and the
/// renderer has already charged the marker bytes to the response budget.
#[doc(hidden)]
pub fn __adapter_finalize_response(response: PreparedResponse) -> FinalizedResponse {
    if response.sites.is_empty() {
        return FinalizedResponse(response.text.into_bytes());
    }
    let marker_bytes: usize = response.sites.iter().map(|(_, text)| text.len()).sum();
    let mut rendered = Vec::with_capacity(response.text.len() + marker_bytes);
    let mut from = 0;
    for (at, marker) in response.sites {
        rendered.extend_from_slice(&response.text.as_bytes()[from..at]);
        rendered.extend_from_slice(marker.as_bytes());
        from = at;
    }
    rendered.extend_from_slice(&response.text.as_bytes()[from..]);
    FinalizedResponse(rendered)
}

#[derive(Default, Clone)]
struct Buffer {
    text: String,
    parents: Vec<usize>,
    // Allocated only when the buffer receives a marker or a strip edit.
    markers: Option<Box<MarkerLedger>>,
    // Only the active region body writes directly to this buffer. Captures and
    // separately rendered views always start with this flag unset.
    region_output: bool,
}

#[derive(Default, Clone)]
struct MarkerLedger {
    sites: Vec<(usize, Arc<str>)>,
    // Output edits that undo instrumentation for the conformance comparison.
    #[cfg(any(test, feature = "conformance-markers"))]
    strip_edits: Vec<StripEdit>,
}

#[cfg(any(test, feature = "conformance-markers"))]
#[derive(Clone)]
struct StripEdit {
    range: std::ops::Range<usize>,
    restore: Option<char>,
}

impl MarkerLedger {
    fn rebase_trim(&mut self, start: usize) {
        for (at, _) in &mut self.sites {
            *at -= start;
        }
        #[cfg(any(test, feature = "conformance-markers"))]
        for edit in &mut self.strip_edits {
            edit.range =
                edit.range.start.saturating_sub(start)..edit.range.end.saturating_sub(start);
        }
    }

    #[cfg(any(test, feature = "conformance-markers"))]
    fn record_stock_trim(&mut self, output: &str) {
        if self.strip_edits.is_empty() {
            return;
        }
        // Native ltrim stops at the first emitted comment. Stock ltrim passes
        // through marker writes and any newline they consumed. All restores
        // are PHP whitespace, so the leading edits and trim can be coalesced.
        let mut cursor = 0;
        let mut consumed = 0;
        for edit in &self.strip_edits {
            let text = &output[cursor..edit.range.start];
            let trim = text.len() - text.trim_start_matches(php_space).len();
            cursor += trim;
            if trim < text.len() {
                break;
            }
            cursor = edit.range.end;
            consumed += 1;
        }
        if consumed == self.strip_edits.len() {
            cursor = output.len() - output[cursor..].trim_start_matches(php_space).len();
        }
        if cursor != 0 || consumed != 0 {
            self.strip_edits.splice(
                ..consumed,
                [StripEdit {
                    range: 0..cursor,
                    restore: None,
                }],
            );
        }
    }

    #[cfg(any(test, feature = "conformance-markers"))]
    fn restore_stock_text(&self, text: &str) -> String {
        let mut clean = String::new();
        let mut cursor = 0;
        for edit in &self.strip_edits {
            clean.push_str(&text[cursor..edit.range.start]);
            clean.extend(edit.restore);
            cursor = edit.range.end;
        }
        clean.push_str(&text[cursor..]);
        clean
    }
}

impl Buffer {
    fn marker_ledger(&mut self) -> &mut MarkerLedger {
        self.markers.get_or_insert_with(Box::default)
    }

    fn marker_bytes(&self) -> usize {
        self.markers.as_deref().map_or(0, |ledger| {
            ledger.sites.iter().map(|(_, marker)| marker.len()).sum()
        })
    }

    fn trim_view(&mut self) {
        let mut start = self.text.len() - self.text.trim_start_matches(php_space).len();
        if let Some(ledger) = &mut self.markers {
            #[cfg(any(test, feature = "conformance-markers"))]
            ledger.record_stock_trim(&self.text);
            if let Some((at, _)) = ledger.sites.first() {
                start = start.min(*at);
            }
            ledger.rebase_trim(start);
        }
        if start == 0 {
            return;
        }
        self.text.drain(..start);
        for position in &mut self.parents {
            *position = position.saturating_sub(start);
        }
    }

    fn finish(self) -> String {
        debug_assert!(
            self.markers.is_none(),
            "captures do not record response sites"
        );
        self.text
    }

    fn prepare(self, _request: &RequestContext<'_>) -> PreparedResponse {
        #[cfg(any(test, feature = "conformance-markers"))]
        if let Some(ledger) = self.markers.as_deref()
            && !ledger.strip_edits.is_empty()
            && _request
                .extension::<crate::extend::StructuralRender>()
                .is_some_and(|flags| flags.strip_for_conformance)
        {
            return PreparedResponse {
                text: ledger.restore_stock_text(&self.text),
                sites: Vec::new(),
            };
        }
        PreparedResponse {
            text: self.text,
            sites: self.markers.map_or_else(Vec::new, |ledger| ledger.sites),
        }
    }

    fn append_ledger(&mut self, mut other: Box<MarkerLedger>, offset: usize) {
        for (at, _) in &mut other.sites {
            *at += offset;
        }
        #[cfg(any(test, feature = "conformance-markers"))]
        for edit in &mut other.strip_edits {
            edit.range = edit.range.start + offset..edit.range.end + offset;
        }
        if let Some(ledger) = &mut self.markers {
            ledger.sites.append(&mut other.sites);
            #[cfg(any(test, feature = "conformance-markers"))]
            ledger.strip_edits.append(&mut other.strip_edits);
        } else {
            self.markers = Some(other);
        }
    }

    fn append(&mut self, other: Self) {
        let offset = self.text.len();
        self.text.push_str(&other.text);
        self.parents
            .extend(other.parents.into_iter().map(|pos| pos + offset));
        if let Some(ledger) = other.markers {
            self.append_ledger(ledger, offset);
        }
    }

    fn append_reusing(&mut self, mut other: Self, buffers: &mut Vec<Self>) {
        let offset = self.text.len();
        self.text.push_str(&other.text);
        self.parents
            .extend(other.parents.drain(..).map(|pos| pos + offset));
        if let Some(ledger) = other.markers.take() {
            self.append_ledger(ledger, offset);
        }
        other.text.clear();
        // Keep only small reusable buffers. Large captures are charged but should not
        // pin their peak capacity for the rest of the render.
        if other.text.capacity() <= 4_096 {
            buffers.push(other);
        }
    }
}

#[derive(Default)]
struct ViewState<'a, 'p> {
    layouts: Vec<Layout<'p>>,
    program: Option<&'p Program>,
    rows: Option<&'p HashMap<Span, crate::compile::RowProgram>>,
    directive_source: Option<&'p DirectiveSource<'p>>,
    props: Option<components::Markup<'a>>,
}

struct Layout<'p> {
    name: &'p crate::ast::Expr,
    data: Option<&'p crate::ast::Expr>,
    first: bool,
    span: Span,
}

use sections::SectionStore;
use stacks::{OnceSite, StackContext, StackStore};

pub(crate) struct Renderer<'e, 'a, L> {
    pub(crate) mint_bound_region_selections: bool,
    env: &'e Environment<L>,
    request: &'e RequestContext<'a>,
    effective_request: OnceCell<Rc<RequestContext<'a>>>,
    _work_scope: crate::engine::WorkScope,
    implicit_budget: bool,
    marker_config: Option<&'e crate::extend::MarkerConfig>,
    structural_response: bool,
    structural_render: Option<&'e crate::extend::StructuralRender>,
    constrained_budget: bool,
    sources: SourceMap,
    plain_sources: Vec<Source>,
    programs: HashMap<Source, Arc<Program>>,
    included: HashMap<String, Rc<Source>>,
    component_targets: HashMap<String, components::Target>,
    frames: Vec<Frame>,
    sections: SectionStore<'e>,
    stacks: StackStore,
    stack_sources: HashMap<FileId, [u8; 32]>,
    fragments: IndexMap<String, String>,
    slots: Vec<ValueMap<'a>>,
    component_data: Vec<components::Incoming<'a>>,
    translation_replacements: Option<Value<'a>>,
    region_state: Option<crate::region::RegionState>,
    region_completion: Option<Rc<Cell<bool>>>,
    completion_rejection: Option<Rc<crate::error::CompletionRejection>>,
    projected_values: Vec<Value<'a>>,
    pub(crate) budget: crate::engine::RenderBudget,
    buffers: Vec<Buffer>,
    nesting: usize,
}

impl<'e, 'a, L: Loader> Renderer<'e, 'a, L> {
    pub(crate) fn new(env: &'e Environment<L>, request: &'e RequestContext<'a>) -> Self {
        let implicit_budget = request.budget.is_none();
        let (budget, constrained_budget) =
            env.prepare_budget(request.budget.as_ref(), env.options.limits);
        let work_scope = budget.enter_work_scope();
        let render_state = request.render_state();
        Self {
            env,
            request,
            mint_bound_region_selections: true,
            effective_request: OnceCell::new(),
            _work_scope: work_scope,
            implicit_budget,
            marker_config: None,
            structural_render: None,
            structural_response: false,
            constrained_budget,
            sources: SourceMap::new(),
            plain_sources: Vec::new(),
            programs: HashMap::new(),
            included: HashMap::new(),
            component_targets: HashMap::new(),
            frames: Vec::new(),
            sections: SectionStore::new(
                render_state.and_then(|state| state.sections(env.plain_text)),
            ),
            stacks: StackStore::new(render_state, env.plain_text),
            stack_sources: HashMap::new(),
            fragments: IndexMap::new(),
            slots: Vec::new(),
            component_data: Vec::new(),
            translation_replacements: None,
            region_state: None,
            region_completion: None,
            completion_rejection: env.directives.has_regions().then(Rc::default),
            projected_values: Vec::new(),
            budget,
            buffers: Vec::new(),
            nesting: 0,
        }
    }

    fn callback_request_owner(
        &self,
        inherit_local: bool,
    ) -> Result<Option<&Rc<RequestContext<'a>>>> {
        let attach_budget = if self.implicit_budget {
            inherit_local
        } else {
            self.constrained_budget
        };
        if !attach_budget {
            return Ok(None);
        }
        let cache = &self.effective_request;
        if let Some(request) = cache.get() {
            return Ok(Some(request));
        }
        self.request.charge_copy(&self.budget)?;
        Ok(Some(cache.get_or_init(|| {
            let mut request = self.request.clone();
            if attach_budget {
                request.budget = Some(self.budget.clone());
            }
            Rc::new(request)
        })))
    }

    fn callback_request(&self, inherit_local: bool) -> Result<&RequestContext<'a>> {
        Ok(self
            .callback_request_owner(inherit_local)?
            .map_or(self.request, Rc::as_ref))
    }

    pub(crate) fn response_mode(mut self) -> Result<Self> {
        self.structural_response =
            !self.env.plain_text && self.env.directives.compile_config.keys().is_some();
        self.structural_render = self
            .structural_response
            .then(|| self.request.extension::<crate::extend::StructuralRender>())
            .flatten()
            .filter(|flags| flags.frames);
        if self
            .structural_render
            .as_ref()
            .is_some_and(|flags| flags.state.is_none())
        {
            return Err(structural::missing_state());
        }
        self.marker_config = self.env.directives.compile_config.markers().filter(|_| {
            !self.env.plain_text
                && self
                    .request
                    .extension::<crate::extend::StructuralRender>()
                    .is_some_and(|flags| flags.writes_markers())
        });
        Ok(self)
    }

    pub(crate) fn render(
        self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        fragment: Option<&str>,
    ) -> Result<String> {
        self.render_prepared(name, layers, fragment)
            .map(PreparedResponse::into_clean_text)
    }

    pub(crate) fn render_prepared(
        mut self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        fragment: Option<&str>,
    ) -> Result<PreparedResponse> {
        let source = self.env.loader.load_entry(name)?;
        if self.implicit_budget
            && !self.env.has_source_transforms()
            && self.env.extensions.creators.is_empty()
            && self.env.extensions.composers.is_empty()
            && self.env.options.limits.depth > 0
        {
            let program = match self.env.cached_program(&source, FileId(0)) {
                Ok(program) => program,
                Err(mut error) => {
                    if error.chain.is_empty() {
                        error.chain.push(Frame {
                            name: source.name.clone(),
                            span: None,
                        });
                    }
                    self.plain_sources.push(source);
                    return Err(self.diagnostic(error));
                }
            };
            if let [
                Node {
                    kind: NodeKind::Text(text),
                    ..
                },
            ] = program.template.nodes.as_slice()
                && !self.structural_effects(Some(&program))
                && text.len() <= self.budget.remaining_output()
            {
                return Ok(PreparedResponse {
                    text: text.trim_start_matches(php_space).to_owned(),
                    sites: Vec::new(),
                });
            }
            if !self.structural_effects(Some(&program))
                && (program.read_only || program.read_only_layout.is_some())
            {
                return self.render_read_only(source, program, layers);
            }
            self.programs.insert(source.clone(), program);
            self.plain_sources.push(source.clone());
        }
        let evaluator = self
            .env
            .evaluator(layers, self.request, self.budget.clone());
        self.prepare_source(name, source, evaluator, fragment)
    }

    fn view(
        &mut self,
        source: &Source,
        eval: &mut Evaluator<'a>,
        call: Option<Span>,
        props: Option<components::Markup<'a>>,
    ) -> Result<Buffer> {
        self.named_view_at(&source.name, None, source, eval, call, props)
    }

    fn named_view(
        &mut self,
        name: &str,
        source: &Source,
        eval: &mut Evaluator<'a>,
        call: Option<Span>,
        props: Option<components::Markup<'a>>,
    ) -> Result<Buffer> {
        self.named_view_at(name, Some(name), source, eval, call, props)
    }

    fn named_view_at(
        &mut self,
        name: &str,
        loader_key: Option<&str>,
        source: &Source,
        eval: &mut Evaluator<'a>,
        call: Option<Span>,
        props: Option<components::Markup<'a>>,
    ) -> Result<Buffer> {
        self.frames.push(Frame {
            name: source.name.clone(),
            span: call,
        });
        let result = (|| {
            // The legacy read-only path also checks frame depth. With regions,
            // standalone source frames are diagnostic-only, so use the shared budget.
            if !self.env.directives.has_regions()
                && self.frames.len() > self.budget.limits().depth.min(128)
            {
                return Err(LimitDiagnostic::ViewDepth.error(call));
            }
            let _depth = self.budget.enter_view(call)?;
            self.apply_view_events(name, eval)?;
            self.run_view(source, loader_key, eval, props)
        })();
        let result = result.map_err(|mut error| {
            if error.chain.is_empty() {
                error.chain.clone_from(&self.frames);
            }
            error
        });
        self.frames.pop();
        result
    }

    fn run_view(
        &mut self,
        source: &Source,
        loader_key: Option<&str>,
        eval: &mut Evaluator<'a>,
        props: Option<components::Markup<'a>>,
    ) -> Result<Buffer> {
        let compiled = self.program(source)?;
        let program = compiled.for_render(self.structural_render.is_some())?;
        let directive_source = DirectiveSource::new(source, loader_key);
        let mut output = self.buffers.pop().unwrap_or_default();
        let mut state = ViewState {
            layouts: Vec::new(),
            program: Some(program),
            rows: Some(&program.row_programs),
            directive_source: Some(&directive_source),
            props,
        };
        let flow = self.nodes(&program.template.nodes, eval, &mut state, &mut output)?;
        if matches!(flow, Flow::Break(_) | Flow::Continue(_)) {
            return Err(at(
                fault("break or continue exceeds enclosing loop depth"),
                program.template.span,
            ));
        }
        self.finalize_view(output, state, program.layout_separator, eval, flow)
    }

    fn region_completed(&self) -> bool {
        self.region_completion.as_deref().is_some_and(Cell::get)
    }

    fn finalize_view(
        &mut self,
        mut output: Buffer,
        state: ViewState<'a, '_>,
        layout_separator: bool,
        eval: &mut Evaluator<'a>,
        flow: Flow,
    ) -> Result<Buffer> {
        if flow != Flow::CompleteRegion {
            if layout_separator && !state.layouts.is_empty() {
                self.write(&mut output, "\n")?;
            }
            for layout in state.layouts.into_iter().rev() {
                let rendered = self.layout(layout, eval)?;
                self.append(&mut output, rendered)?;
                if self.region_completed() {
                    break;
                }
            }
        }
        output.trim_view();
        Ok(output)
    }

    fn program(&mut self, source: &Source) -> Result<Arc<Program>> {
        if let Some(program) = self.programs.get(source) {
            return Ok(Arc::clone(program));
        }
        let program = if self.env.has_source_transforms() {
            self.env
                .cached_transformed_program(source, &mut self.sources)?
        } else {
            let id = u32::try_from(self.plain_sources.len())
                .map_err(|_| LimitDiagnostic::ViewSourceSize.error(None))?;
            let result = self.env.cached_program(source, FileId(id));
            self.plain_sources.push(source.clone());
            result?
        };
        if self.stacks.is_shared() {
            let file = program.template.span.file;
            let mut identity = crate::region::source_revision(source);
            if let Some(prepared) = self.sources.source(file)
                && prepared != source.text.as_ref()
            {
                let mut digest = blake3::Hasher::new();
                digest.update(&identity);
                digest.update(prepared.as_bytes());
                identity = *digest.finalize().as_bytes();
            }
            self.stack_sources.insert(file, identity);
        }
        self.programs.insert(source.clone(), Arc::clone(&program));
        Ok(program)
    }

    fn nodes<'p>(
        &mut self,
        nodes: &'p [Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        if self.nesting >= 128 {
            return Err(LimitDiagnostic::BlockNesting.error(nodes.first().map(|node| node.span)));
        }
        // Keep the instrumentation dispatch and its error temporaries off
        // the stock recursive path. Both paths use the same flow handling.
        let run = if self.marker_config.is_some() || self.structural_render.is_some() {
            Self::run_nodes::<true>
        } else {
            Self::run_nodes::<false>
        };
        self.nesting += 1;
        let result = run(self, nodes, eval, state, out);
        self.nesting -= 1;
        result
    }

    fn run_nodes<'p, const STRUCTURAL: bool>(
        &mut self,
        nodes: &'p [Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        if self.region_completed() {
            return Ok(Flow::CompleteRegion);
        }
        let structural_plan = if STRUCTURAL {
            state
                .program
                .map(|program| &program.structural)
                .filter(|plan| !plan.is_empty())
        } else {
            None
        };
        for node in nodes {
            let replaced = if STRUCTURAL && let Some(plan) = structural_plan {
                self.before_node(node, eval, state, out, plan)
                    .map_err(|error| at(error, node.span))?
            } else {
                false
            };
            // Do not keep an instrumentation stack frame across recursive rendering.
            let flow = if replaced {
                Flow::Normal
            } else {
                self.node(node, eval, state, out)
                    .map_err(|error| at(error, node.span))?
            };
            if STRUCTURAL && let (Some(config), Some(plan)) = (self.marker_config, structural_plan)
            {
                self.after_node(node, flow, out, config, plan)?;
            }
            // A successful node handled any rejection raised while it ran.
            if let Some(rejection) = &self.completion_rejection {
                rejection.clear();
            }
            if self.region_completed() {
                return Ok(Flow::CompleteRegion);
            }
            if flow != Flow::Normal {
                return Ok(flow);
            }
        }
        Ok(Flow::Normal)
    }

    fn scoped_nodes<'p>(
        &mut self,
        nodes: &'p [Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        eval.scoped(|eval| self.nodes(nodes, eval, state, out))
    }

    #[inline(never)]
    fn after_node(
        &mut self,
        node: &Node,
        flow: Flow,
        out: &mut Buffer,
        config: &crate::extend::MarkerConfig,
        plan: &crate::compile::structural::StructuralPlan,
    ) -> Result<()> {
        let placement = plan.placement(node);
        let close = match flow {
            Flow::Normal if !self.region_completed() => placement.close,
            Flow::Break(_) | Flow::Continue(_) => placement.exit,
            _ => None,
        };
        if let Some(span) = close {
            self.marker(out, &config.close, span)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn before_node<'p>(
        &mut self,
        node: &'p Node,
        eval: &mut Evaluator<'a>,
        state: &ViewState<'a, 'p>,
        out: &mut Buffer,
        plan: &crate::compile::structural::StructuralPlan,
    ) -> Result<bool> {
        if let (Some(config), Some(span)) = (self.marker_config, plan.placement(node).open) {
            self.marker(out, &config.open, span)?;
        }
        if let NodeKind::Text(text) = &node.kind {
            let recipes = if self.structural_render.is_some() {
                plan.text(node)
            } else {
                &[]
            };
            let edits = self
                .marker_config
                .and_then(|config| plan.text_edits(node).map(|edits| (config, edits)));
            if !recipes.is_empty() || edits.is_some() {
                self.instrumented_text(out, text, node.span, edits, recipes, eval, state)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[allow(clippy::too_many_arguments)]
    fn instrumented_text(
        &mut self,
        out: &mut Buffer,
        text: &str,
        span: Span,
        edits: Option<(
            &crate::extend::MarkerConfig,
            &crate::compile::structural::TextPlan,
        )>,
        recipes: &[crate::compile::structural::KeyRecipe],
        eval: &mut Evaluator<'a>,
        state: &ViewState<'a, '_>,
    ) -> Result<()> {
        let start = edits.map_or(span.end as usize - text.len(), |(_, plan)| plan.start);
        let mut recipes = recipes.iter().peekable();
        let mut cursor = 0;
        if let Some((config, plan)) = edits {
            for (edit, marker) in plan.edits() {
                let at = (edit.start as usize).saturating_sub(start);
                if at > text.len() || !text.is_char_boundary(at) {
                    continue;
                }
                self.key_text_until(text, start, at, &mut cursor, &mut recipes, eval, state, out)?;
                if let Some(marker) = marker {
                    let bytes = match marker.kind {
                        MarkerKind::Open => &config.open,
                        MarkerKind::Close => &config.close,
                    };
                    self.marker(out, bytes, marker.span)?;
                } else {
                    let end = (edit.end as usize).saturating_sub(start).min(text.len());
                    #[cfg(any(test, feature = "conformance-markers"))]
                    if cursor < end {
                        let at_out = out.text.len();
                        out.marker_ledger().strip_edits.push(StripEdit {
                            range: at_out..at_out,
                            restore: Some(char::from(text.as_bytes()[at])),
                        });
                    }
                    cursor = cursor.max(end);
                }
            }
        }
        self.key_text_until(
            text,
            start,
            text.len(),
            &mut cursor,
            &mut recipes,
            eval,
            state,
            out,
        )
    }

    fn marker(&mut self, out: &mut Buffer, text: &Arc<str>, span: Span) -> Result<()> {
        self.budget
            .charge_work(text.len().saturating_add(1))
            .and_then(|()| self.charge(text.len()))
            .map_err(|error| at(error, span))?;
        let end = out.text.len();
        let ledger = out.marker_ledger();
        ledger.sites.push((end, Arc::clone(text)));
        #[cfg(any(test, feature = "conformance-markers"))]
        {
            ledger.strip_edits.push(StripEdit {
                range: end..end,
                restore: None,
            });
        }
        Ok(())
    }

    fn node<'p>(
        &mut self,
        node: &'p Node,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        if !matches!(
            node.kind,
            NodeKind::Text(_) | NodeKind::Comment | NodeKind::Region(_)
        ) {
            self.budget.charge_work(1)?;
        }
        match &node.kind {
            NodeKind::Inline { kind, args, .. } => {
                self.inline(kind, args, eval, state, out, node.span)
            }
            NodeKind::Region(region) => {
                self.inline_region(region, eval, state, out)?;
                Ok(Flow::Normal)
            }
            NodeKind::Conditional(branches) => self.branches(branches, eval, state, out),
            NodeKind::Component(component) => {
                self.component(component, eval, state, out, node.span)
            }
            NodeKind::Slot(slot) => self.slot(slot, eval, state, out),
            NodeKind::While { .. } | NodeKind::Loop { .. } | NodeKind::Switch { .. } => {
                self.iteration_node(node, eval, state, out)
            }
            NodeKind::Section { .. } | NodeKind::Block { .. } | NodeKind::PushIf(_) => {
                self.capture_node(node, eval, state, out)
            }
            _ => self.leaf(&node.kind, eval, state, out),
        }
    }

    fn branches<'p>(
        &mut self,
        branches: &'p [crate::ast::Branch],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        for branch in branches {
            let result = eval.scoped(|eval| {
                if let Some(test) = &branch.test
                    && !self
                        .condition(test, eval)
                        .map_err(|err| at(err, branch.span))?
                {
                    return Ok(None);
                }
                self.before_body(branch.span, state, out)?;
                let flow = self.nodes(&branch.body, eval, state, out)?;
                self.after_body(flow, branch.span, state, out).map(Some)
            })?;
            if let Some(flow) = result {
                return Ok(flow);
            }
        }
        Ok(Flow::Normal)
    }

    fn before_body(
        &mut self,
        anchor: Span,
        state: &ViewState<'_, '_>,
        out: &mut Buffer,
    ) -> Result<()> {
        if let Some(config) = self.marker_config
            && let Some(span) = state.program.and_then(|p| p.structural.body_close(anchor))
        {
            self.marker(out, &config.close, span)?;
        }
        Ok(())
    }

    fn after_body(
        &mut self,
        flow: Flow,
        anchor: Span,
        state: &ViewState<'_, '_>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        if flow == Flow::Normal
            && let Some(config) = self.marker_config
            && let Some(span) = state.program.and_then(|p| p.structural.tail_open(anchor))
        {
            self.marker(out, &config.open, span)?;
        }
        Ok(flow)
    }

    fn leaf<'p>(
        &mut self,
        kind: &'p NodeKind,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        match kind {
            NodeKind::Text(text) => self.write(out, text)?,
            NodeKind::Comment => {}
            NodeKind::Use(tree) => eval.import(tree),
            NodeKind::Echo(kind, expr) => {
                let value = eval.eval(expr)?;
                self.echo(out, *kind, &value)?;
            }
            NodeKind::Code(statements) => eval.execute(statements)?,
            NodeKind::Props(props) => self.component_props(props, eval, state)?,
            NodeKind::Inject(field) => {
                let ty = field.ty.as_deref().unwrap_or(&field.name);
                let service = self
                    .env
                    .injections
                    .get(ty)
                    .ok_or_else(|| fault(format!("no service registered for `{ty}`")))?;
                eval.bind(field.name.clone(), service(&[])?, false);
            }
            NodeKind::Aware(fields) => self.component_aware(fields, eval)?,
            _ => return Err(fault("invalid leaf instruction")),
        }
        Ok(Flow::Normal)
    }

    fn iteration_node<'p>(
        &mut self,
        node: &'p Node,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        let placement = if self.structural_render.is_some() {
            state.program.map_or_else(Placement::default, |program| {
                program.structural.placement(node)
            })
        } else {
            Placement::default()
        };
        match &node.kind {
            NodeKind::Loop {
                kind,
                pattern,
                iterable,
                body,
                empty,
            } => {
                use crate::extend::{LoopLeave, LoopPhase, StructuralLoop};
                let kind_fact = match kind {
                    LoopKind::Foreach => StructuralLoop::Foreach,
                    LoopKind::Forelse => StructuralLoop::Forelse,
                    LoopKind::For => StructuralLoop::For,
                };
                self.loop_event(state, kind_fact, LoopPhase::Enter, placement.loop_open)?;
                let value = eval.eval(iterable)?;
                if !self.structural_effects(state.program)
                    && let Some(row) = state.rows.and_then(|rows| rows.get(&node.span))
                    && !eval.has_shared_budget()
                    && !eval.has_alias(&row.name)
                    && self.nesting < 128
                {
                    match &value {
                        Value::Json(serde_json::Value::Array(items)) if !items.is_empty() => {
                            eval.check_expansion(items.len())?;
                            return self.row_output(
                                eval,
                                out,
                                body,
                                &row.output,
                                items.iter().map(Value::Json),
                            );
                        }
                        Value::List(items) if !items.is_empty() => {
                            eval.check_expansion(items.len())?;
                            value.charge_copy(&self.budget)?;
                            return self.row_output(
                                eval,
                                out,
                                body,
                                &row.output,
                                items.iter().cloned(),
                            );
                        }
                        _ => {}
                    }
                }
                let entries = eval.entries(&value)?;
                let count = entries.len();
                if count == 0
                    && let Some(empty) = empty
                {
                    self.loop_event(
                        state,
                        kind_fact,
                        LoopPhase::Leave(LoopLeave::ForelseTransition),
                        placement.loop_tail,
                    )?;
                    let flow = self.scoped_nodes(empty, eval, state, out)?;
                    return self.after_body(flow, node.span, state, out);
                }
                let parent = (*kind != LoopKind::For).then(|| eval.inherited_loop());
                for (index, (key, value)) in entries.into_iter().enumerate() {
                    eval.charge_iteration()?;
                    let flow = eval.scoped(|eval| {
                        if let Some(parent) = &parent {
                            eval.bind_loop(parent.iteration(index, count));
                        }
                        eval.loop_binding(pattern, key, value, *kind != LoopKind::For)?;
                        self.loop_event(
                            state,
                            kind_fact,
                            LoopPhase::IterationStart,
                            placement.loop_open,
                        )?;
                        self.nodes(body, eval, state, out)
                    })?;
                    let flow = if empty.is_some() {
                        flow // @endforelse is in the empty arm, not the loop body.
                    } else {
                        self.after_body(flow, node.span, state, out)?
                    };
                    if flow == Flow::Normal {
                        self.loop_event(
                            state,
                            kind_fact,
                            LoopPhase::NormalTail,
                            placement.loop_tail,
                        )?;
                    }
                    if let Some(leave) = flow.leave_loop() {
                        if *kind != LoopKind::Forelse && flow == Flow::Break(1) {
                            self.loop_event(
                                state,
                                kind_fact,
                                LoopPhase::Leave(LoopLeave::Break),
                                placement.loop_tail,
                            )?;
                        }
                        return Ok(leave);
                    }
                }
                if *kind != LoopKind::Forelse {
                    self.loop_event(
                        state,
                        kind_fact,
                        LoopPhase::Leave(LoopLeave::Exhausted),
                        placement.loop_tail,
                    )?;
                }
            }
            NodeKind::While { test, body } => {
                use crate::extend::{LoopLeave, LoopPhase, StructuralLoop};
                let kind = StructuralLoop::While;
                self.loop_event(state, kind, LoopPhase::Enter, placement.loop_open)?;
                while boolean(&eval.eval(test)?)? {
                    eval.charge_iteration()?;
                    self.loop_event(state, kind, LoopPhase::IterationStart, placement.loop_open)?;
                    let flow = self.scoped_nodes(body, eval, state, out)?;
                    let flow = self.after_body(flow, node.span, state, out)?;
                    if flow == Flow::Normal {
                        self.loop_event(state, kind, LoopPhase::NormalTail, placement.loop_tail)?;
                    }
                    if let Some(leave) = flow.leave_loop() {
                        if flow == Flow::Break(1) {
                            self.loop_event(
                                state,
                                kind,
                                LoopPhase::Leave(LoopLeave::Break),
                                placement.loop_tail,
                            )?;
                        }
                        return Ok(leave);
                    }
                }
                self.loop_event(
                    state,
                    kind,
                    LoopPhase::Leave(LoopLeave::Exhausted),
                    placement.loop_tail,
                )?;
            }
            NodeKind::Switch { value, arms } => {
                let value = eval.eval(value)?;
                let mut selected = None;
                let mut default = None;
                for (index, arm) in arms.iter().enumerate() {
                    if let Some(test) = &arm.test {
                        if equal(&value, &eval.eval(test)?, eval.call_limits())
                            .map_err(|error| at(error, arm.span))?
                        {
                            selected = Some(index);
                            break;
                        }
                    } else {
                        default = Some(index);
                    }
                }
                if let Some(first) = selected.or(default) {
                    for arm in &arms[first..] {
                        self.before_body(arm.span, state, out)?;
                        let flow = self.scoped_nodes(&arm.body, eval, state, out)?;
                        match self.after_body(flow, arm.span, state, out)? {
                            Flow::Normal => {}
                            Flow::CompleteRegion => return Ok(Flow::CompleteRegion),
                            Flow::Break(1) | Flow::Continue(1) => break,
                            Flow::Break(depth) => return Ok(Flow::Break(depth - 1)),
                            Flow::Continue(depth) => return Ok(Flow::Continue(depth - 1)),
                        }
                    }
                }
            }
            _ => return Err(fault("invalid iteration instruction")),
        }
        Ok(Flow::Normal)
    }

    fn row_output(
        &mut self,
        eval: &Evaluator<'a>,
        out: &mut Buffer,
        body: &[Node],
        ops: &[RowOp],
        items: impl Iterator<Item = Value<'a>>,
    ) -> Result<Flow> {
        for item in items {
            eval.charge_iteration()?;
            for op in ops {
                match op {
                    RowOp::Text(index) => {
                        if let Some(Node {
                            kind: NodeKind::Text(text),
                            span,
                        }) = body.get(*index)
                        {
                            self.write(out, text).map_err(|error| at(error, *span))?;
                        }
                    }
                    RowOp::Slot {
                        kind,
                        field,
                        receiver,
                        expression,
                    } => {
                        self.budget
                            .charge_work(1 + usize::from(field.is_some()))
                            .map_err(|error| at(error, *expression))?;
                        eval.check_value(&item)
                            .map_err(|error| at(error, *receiver))?;
                        let result = match field {
                            None => self.echo(out, *kind, &item),
                            Some(field) => Evaluator::read_field(&item, field, false, &self.budget)
                                .and_then(|value| {
                                    eval.check_value(&value)?;
                                    self.echo(out, *kind, &value)
                                }),
                        };
                        result.map_err(|error| at(error, *expression))?;
                    }
                }
            }
        }
        Ok(Flow::Normal)
    }

    fn capture_node<'p>(
        &mut self,
        node: &'p Node,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        match &node.kind {
            NodeKind::Section {
                name,
                content,
                body,
                end,
            } => {
                let name = self.borrowed_name_arg(Some(name), eval)?;
                let (captured, flow) = if let Some(content) = content {
                    let mut capture = Buffer::default();
                    self.echo(&mut capture, EchoKind::Escaped, &eval.eval(content)?)?;
                    (capture, Flow::Normal)
                } else {
                    self.capture(body, eval, state)?
                };
                if flow == Flow::CompleteRegion {
                    return Ok(flow);
                }
                self.finish_section(out, &name, captured, end)?;
                return Ok(flow);
            }
            NodeKind::Block { kind, args, body } => match kind {
                BlockKind::Custom(name) => {
                    return self.block_directive((name, node.span), args, body, eval, state, out);
                }
                BlockKind::Once => {
                    if self.once_key(args.first(), node.span, eval)? {
                        self.before_body(node.span, state, out)?;
                        let flow = self.scoped_nodes(body, eval, state, out)?;
                        return self.after_body(flow, node.span, state, out);
                    }
                }
                BlockKind::Fragment => {
                    let name = self.name_arg(args.first(), eval)?;
                    let (captured, flow) = self.capture(body, eval, state)?;
                    if flow == Flow::CompleteRegion {
                        return Ok(flow);
                    }
                    self.fragments.insert(name, captured.text.clone());
                    self.append(out, captured)?;
                    return Ok(flow);
                }
                BlockKind::Push
                | BlockKind::PushOnce
                | BlockKind::Prepend
                | BlockKind::PrependOnce => {
                    let once = matches!(kind, BlockKind::PushOnce | BlockKind::PrependOnce);
                    if !once || self.once_key(args.get(1), node.span, eval)? {
                        return self.capture_stack(
                            args.first(),
                            body,
                            matches!(kind, BlockKind::Prepend | BlockKind::PrependOnce),
                            eval,
                            state,
                        );
                    }
                }
                BlockKind::Component | BlockKind::ComponentFirst => {
                    let (buffer, flow) =
                        self.legacy_component(kind, args, body, eval, state, node.span)?;
                    self.append(out, buffer)?;
                    return Ok(flow);
                }
                BlockKind::Slot => return self.legacy_slot(args, body, eval, state),
                BlockKind::Lang => {
                    // Translations share replacements, as in Laravel. Only region
                    // completion can unwind the replacement assignment.
                    let replacements = eval.arguments(args)?.into_iter().next();
                    let previous =
                        std::mem::replace(&mut self.translation_replacements, replacements);
                    let result = (|| {
                        let (captured, flow) = self.capture(body, eval, state)?;
                        if flow == Flow::CompleteRegion {
                            return Ok(flow);
                        }
                        let mut values = vec![Value::string(
                            captured.text.trim_matches(php_space).to_owned(),
                        )];
                        values.extend(self.translation_replacements.clone());
                        self.write(out, &eval.function("__", values)?.display()?)?;
                        Ok(flow)
                    })();
                    if matches!(result, Ok(Flow::CompleteRegion))
                        || result.as_ref().is_err_and(|error| {
                            self.completion_rejection
                                .as_ref()
                                .is_some_and(|r| r.matches(error))
                        })
                    {
                        self.translation_replacements = previous;
                    }
                    return result;
                }
            },
            NodeKind::PushIf(branches) => {
                for branch in branches {
                    if let Some(test) = &branch.condition
                        && !boolean(&eval.eval(test)?)?
                    {
                        continue;
                    }
                    return self.capture_stack(
                        Some(&branch.stack),
                        &branch.body,
                        false,
                        eval,
                        state,
                    );
                }
            }
            _ => return Err(fault("invalid capture instruction")),
        }
        Ok(Flow::Normal)
    }

    // A body captured as a value does not emit response sites or mutate
    // request-local keys. Captures of included views also use the stock AST.
    pub(crate) fn without_structural<T>(&mut self, render: impl FnOnce(&mut Self) -> T) -> T {
        let marker_config = self.marker_config.take();
        let structural_render = self.structural_render.take();
        let structural_response = std::mem::replace(&mut self.structural_response, false);
        let result = render(self);
        self.marker_config = marker_config;
        self.structural_render = structural_render;
        self.structural_response = structural_response;
        result
    }

    fn capture<'p>(
        &mut self,
        nodes: &'p [Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
    ) -> Result<(Buffer, Flow)> {
        let mut captured = Buffer::default();
        let flow = self.without_structural(|renderer| {
            renderer.scoped_nodes(nodes, eval, state, &mut captured)
        })?;
        Ok((captured, flow))
    }

    // A rejected completion discards unfinished view setup without rolling
    // back completed effects. Other caught errors keep the legacy behavior.
    fn recoverable_capture<'p>(
        &mut self,
        nodes: &'p [Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
    ) -> Result<(Buffer, Flow)> {
        let Some(rejection) = self
            .completion_rejection
            .as_ref()
            .filter(|_| self.region_state.is_some())
            .cloned()
        else {
            return self.capture(nodes, eval, state);
        };
        let pending_layouts = state.layouts.len();
        let slots = self.slots.last().cloned();
        let replacements = self.translation_replacements.clone();
        let result = eval.with_capture_imports(&rejection, |eval| self.capture(nodes, eval, state));
        if result.as_ref().is_err_and(|error| rejection.matches(error)) {
            state.layouts.truncate(pending_layouts);
            if let Some((frame, previous)) = self.slots.last_mut().zip(slots) {
                *frame = previous;
            }
            self.translation_replacements = replacements;
        }
        result
    }

    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.budget.charge_output(bytes)
    }

    fn write(&mut self, out: &mut Buffer, text: &str) -> Result<()> {
        self.charge(text.len())?;
        out.text.push_str(text);
        Ok(())
    }

    fn append(&mut self, out: &mut Buffer, buffer: Buffer) -> Result<()> {
        self.charge(buffer.text.len() + buffer.marker_bytes())?;
        out.append_reusing(buffer, &mut self.buffers);
        Ok(())
    }

    fn echo(&mut self, out: &mut Buffer, kind: EchoKind, value: &Value<'a>) -> Result<()> {
        echo_value(
            kind,
            value,
            self.env.plain_text,
            self.env.options.double_encode,
            |part| match part {
                EchoPart::Text(text) => self.write(out, text),
                EchoPart::Number(number) => self.write_number(out, number),
            },
        )
    }

    fn write_number(&mut self, out: &mut Buffer, value: impl std::fmt::Display) -> Result<()> {
        let start = out.text.len();
        let _ = write!(out.text, "{value}");
        self.charge(out.text.len() - start)
    }

    fn capture_stack<'p>(
        &mut self,
        name: Option<&crate::ast::Expr>,
        nodes: &'p [Node],
        prepend: bool,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a, 'p>,
    ) -> Result<Flow> {
        let name = name.ok_or_else(|| fault("missing directive argument"))?;
        let value;
        let name =
            if let crate::ast::ExprKind::Literal(crate::ast::Literal::String(text)) = &name.kind {
                text.as_str()
            } else {
                value = eval.eval(name)?;
                crate::library::string(&value)?
            };
        self.stacks
            .read(|state| state.reserve_capture(name, &self.budget))?;
        let (buffer, flow) = self.capture(nodes, eval, state)?;
        if flow == Flow::CompleteRegion {
            return Ok(flow);
        }
        let depth = self.stack_depth(0);
        self.stacks
            .update(|state| state.add(depth, name, buffer, prepend));
        Ok(flow)
    }

    fn stack_depth(&self, offset: usize) -> usize {
        let depth = if self.stacks.is_shared() {
            self.budget.view_depth()
        } else {
            self.frames.len()
        };
        depth + offset
    }

    fn stack_context(&self, offset: usize) -> StackContext<'_> {
        StackContext::new(
            &self.stacks,
            &self.budget,
            self.stack_depth(offset),
            self.env.options.double_encode,
        )
    }

    fn once_key(
        &mut self,
        expr: Option<&crate::ast::Expr>,
        span: Span,
        eval: &mut Evaluator<'a>,
    ) -> Result<bool> {
        let Some(expr) = expr else {
            let site = if self.stacks.is_shared() {
                let source = self
                    .stack_sources
                    .get(&span.file)
                    .ok_or_else(|| fault("implicit once site has no registered source"))?;
                OnceSite::Shared(*source, span.start, span.end)
            } else {
                OnceSite::Local(span)
            };
            return self
                .stacks
                .update(|state| state.mark_source_once(site, &self.budget));
        };
        if let crate::ast::ExprKind::Literal(crate::ast::Literal::String(key)) = &expr.kind {
            return self
                .stacks
                .update(|state| state.mark_explicit_once(key, &self.budget));
        }
        let value = eval.eval(expr)?;
        // Use the unescaped display value without copying borrowed strings before the charge.
        let mut first = false;
        value.write_text(None, |key| {
            first = self
                .stacks
                .update(|state| state.mark_explicit_once(key, &self.budget))?;
            Ok(())
        })?;
        Ok(first)
    }

    fn write_section(&self, out: &mut Buffer, name: &str) -> Result<bool> {
        self.sections
            .read(|sections| sections.write(out, name, &self.budget))
    }

    fn write_section_default(&mut self, out: &mut Buffer, value: &Value<'a>) -> Result<()> {
        if !self.sections.is_shared() {
            return self.echo(out, EchoKind::Escaped, value);
        }
        let mut escaped = Buffer::default();
        self.echo(&mut escaped, EchoKind::Escaped, value)?;
        // Echo paid for this buffer. Resolving escapes can only shorten it.
        sections::write_shared(out, &escaped, &self.budget, escaped.text.len())
    }

    fn finish_section(
        &mut self,
        out: &mut Buffer,
        name: &str,
        captured: Buffer,
        end: &SectionEnd,
    ) -> Result<()> {
        self.sections.update(|sections| {
            sections.define(name, captured, end, &self.budget, &mut self.buffers)?;
            if *end == SectionEnd::Show {
                sections.write(out, name, &self.budget)?;
            }
            Ok(())
        })
    }
}
