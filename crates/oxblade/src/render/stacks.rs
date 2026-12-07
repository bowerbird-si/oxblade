use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
};

use indexmap::IndexMap;

use crate::{engine::RenderBudget, error::Result, extend::DirectiveOutput, span::Span};

use super::{Buffer, sections::Sections};

/// Request-scoped stacks, once keys and optional sections shared by separate renders.
///
/// Use one handle per response via [`RenderBudget::with_render_state`]. A handle
/// can cross threads even though the render budget and request inputs cannot.
/// A stack yields only completed captures. Sequence the producers before yielding
/// the stack if their order matters. Once claims take effect before the body runs
/// and are kept on error. HTML and plain-text renders use separate stores.
/// Sections stay local unless the handle was created with
/// [`RenderState::with_shared_sections`].
///
/// ```
/// use oxblade::{
///     engine::{Environment, Limits, RenderBudget, RenderState, RequestContext},
///     loader::MemoryLoader,
///     value::ValueMap,
/// };
///
/// let loader = MemoryLoader::new()
///     .view("child", r#"@push('scripts')<script src="/child.js"></script>@endpush"#)
///     .view("layout", "@stack('scripts')");
/// let env = Environment::builder(loader).build();
/// let request = RequestContext {
///     budget: Some(RenderBudget::new(Limits::default()).with_render_state(RenderState::new())),
///     ..Default::default()
/// };
/// env.render_layers("child", [ValueMap::new()], &request, None)?;
/// let html = env.render_layers("layout", [ValueMap::new()], &request, None)?;
/// assert_eq!(html, r#"<script src="/child.js"></script>"#);
/// # Ok::<(), oxblade::error::Error>(())
/// ```
#[derive(Clone, Default)]
pub struct RenderState(Arc<SharedState>);

#[derive(Default)]
struct SharedState {
    stacks: [Mutex<StackState>; 2],
    sections: Option<Box<[Mutex<Sections>; 2]>>,
}

impl RenderState {
    /// Creates an empty response state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an empty response state that also shares completed sections.
    ///
    /// Attach clones of this handle to renders in the same response. A yield
    /// sees the sections completed so far in its trust mode. Yielding neither
    /// consumes a section nor backfills earlier output. Sequence renders when
    /// section order matters.
    pub fn with_shared_sections() -> Self {
        Self(Arc::new(SharedState {
            sections: Some(Box::new(std::array::from_fn(|_| {
                Mutex::new(Sections::shared())
            }))),
            ..SharedState::default()
        }))
    }

    pub(super) fn sections(&self, plain_text: bool) -> Option<&Mutex<Sections>> {
        self.0
            .sections
            .as_deref()
            .map(|sections| &sections[usize::from(plain_text)])
    }
}

impl std::fmt::Debug for RenderState {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("RenderState").finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub(super) enum StackStore {
    Local(Rc<RefCell<StackState>>),
    Shared(RenderState, bool),
}

impl StackStore {
    pub(super) fn new(shared: Option<&RenderState>, plain_text: bool) -> Self {
        match shared {
            Some(shared) => Self::Shared(shared.clone(), plain_text),
            None => Self::Local(Rc::default()),
        }
    }

    pub(super) fn is_shared(&self) -> bool {
        matches!(self, Self::Shared(..))
    }

    pub(super) fn read<T>(&self, read: impl FnOnce(&StackState) -> T) -> T {
        match self {
            Self::Local(state) => read(&state.borrow()),
            Self::Shared(state, plain_text) => read(
                &state.0.stacks[usize::from(*plain_text)]
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
            ),
        }
    }

    pub(super) fn update<T>(&self, mutate: impl FnOnce(&mut StackState) -> T) -> T {
        match self {
            Self::Local(state) => mutate(&mut state.borrow_mut()),
            Self::Shared(state, plain_text) => mutate(
                &mut state.0.stacks[usize::from(*plain_text)]
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
            ),
        }
    }

    pub(super) fn clear_local(&self) {
        if let Self::Local(state) = self {
            state.borrow_mut().clear();
        }
    }

    pub(super) fn clear(&self) {
        match self {
            Self::Local(state) => state.borrow_mut().clear(),
            Self::Shared(state, plain_text) => state.0.stacks[usize::from(*plain_text)]
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum OnceSite {
    Local(Span),
    Shared([u8; 32], u32, u32),
}

#[derive(Default)]
struct Stack {
    push: IndexMap<usize, Vec<Buffer>>,
    prepend: IndexMap<usize, Vec<Buffer>>,
}

impl Stack {
    fn buffers(&self) -> impl Iterator<Item = &Buffer> {
        self.prepend
            .values()
            .rev()
            .flat_map(|group| group.iter().rev())
            .chain(self.push.values().flatten())
    }
}

#[derive(Default)]
pub(super) struct StackState {
    stacks: HashMap<String, Stack>,
    explicit_once: HashSet<String>,
    source_once: HashSet<OnceSite>,
}

impl StackState {
    pub(super) fn contains(&self, name: &str) -> bool {
        self.stacks.contains_key(name)
    }

    pub(super) fn reserve_capture(&self, name: &str, budget: &RenderBudget) -> Result<()> {
        budget.charge_expansion(1)?;
        if !self.contains(name) {
            budget.charge_output(name.len())?;
        }
        Ok(())
    }

    pub(super) fn add(&mut self, depth: usize, name: &str, buffer: Buffer, prepend: bool) {
        let stack = if let Some(stack) = self.stacks.get_mut(name) {
            stack
        } else {
            self.stacks.entry(name.to_owned()).or_default()
        };
        let groups = if prepend {
            &mut stack.prepend
        } else {
            &mut stack.push
        };
        groups.entry(depth).or_default().push(buffer);
    }

    pub(super) fn write(
        &self,
        name: &str,
        out: &mut Buffer,
        budget: &RenderBudget,
        marked: bool,
    ) -> Result<bool> {
        let Some(stack) = self.stacks.get(name) else {
            return Ok(false);
        };
        if marked {
            let mut has_markers = out.markers.is_some();
            let mut pending_parents = if has_markers { 0 } else { out.parents.len() };
            let mut parent_work = 0usize;
            for buffer in stack.buffers() {
                if let Some(ledger) = &buffer.markers {
                    ledger.charge_copy_work(budget)?;
                    if !has_markers {
                        parent_work = parent_work.saturating_add(pending_parents);
                        has_markers = true;
                    }
                } else if has_markers {
                    parent_work = parent_work.saturating_add(buffer.parents.len());
                } else {
                    pending_parents = pending_parents.saturating_add(buffer.parents.len());
                }
            }
            if parent_work != 0 {
                budget.charge_work(parent_work)?;
            }
            let total: usize = stack
                .buffers()
                .map(|buffer| {
                    let clean = buffer.text.len();
                    let bytes = buffer
                        .markers
                        .as_deref()
                        .map_or(clean, |ledger| clean.max(ledger.output_len(clean)));
                    bytes.saturating_add(std::mem::size_of_val(buffer.parents.as_slice()))
                })
                .fold(0usize, usize::saturating_add);
            budget.charge_output(total)?;
            for buffer in stack.buffers() {
                let offset = out.text.len();
                if let Some(ledger) = &buffer.markers {
                    if out.markers.is_none() && !out.parents.is_empty() {
                        let target = out.markers.get_or_insert_default();
                        for &pos in &out.parents {
                            target.parent_placeholder(pos);
                        }
                    }
                    super::MarkerLedger::append_clone(&mut out.markers, ledger, offset);
                } else if let Some(ledger) = &mut out.markers {
                    ledger.break_boundary();
                    for &pos in &buffer.parents {
                        ledger.parent_placeholder(offset + pos);
                    }
                }
                out.text.push_str(&buffer.text);
                out.parents
                    .extend(buffer.parents.iter().map(|pos| pos + offset));
            }
        } else {
            budget.charge_output(
                stack
                    .buffers()
                    .map(|buffer| {
                        buffer.text.len() + std::mem::size_of_val(buffer.parents.as_slice())
                    })
                    .sum(),
            )?;
            for buffer in stack.buffers() {
                let offset = out.text.len();
                out.text.push_str(&buffer.text);
                out.parents
                    .extend(buffer.parents.iter().map(|pos| pos + offset));
            }
        }
        Ok(true)
    }

    pub(super) fn mark_explicit_once(&mut self, key: &str, budget: &RenderBudget) -> Result<bool> {
        if self.explicit_once.contains(key) {
            return Ok(false);
        }
        budget.charge_expansion(1)?;
        budget.charge_output(key.len())?;
        Ok(self.explicit_once.insert(key.to_owned()))
    }

    pub(super) fn mark_source_once(
        &mut self,
        key: OnceSite,
        budget: &RenderBudget,
    ) -> Result<bool> {
        if self.source_once.contains(&key) {
            return Ok(false);
        }
        budget.charge_expansion(1)?;
        Ok(self.source_once.insert(key))
    }

    fn clear(&mut self) {
        self.stacks.clear();
        self.explicit_once.clear();
        self.source_once.clear();
    }
}

// Keep outer captures active when a nested writer exits, even on unwind.
struct CaptureGuard<'a> {
    active: &'a Cell<bool>,
    previous: bool,
}

impl Drop for CaptureGuard<'_> {
    fn drop(&mut self) {
        self.active.set(self.previous);
    }
}

/// Access to the current render's stacks and explicit `@once` keys.
pub struct StackContext<'r> {
    state: &'r StackStore,
    budget: &'r RenderBudget,
    depth: usize,
    double_encode: bool,
    marked: bool,
    capturing: Cell<bool>,
}

impl<'r> StackContext<'r> {
    pub(super) fn new(
        state: &'r StackStore,
        budget: &'r RenderBudget,
        depth: usize,
        double_encode: bool,
        marked: bool,
    ) -> Self {
        Self {
            state,
            budget,
            depth,
            double_encode,
            marked,
            capturing: Cell::new(false),
        }
    }

    pub(crate) fn is_capturing(&self) -> bool {
        self.capturing.get()
    }

    pub(crate) fn budget(&self) -> &'r RenderBudget {
        self.budget
    }

    pub(crate) fn marked(&self) -> bool {
        self.marked
    }

    /// Captures output for a named `@stack`, with the same ordering as `@push`.
    ///
    /// Write untrusted text with [`DirectiveOutput::escaped`].
    pub fn push(
        &self,
        stack: &str,
        write: impl FnOnce(&mut DirectiveOutput<'_>) -> Result<()>,
    ) -> Result<()> {
        self.capture(stack, false, write)
    }

    /// Captures output for a named `@stack`, with the same ordering as `@prepend`.
    ///
    /// Write untrusted text with [`DirectiveOutput::escaped`].
    pub fn prepend(
        &self,
        stack: &str,
        write: impl FnOnce(&mut DirectiveOutput<'_>) -> Result<()>,
    ) -> Result<()> {
        self.capture(stack, true, write)
    }

    /// Runs the closure on the first use of an explicit key in the active store.
    ///
    /// The key is shared with template `@once`, `@pushOnce`, and `@prependOnce`,
    /// including across renders when the request has a [`RenderState`].
    pub fn once(&self, key: &str, run: impl FnOnce() -> Result<()>) -> Result<()> {
        let first = self
            .state
            .update(|state| state.mark_explicit_once(key, self.budget))?;
        if first {
            run()?;
        }
        Ok(())
    }

    fn capture(
        &self,
        stack: &str,
        prepend: bool,
        write: impl FnOnce(&mut DirectiveOutput<'_>) -> Result<()>,
    ) -> Result<()> {
        self.state
            .read(|state| state.reserve_capture(stack, self.budget))?;
        let mut buffer = Buffer::default();
        {
            let _capture = CaptureGuard {
                active: &self.capturing,
                previous: self.capturing.replace(true),
            };
            write(&mut DirectiveOutput {
                markers: self.marked.then_some(&mut buffer.markers),
                parents: &mut buffer.parents,
                text: &mut buffer.text,
                budget: self.budget,
                double_encode: self.double_encode,
            })?;
        }
        self.state
            .update(|state| state.add(self.depth, stack, buffer, prepend));
        Ok(())
    }
}
