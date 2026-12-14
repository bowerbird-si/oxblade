//! Public configuration and entry points for the template engine.

mod programs;

// Core owns construction and finalization of terminal response plans.
pub use crate::render::{__adapter_finalize_response, FinalizedResponse, PreparedResponse};

use std::{
    any::{Any, TypeId},
    cell::Cell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{
            AtomicBool, AtomicUsize, Ordering::Acquire, Ordering::Relaxed, Ordering::Release,
        },
    },
};

use crate::{
    error::{LimitDiagnostic, Result},
    eval::{Eval, Helper, Services},
    lexer::{DirectiveTable, TagNamespace},
    loader::Loader,
    render::Renderer,
    translate::Translator,
    value::{MAX_OWNED_DATA_DEPTH, Value, ValueMap, bounded_owned_layers},
};

use crate::render::components::{
    ComponentContext, ComponentRegistration, ComponentServices, MethodRegistration, Output,
    PrefixComponentOptions, PrefixComponentRender, RegisteredComponent, RegisteredPrefixComponent,
};

pub use crate::render::stacks::RenderState;
pub use crate::restricted::{
    RestrictedEnvironment, RestrictedEnvironmentBuilder, RestrictedPolicy,
};

/// Per-render resource limits.
///
/// ```
/// use oxblade::{
///     engine::{Environment, Limits, Options},
///     error::{ErrorKind, LimitKind},
///     loader::MemoryLoader,
/// };
/// use serde_json::json;
///
/// let views = MemoryLoader::new().view("loop", "@foreach(n in items){{ n }}@endforeach");
/// let env = Environment::builder(views)
///     .options(Options::default().with_limits(Limits::default().with_iterations(3)))
///     .build();
///
/// let err = env
///     .render_json("loop", &json!({ "items": [1, 2, 3, 4] }))
///     .unwrap_err();
/// assert_eq!(err.kind, ErrorKind::Limit);
/// assert_eq!(err.limit_kind(), Some(LimitKind::Iterations));
/// ```
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum nested view renders, including the entry view, and depth cap for built-in traversal.
    pub depth: usize,
    /// Maximum HTML bytes written, including intermediate captures.
    pub output: usize,
    /// Total loop iterations across the render.
    pub iterations: usize,
    /// Maximum items in an expanded collection.
    pub expansion: usize,
    /// Maximum evaluation work units across the render.
    ///
    /// Defaults to [`DEFAULT_WORK_LIMIT`]. Set to [`UNLIMITED_WORK_LIMIT`] (`usize::MAX`)
    /// to disable the evaluation work ceiling.
    pub work: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}

impl Limits {
    /// Returns the default per-render resource limits.
    pub const fn new() -> Self {
        Self {
            depth: 64,
            output: 8 * 1024 * 1024,
            iterations: 100_000,
            expansion: 100_000,
            work: DEFAULT_WORK_LIMIT,
        }
    }

    /// Sets [`Limits::depth`].
    pub const fn with_depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    /// Sets [`Limits::output`].
    pub const fn with_output(mut self, output: usize) -> Self {
        self.output = output;
        self
    }

    /// Sets [`Limits::iterations`].
    pub const fn with_iterations(mut self, iterations: usize) -> Self {
        self.iterations = iterations;
        self
    }

    /// Sets [`Limits::expansion`].
    pub const fn with_expansion(mut self, expansion: usize) -> Self {
        self.expansion = expansion;
        self
    }

    /// Sets [`Limits::work`].
    pub const fn with_work(mut self, work: usize) -> Self {
        self.work = work;
        self
    }

    /// Disables the evaluation work limit by setting [`Limits::work`] to [`UNLIMITED_WORK_LIMIT`].
    pub const fn unlimited_work(mut self) -> Self {
        self.work = UNLIMITED_WORK_LIMIT;
        self
    }
}

/// Unlimited evaluation work allowance (`usize::MAX`).
pub const UNLIMITED_WORK_LIMIT: usize = usize::MAX;

/// Default corpus-calibrated evaluation work allowance (1,073,741,824 units).
pub const DEFAULT_WORK_LIMIT: usize = 1 << 30;

/// Recommended evaluation allowance for untrusted or semi-trusted data.
///
/// Since 0.4.0, this equals [`DEFAULT_WORK_LIMIT`].
pub const RECOMMENDED_WORK_LIMIT: usize = DEFAULT_WORK_LIMIT;

// Derive shared floors from a committed balance, not a tentative deduction
// that a multi-pool charge might roll back. Ordinary single-pool debits are
// still atomic and never take this lock.
static SHARED_WORK_TRANSACTION: Mutex<()> = Mutex::new(());

fn shared_work_transaction() -> MutexGuard<'static, ()> {
    SHARED_WORK_TRANSACTION
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

type RequestExtensions = HashMap<TypeId, Rc<dyn Any>>;

/// An opt-in resource allowance that can be shared across threads and async tasks.
///
/// Clones share the remaining output, iterations, expansion and evaluation work. Each synchronous
/// root creates a budget with [RenderBudget::from_shared] for use in [RequestContext::budget].
/// Active view depth and request attachments stay on that local budget. There is
/// no reset or way to increase a shared allowance.
///
/// ```
/// use oxblade::{
///     engine::{Environment, Limits, RenderBudget, RequestContext, SharedBudget},
///     error::{ErrorKind, LimitKind},
///     loader::MemoryLoader,
/// };
///
/// let shared = SharedBudget::new(Limits::default().with_output(8));
/// let views = MemoryLoader::new().view("chunk", "12345");
/// let env = Environment::builder(views).build();
///
/// let first = RequestContext::new().with_budget(RenderBudget::from_shared(&shared));
/// assert_eq!(env.render_layers("chunk", [], &first, None)?, "12345");
///
/// let second = RequestContext::new().with_budget(RenderBudget::from_shared(&shared));
/// let err = env.render_layers("chunk", [], &second, None).unwrap_err();
/// assert_eq!(err.kind, ErrorKind::Limit);
/// assert_eq!(err.limit_kind(), Some(LimitKind::Output));
/// # Ok::<(), oxblade::error::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct SharedBudget(Arc<SharedCounters>, Option<usize>);

#[derive(Debug)]
struct SharedCounters {
    limits: Limits,
    output: AtomicUsize,
    iterations: AtomicUsize,
    expansion: AtomicUsize,
    work: AtomicUsize,
    has_work_limit: AtomicBool,
}

impl SharedBudget {
    /// Starts a new shared allowance with the supplied limits.
    pub fn new(limits: Limits) -> Self {
        let finite = limits.work < UNLIMITED_WORK_LIMIT;
        Self(
            Arc::new(SharedCounters {
                limits,
                output: AtomicUsize::new(limits.output),
                iterations: AtomicUsize::new(limits.iterations),
                expansion: AtomicUsize::new(limits.expansion),
                work: AtomicUsize::new(limits.work),
                has_work_limit: AtomicBool::new(finite),
            }),
            finite.then_some(0),
        )
    }

    /// Returns a handle with at most this much work available from the current shared pool.
    ///
    /// The absolute ceiling is inherited by clones and local roots. It does not reserve
    /// work or increase the allowance, even if the pool is already exhausted.
    pub fn with_work_limit(&self, work: usize) -> Self {
        if work == UNLIMITED_WORK_LIMIT {
            return self.clone();
        }
        let _transaction = shared_work_transaction();
        self.0.has_work_limit.store(true, Release);
        let floor = self.0.work.load(Relaxed).saturating_sub(work);
        Self(Arc::clone(&self.0), self.1.max(Some(floor)))
    }
}

/// Thread-local resource counters for a synchronous render chain.
///
/// Forward the active handle to nested renders to preserve ceilings and active depth.
/// Use [SharedBudget] to carry an allowance across threads or async suspension points.
///
/// ```compile_fail
/// use oxblade::engine::{Limits, RenderBudget};
/// fn send(_: impl Send) {}
/// send(RenderBudget::new(Limits::default()));
/// ```
#[derive(Clone)]
pub struct RenderBudget {
    counters: Rc<BudgetCounters>,
    extensions: Rc<RequestExtensions>,
    ceiling: Option<Rc<BudgetCeiling>>,
    work: WorkMeter,
    region_facts: Option<Rc<dyn Any>>,
}

impl std::fmt::Debug for RenderBudget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RenderBudget")
            .field("counters", &self.counters)
            .field("extensions", &self.extensions)
            .field("ceiling", &self.ceiling)
            .field("work", &self.work)
            .finish()
    }
}

#[derive(Debug)]
struct BudgetCeiling {
    limits: Limits,
    // These portions of the response allowance are unavailable to this
    // renderer and its descendants. Sibling renders can still spend them.
    output_floor: usize,
    iteration_floor: usize,
    expansion_floor: usize,
}

pub(crate) struct BudgetIdentity(Weak<BudgetCounters>);

impl BudgetIdentity {
    pub(crate) fn matches(&self, budget: &RenderBudget) -> bool {
        std::ptr::eq(self.0.as_ptr(), Rc::as_ptr(&budget.counters))
    }
}

#[derive(Debug)]
struct BudgetCounters {
    limits: Limits,
    output: Cell<usize>,
    iterations: Cell<usize>,
    expansion: Cell<usize>,
    depth: Cell<usize>,
    shared: Option<SharedBudget>,
    work_remaining: Cell<usize>,
    work_tracked: Cell<bool>,
}

#[derive(Clone, Debug)]
struct WorkCounter {
    local: Rc<BudgetCounters>,
    floor: Option<usize>,
    shared: Option<SharedBudget>,
}

#[derive(Clone, Debug)]
enum WorkMeter {
    Single(Rc<BudgetCounters>),
    Custom(Rc<[WorkCounter]>),
}

thread_local! {
    static AMBIENT_WORK: std::cell::RefCell<Option<WorkMeter>> = const { std::cell::RefCell::new(None) };
}

/// Restores the previous synchronous work scope on return, including error paths.
pub(crate) struct WorkScope(Option<WorkMeter>);

impl Drop for WorkScope {
    fn drop(&mut self) {
        AMBIENT_WORK.with(|work| work.replace(self.0.take()));
    }
}

impl WorkMeter {
    #[inline]
    fn is_untracked(&self) -> bool {
        match self {
            Self::Single(counter) => {
                !counter.work_tracked.get()
                    && counter.limits.work == UNLIMITED_WORK_LIMIT
                    && counter.shared.as_ref().is_none_or(|shared| {
                        shared.1.is_none() && !shared.0.has_work_limit.load(Acquire)
                    })
            }
            Self::Custom(counters) => counters.iter().all(|counter| {
                counter.floor.is_none()
                    && !counter.local.work_tracked.get()
                    && counter.local.limits.work == UNLIMITED_WORK_LIMIT
                    && counter.shared.as_ref().is_none_or(|shared| {
                        shared.1.is_none() && !shared.0.has_work_limit.load(Acquire)
                    })
            }),
        }
    }

    fn to_counters(&self) -> Vec<WorkCounter> {
        match self {
            Self::Single(counter) => vec![WorkCounter {
                local: Rc::clone(counter),
                floor: (counter.limits.work < UNLIMITED_WORK_LIMIT).then_some(0),
                shared: counter.shared.clone(),
            }],
            Self::Custom(counters) => counters.to_vec(),
        }
    }

    fn narrow(&self, allowance: usize) -> Self {
        // A shared balance can recover after a rejected charge. Only a
        // permanent local bound can make this narrowing unnecessary.
        if allowance == UNLIMITED_WORK_LIMIT {
            return self.clone();
        }
        match self {
            Self::Single(counter) => {
                counter.work_tracked.set(true);
                if counter.limits.work < UNLIMITED_WORK_LIMIT
                    && allowance >= counter.work_remaining.get()
                {
                    return self.clone();
                }
                let floor = counter.work_remaining.get().saturating_sub(allowance);
                Self::Custom(Rc::from([WorkCounter {
                    local: Rc::clone(counter),
                    floor: Some(floor),
                    shared: counter.shared.clone(),
                }]))
            }
            Self::Custom(counters) => {
                for counter in counters.iter() {
                    counter.local.work_tracked.set(true);
                }
                if counters.iter().any(|counter| {
                    counter.floor.is_some_and(|floor| {
                        allowance >= counter.local.work_remaining.get().saturating_sub(floor)
                    })
                }) {
                    return self.clone();
                }
                let mut next = counters.to_vec();
                for counter in &mut next {
                    counter.floor = counter.floor.max(Some(
                        counter.local.work_remaining.get().saturating_sub(allowance),
                    ));
                }
                Self::Custom(next.into())
            }
        }
    }

    fn remaining(&self) -> usize {
        match self {
            Self::Single(counter) => {
                let local = if counter.limits.work < UNLIMITED_WORK_LIMIT {
                    counter.work_remaining.get()
                } else {
                    UNLIMITED_WORK_LIMIT
                };
                counter.shared.as_ref().map_or(local, |shared| {
                    shared.1.map_or(local, |floor| {
                        local.min(shared.0.work.load(Relaxed).saturating_sub(floor))
                    })
                })
            }
            Self::Custom(counters) => counters
                .iter()
                .map(|counter| {
                    let local = counter.floor.map_or(UNLIMITED_WORK_LIMIT, |floor| {
                        counter.local.work_remaining.get().saturating_sub(floor)
                    });
                    counter.shared.as_ref().map_or(local, |shared| {
                        shared.1.map_or(local, |floor| {
                            local.min(shared.0.work.load(Relaxed).saturating_sub(floor))
                        })
                    })
                })
                .min()
                .unwrap_or(0),
        }
    }

    fn combine(&self, parent: &Self) -> Self {
        match (self, parent) {
            (Self::Single(a), Self::Single(b)) if Rc::ptr_eq(a, b) => return self.clone(),
            (Self::Custom(a), Self::Custom(b)) if Rc::ptr_eq(a, b) => return self.clone(),
            _ => {}
        }
        let mut counters = parent.to_counters();
        for supplied in self.to_counters() {
            if let Some(inherited) = counters
                .iter_mut()
                .find(|counter| Rc::ptr_eq(&counter.local, &supplied.local))
            {
                inherited.floor = inherited.floor.max(supplied.floor);
                if let Some(shared) = &supplied.shared {
                    if let Some(inherited) = &mut inherited.shared {
                        inherited.1 = inherited.1.max(shared.1);
                    } else {
                        inherited.shared = Some(shared.clone());
                    }
                }
            } else {
                counters.push(supplied);
            }
        }
        // Keep only one atomic debit per pool, with the strictest floor.
        for index in 0..counters.len() {
            let (before, tail) = counters.split_at_mut(index);
            if let Some(shared) = &tail[0].shared
                && let Some(previous) = before
                    .iter_mut()
                    .filter_map(|counter| counter.shared.as_mut())
                    .find(|previous| Arc::ptr_eq(&previous.0, &shared.0))
            {
                previous.1 = previous.1.max(shared.1);
                tail[0].shared = None;
            }
        }
        Self::Custom(counters.into())
    }

    #[inline]
    fn charge(&self, amount: usize) -> Result<()> {
        if amount == 0 {
            return Ok(());
        }
        match self {
            Self::Single(counter) if counter.shared.is_none() => {
                if counter.limits.work < UNLIMITED_WORK_LIMIT {
                    let left = counter.work_remaining.get();
                    let Some(next) = left.checked_sub(amount) else {
                        return Err(LimitDiagnostic::Work.error(None));
                    };
                    counter.work_remaining.set(next);
                    return Ok(());
                }
                if !counter.work_tracked.get() {
                    return Ok(());
                }
                counter
                    .work_remaining
                    .set(counter.work_remaining.get().saturating_sub(amount));
                Ok(())
            }
            Self::Custom(counters) => {
                if let [counter] = counters.as_ref()
                    && counter.shared.is_none()
                {
                    if counter.floor.is_none() && !counter.local.work_tracked.get() {
                        return Ok(());
                    }
                    let left = counter.local.work_remaining.get();
                    if counter
                        .floor
                        .is_some_and(|floor| amount > left.saturating_sub(floor))
                    {
                        return Err(LimitDiagnostic::Work.error(None));
                    }
                    counter
                        .local
                        .work_remaining
                        .set(left.saturating_sub(amount));
                    return Ok(());
                }
                self.charge_slow(amount)
            }
            Self::Single(_) => self.charge_slow(amount),
        }
    }

    #[cold]
    fn charge_slow(&self, amount: usize) -> Result<()> {
        if self.is_untracked() {
            return Ok(());
        }
        let error = || LimitDiagnostic::Work.error(None);
        match self {
            Self::Single(counter) => {
                if counter.limits.work < UNLIMITED_WORK_LIMIT
                    && amount > counter.work_remaining.get()
                {
                    return Err(error());
                }
                if let Some(shared) = &counter.shared {
                    if let Some(floor) = shared.1 {
                        if shared
                            .0
                            .work
                            .try_update(Relaxed, Relaxed, |left| {
                                left.checked_sub(amount)
                                    .filter(|remaining| *remaining >= floor)
                            })
                            .is_err()
                        {
                            return Err(error());
                        }
                    } else {
                        let _ = shared
                            .0
                            .work
                            .try_update(Relaxed, Relaxed, |left| Some(left.saturating_sub(amount)));
                    }
                }
                counter
                    .work_remaining
                    .set(counter.work_remaining.get().saturating_sub(amount));
                Ok(())
            }
            Self::Custom(counters) => {
                if counters.iter().any(|counter| {
                    counter.floor.is_some_and(|floor| {
                        amount > counter.local.work_remaining.get().saturating_sub(floor)
                    })
                }) {
                    return Err(error());
                }
                // Only commit the local debits once every shared debit succeeds. Other
                // threads can conservatively reject while a partial debit is visible.
                let _transaction = counters
                    .iter()
                    .filter(|counter| {
                        counter
                            .shared
                            .as_ref()
                            .is_some_and(|shared| shared.1.is_some())
                    })
                    .nth(1)
                    .map(|_| shared_work_transaction());
                for (index, counter) in counters.iter().enumerate() {
                    if let Some(shared) = &counter.shared
                        && let Some(floor) = shared.1
                        && shared
                            .0
                            .work
                            .try_update(Relaxed, Relaxed, |left| {
                                left.checked_sub(amount)
                                    .filter(|remaining| *remaining >= floor)
                            })
                            .is_err()
                    {
                        for earlier in &counters[..index] {
                            if let Some(shared) = &earlier.shared
                                && shared.1.is_some()
                            {
                                shared.0.work.fetch_add(amount, Relaxed);
                            }
                        }
                        return Err(error());
                    }
                }
                for counter in counters.iter() {
                    // Unrestricted counters still record work, but saturation cannot
                    // fail a debit. Commit these only after every finite pool accepts.
                    if let Some(shared) = &counter.shared
                        && shared.1.is_none()
                    {
                        let _ = shared
                            .0
                            .work
                            .try_update(Relaxed, Relaxed, |left| Some(left.saturating_sub(amount)));
                    }
                    counter
                        .local
                        .work_remaining
                        .set(counter.local.work_remaining.get().saturating_sub(amount));
                }
                Ok(())
            }
        }
    }

    #[cfg(test)]
    fn local_remaining_values(&self) -> Vec<usize> {
        match self {
            Self::Single(counter) => vec![counter.work_remaining.get()],
            Self::Custom(counters) => counters
                .iter()
                .map(|counter| counter.local.work_remaining.get())
                .collect(),
        }
    }
}

impl RenderBudget {
    /// Start a response budget with the supplied limits.
    pub fn new(limits: Limits) -> Self {
        Self::local(limits, None)
    }

    /// Starts a synchronous render chain that spends from an existing shared allowance.
    ///
    /// Does not replenish the allowance or carry another chain's depth, extensions
    /// or ceilings. Nested synchronous renders should inherit this local budget.
    pub fn from_shared(shared: &SharedBudget) -> Self {
        Self::local(shared.0.limits, Some(shared.clone()))
    }

    fn local(limits: Limits, shared: Option<SharedBudget>) -> Self {
        let counters = Rc::new(BudgetCounters {
            limits,
            output: Cell::new(limits.output),
            iterations: Cell::new(limits.iterations),
            expansion: Cell::new(limits.expansion),
            depth: Cell::new(0),
            shared,
            work_remaining: Cell::new(limits.work),
            work_tracked: Cell::new(limits.work < UNLIMITED_WORK_LIMIT),
        });
        Self {
            work: WorkMeter::Single(Rc::clone(&counters)),
            counters,
            extensions: Rc::default(),
            ceiling: None,
            region_facts: None,
        }
    }

    pub(crate) fn enter_work_scope(&self) -> WorkScope {
        WorkScope(AMBIENT_WORK.with(|current| current.replace(Some(self.work.clone()))))
    }

    fn inherit_work(mut self, explicit: bool) -> Self {
        AMBIENT_WORK.with(|current| {
            if let Some(parent) = current.borrow().as_ref() {
                self.work = if explicit {
                    self.work.combine(parent)
                } else {
                    parent.clone()
                };
            }
        });
        self
    }

    pub(crate) fn extension<T: 'static>(&self) -> Option<&T> {
        self.extensions.get(&TypeId::of::<T>())?.downcast_ref()
    }

    /// Attaches host-only typed request data to this handle without changing its counters.
    ///
    /// Put this handle in `RequestContext::budget` to expose the value to render callbacks.
    pub fn with_extension<T: 'static>(mut self, value: T) -> Self {
        Rc::make_mut(&mut self.extensions).insert(TypeId::of::<T>(), Rc::new(value));
        self
    }

    /// Carries adapter view facts to a selected render without changing ordinary request maps.
    #[doc(hidden)]
    pub fn with_region_facts<T: 'static>(mut self, value: T) -> Self {
        self.region_facts = Some(Rc::new(value));
        self
    }

    /// Reads the adapter view facts for a selected render.
    #[doc(hidden)]
    pub fn region_facts<T: 'static>(&self) -> Option<&T> {
        self.region_facts.as_deref()?.downcast_ref()
    }

    /// Attaches a stack and once store, with optional sections, to this request budget.
    ///
    /// Clones of the supplied [`RenderState`] share that store. This does not reset
    /// the budget counters. Put the result in [`RequestContext::budget`].
    pub fn with_render_state(self, state: RenderState) -> Self {
        self.with_extension(state)
    }

    /// The stack and once store attached to this handle, when there is one.
    pub(crate) fn render_state(&self) -> Option<&RenderState> {
        self.extensions
            .get(&TypeId::of::<RenderState>())
            .and_then(|value| value.downcast_ref())
    }

    pub(crate) fn view_depth(&self) -> usize {
        self.counters.depth.get()
    }

    pub(crate) fn identity(&self) -> BudgetIdentity {
        BudgetIdentity(Rc::downgrade(&self.counters))
    }

    /// Returns a handle that shares these counters and extensions with tighter limits.
    ///
    /// An output, iteration, expansion or evaluation work ceiling starts at the current
    /// local remaining allowance. With a shared allowance this is not a reservation. Other
    /// render chains may spend from the shared pool without changing this chain's ceiling.
    /// The depth ceiling applies to the shared active view depth. Siblings using the original
    /// handle can still spend any allowance this handle cannot use.
    pub fn with_ceiling(&self, limits: Limits) -> Self {
        self.constrained(limits).unwrap_or_else(|| self.clone())
    }

    pub(crate) fn constrained(&self, limits: Limits) -> Option<Self> {
        let inherited = self.limits();
        let structural_narrowed = limits.depth < inherited.depth
            || limits.output < inherited.output
            || limits.iterations < inherited.iterations
            || limits.expansion < inherited.expansion;
        let work_narrowed = limits.work < inherited.work;
        if !structural_narrowed && !work_narrowed {
            return None;
        }
        let ceiling = BudgetCeiling {
            limits: Limits {
                depth: inherited.depth.min(limits.depth),
                output: inherited.output.min(limits.output),
                iterations: inherited.iterations.min(limits.iterations),
                expansion: inherited.expansion.min(limits.expansion),
                work: inherited.work.min(limits.work),
            },
            output_floor: self
                .output_floor()
                .max(self.counters.output.get().saturating_sub(limits.output)),
            iteration_floor: self.iteration_floor().max(
                self.counters
                    .iterations
                    .get()
                    .saturating_sub(limits.iterations),
            ),
            expansion_floor: self.expansion_floor().max(
                self.counters
                    .expansion
                    .get()
                    .saturating_sub(limits.expansion),
            ),
        };
        let work = if work_narrowed {
            self.work.narrow(limits.work)
        } else {
            self.work.clone()
        };
        Some(Self {
            counters: Rc::clone(&self.counters),
            extensions: Rc::clone(&self.extensions),
            ceiling: Some(Rc::new(ceiling)),
            work,
            ..self.clone()
        })
    }

    /// Returns a handle that can spend at most this much additional evaluation work.
    ///
    /// The handle shares counters and inherits all existing ceilings. This neither
    /// resets the allowance nor reserves work against other handles.
    pub fn with_work_limit(&self, work: usize) -> Self {
        Self {
            work: self.work.narrow(work),
            ..self.clone()
        }
    }

    /// Returns work still available to this handle, as a snapshot rather than a reservation.
    /// An unrestricted handle reports [UNLIMITED_WORK_LIMIT].
    pub fn remaining_work(&self) -> usize {
        self.work.remaining()
    }

    /// Charges work done by an adapter while preparing a render.
    #[doc(hidden)]
    #[inline]
    pub fn charge_work(&self, amount: usize) -> Result<()> {
        self.work.charge(amount)
    }

    #[inline]
    pub(crate) fn has_work_limit(&self) -> bool {
        !self.work.is_untracked()
    }

    // Both handles use the same counters. Intersect their original floors
    // without restarting either ceiling at today's remaining allowance.
    pub(crate) fn inherit_ceiling(&self, charged: &Self) -> Self {
        let mut budget = self.clone();
        budget.work = self.work.combine(&charged.work);
        let Some(charged) = &charged.ceiling else {
            return budget;
        };
        budget.ceiling = Some(match &budget.ceiling {
            None => Rc::clone(charged),
            Some(current) if Rc::ptr_eq(current, charged) => Rc::clone(current),
            Some(current) => Rc::new(BudgetCeiling {
                limits: Limits {
                    depth: current.limits.depth.min(charged.limits.depth),
                    output: current.limits.output.min(charged.limits.output),
                    iterations: current.limits.iterations.min(charged.limits.iterations),
                    expansion: current.limits.expansion.min(charged.limits.expansion),
                    work: current.limits.work.min(charged.limits.work),
                },
                output_floor: current.output_floor.max(charged.output_floor),
                iteration_floor: current.iteration_floor.max(charged.iteration_floor),
                expansion_floor: current.expansion_floor.max(charged.expansion_floor),
            }),
        });
        budget
    }

    fn output_floor(&self) -> usize {
        self.ceiling
            .as_ref()
            .map_or(0, |ceiling| ceiling.output_floor)
    }

    fn iteration_floor(&self) -> usize {
        self.ceiling
            .as_ref()
            .map_or(0, |ceiling| ceiling.iteration_floor)
    }

    fn expansion_floor(&self) -> usize {
        self.ceiling
            .as_ref()
            .map_or(0, |ceiling| ceiling.expansion_floor)
    }

    /// Return the output bytes still available to this budget.
    ///
    /// With a shared allowance this is a snapshot, not a reservation.
    pub fn remaining_output(&self) -> usize {
        let local = self
            .counters
            .output
            .get()
            .saturating_sub(self.output_floor());
        self.counters
            .shared
            .as_ref()
            .map_or(local, |shared| local.min(shared.0.output.load(Relaxed)))
    }

    /// Charge bytes produced or buffered outside the core renderer.
    pub fn charge_output(&self, bytes: usize) -> Result<()> {
        consume(
            &self.counters.output,
            self.counters
                .shared
                .as_ref()
                .map(|shared| (&shared.0.output, 0)),
            self.output_floor(),
            bytes,
            LimitDiagnostic::Output,
        )
    }

    pub(crate) fn charge_buffer_copy(&self, text: &str, parents: &[usize]) -> Result<()> {
        let bytes = parents
            .len()
            .checked_mul(size_of::<usize>())
            .and_then(|markers| text.len().checked_add(markers))
            .ok_or_else(|| LimitDiagnostic::Output.error(None))?;
        self.charge_output(bytes)
    }

    /// Return the collection entries still available to this budget.
    ///
    /// With a shared allowance this is a snapshot, not a reservation.
    pub fn remaining_expansion(&self) -> usize {
        let local = self
            .counters
            .expansion
            .get()
            .saturating_sub(self.expansion_floor());
        self.counters
            .shared
            .as_ref()
            .map_or(local, |shared| local.min(shared.0.expansion.load(Relaxed)))
    }

    /// Charge collection entries materialized outside the core renderer.
    pub fn charge_expansion(&self, entries: usize) -> Result<()> {
        consume(
            &self.counters.expansion,
            self.counters
                .shared
                .as_ref()
                .map(|shared| (&shared.0.expansion, 0)),
            self.expansion_floor(),
            entries,
            LimitDiagnostic::Expansion,
        )
    }

    pub(crate) fn limits(&self) -> Limits {
        self.ceiling
            .as_ref()
            .map_or(self.counters.limits, |ceiling| ceiling.limits)
    }

    pub(crate) fn charge_iteration(&self) -> Result<()> {
        consume(
            &self.counters.iterations,
            self.counters
                .shared
                .as_ref()
                .map(|shared| (&shared.0.iterations, 0)),
            self.iteration_floor(),
            1,
            LimitDiagnostic::Iterations,
        )
    }

    pub(crate) fn enter_view(&self, span: Option<crate::span::Span>) -> Result<ViewDepth> {
        let depth = self.counters.depth.get();
        if depth >= self.limits().depth.min(128) {
            return Err(LimitDiagnostic::ViewDepth.error(span));
        }
        self.counters.depth.set(depth + 1);
        Ok(ViewDepth(self.clone()))
    }

    fn leave_view(&self) {
        self.counters.depth.set(self.counters.depth.get() - 1);
    }
}

fn consume(
    counter: &Cell<usize>,
    shared: Option<(&AtomicUsize, usize)>,
    floor: usize,
    amount: usize,
    diagnostic: LimitDiagnostic,
) -> Result<()> {
    let remaining = counter.get();
    // Check the thread-local ceiling first. Commit locally only after any
    // shared debit succeeds. Relaxed is sufficient for independent counters.
    if amount > remaining.saturating_sub(floor)
        || shared.is_some_and(|(shared, floor)| {
            shared
                .try_update(Relaxed, Relaxed, |left| {
                    left.checked_sub(amount)
                        .filter(|remaining| *remaining >= floor)
                })
                .is_err()
        })
    {
        return Err(diagnostic.error(None));
    }
    counter.set(remaining - amount);
    Ok(())
}

pub(crate) struct ViewDepth(RenderBudget);

impl Drop for ViewDepth {
    fn drop(&mut self) {
        self.0.leave_view();
    }
}

/// Options shared by renders from one environment.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Whether escaped echoes encode existing HTML entities again.
    pub double_encode: bool,
    /// Resource limits.
    pub limits: Limits,
}

impl Default for Options {
    fn default() -> Self {
        Self::new()
    }
}

impl Options {
    /// Returns the default rendering options.
    pub const fn new() -> Self {
        Self {
            double_encode: true,
            limits: Limits::new(),
        }
    }

    /// Sets [`Options::double_encode`].
    pub const fn with_double_encode(mut self, double_encode: bool) -> Self {
        self.double_encode = double_encode;
        self
    }

    /// Sets [`Options::limits`].
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
}

/// Request state supplied explicitly by the caller.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct RequestContext<'a> {
    /// An optional response budget shared by render calls and their finalizers.
    ///
    /// A render also enforces tighter limits configured on its environment.
    pub budget: Option<RenderBudget>,
    /// Current application environment.
    pub environment: String,
    /// Locale used by translations without an explicit locale.
    pub locale: Option<String>,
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
    context_attachments: Option<Rc<RequestExtensions>>,
}

impl<'a> RequestContext<'a> {
    /// Returns the default request context (`"production"` environment, empty maps).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets [`RequestContext::budget`].
    pub fn with_budget(mut self, budget: RenderBudget) -> Self {
        self.budget = Some(budget);
        self
    }

    /// Sets [`RequestContext::environment`].
    pub fn with_environment(mut self, environment: impl Into<String>) -> Self {
        self.environment = environment.into();
        self
    }

    /// Sets [`RequestContext::locale`].
    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    /// Sets [`RequestContext::session`].
    pub fn with_session(mut self, session: ValueMap<'a>) -> Self {
        self.session = session;
        self
    }

    /// Sets [`RequestContext::old_input`].
    pub fn with_old_input(mut self, old_input: ValueMap<'a>) -> Self {
        self.old_input = old_input;
        self
    }

    /// Sets [`RequestContext::context`].
    pub fn with_context(mut self, context: ValueMap<'a>) -> Self {
        self.context = context;
        self
    }

    /// Sets [`RequestContext::errors`].
    pub fn with_errors(mut self, errors: ValueMap<'a>) -> Self {
        self.errors = errors;
        self
    }

    /// Sets [`RequestContext::user`].
    pub fn with_user(mut self, user: Value<'a>) -> Self {
        self.user = Some(user);
        self
    }

    /// Sets [`RequestContext::abilities`].
    pub fn with_abilities(mut self, abilities: indexmap::IndexMap<String, bool>) -> Self {
        self.abilities = abilities;
        self
    }

    /// Attaches host-only data for a selected render independently of its budget.
    pub fn with_context_attachment<T: 'static>(mut self, value: T) -> Self {
        let attachments = self.context_attachments.get_or_insert_with(Rc::default);
        Rc::make_mut(attachments).insert(TypeId::of::<T>(), Rc::new(value));
        self
    }

    /// Reads host-only data for a selected render by its type.
    pub fn context_attachment<T: 'static>(&self) -> Option<&T> {
        self.context_attachments
            .as_ref()?
            .get(&TypeId::of::<T>())?
            .downcast_ref()
    }

    /// Clones host-configured request state (`budget`, `environment`, `locale`, and private
    /// context attachments) into a fresh context with empty caller data fields.
    ///
    /// Wrappers that validate or compact borrowed request maps (`session`, `old_input`,
    /// `context`, `errors`, `abilities`, and `user`) can call this to preserve host state
    /// without cloning the caller's original maps first.
    ///
    /// ```
    /// use oxblade::{engine::RequestContext, value::{Value, ValueMap}};
    ///
    /// #[derive(Debug, PartialEq, Eq)]
    /// struct TenantId(u64);
    ///
    /// let mut session = ValueMap::new();
    /// session.insert("k".into(), Value::Int(1));
    /// let original = RequestContext::new()
    ///     .with_environment("staging")
    ///     .with_locale("nl_BE")
    ///     .with_session(session)
    ///     .with_context_attachment(TenantId(7));
    ///
    /// let host_only = original.clone_host_state();
    /// assert_eq!(host_only.environment, "staging");
    /// assert_eq!(host_only.locale.as_deref(), Some("nl_BE"));
    /// assert_eq!(host_only.context_attachment::<TenantId>(), Some(&TenantId(7)));
    /// assert!(host_only.session.is_empty());
    /// ```
    pub fn clone_host_state<'b>(&self) -> RequestContext<'b> {
        RequestContext {
            budget: self.budget.clone(),
            environment: self.environment.clone(),
            locale: self.locale.clone(),
            session: Default::default(),
            old_input: Default::default(),
            context: Default::default(),
            errors: Default::default(),
            user: None,
            abilities: Default::default(),
            context_attachments: self.context_attachments.clone(),
        }
    }

    /// Returns the attached render state, or `None` to keep all captures render-local.
    ///
    /// See [`RenderBudget::with_render_state`] and the [`RenderState`] example.
    pub fn render_state(&self) -> Option<&RenderState> {
        self.extension()
    }

    /// Reads host-only typed data attached to the request's response budget.
    pub fn extension<T: 'static>(&self) -> Option<&T> {
        self.budget.as_ref()?.extension()
    }

    pub(crate) fn charge_copy(&self, budget: &RenderBudget) -> Result<()> {
        for fields in [&self.session, &self.old_input, &self.context, &self.errors] {
            for (key, value) in fields {
                budget.charge_work(key.len())?;
                value.charge_copy(budget)?;
            }
        }
        if let Some(user) = &self.user {
            user.charge_copy(budget)?;
        }
        for key in self.abilities.keys() {
            budget.charge_work(1 + key.len())?;
        }
        Ok(())
    }

    pub(crate) fn bound_owned_inputs(&self) -> std::borrow::Cow<'_, Self> {
        if self
            .session
            .values()
            .chain(self.old_input.values())
            .chain(self.context.values())
            .chain(self.errors.values())
            .chain(self.user.iter())
            .all(|value| value.owned_depth_within(MAX_OWNED_DATA_DEPTH))
        {
            return std::borrow::Cow::Borrowed(self);
        }
        let bounded = |map: &ValueMap<'a>| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.clone_with_depth_bound()))
                .collect()
        };
        std::borrow::Cow::Owned(Self {
            budget: self.budget.clone(),
            environment: self.environment.clone(),
            locale: self.locale.clone(),
            session: bounded(&self.session),
            old_input: bounded(&self.old_input),
            context: bounded(&self.context),
            errors: bounded(&self.errors),
            user: self.user.as_ref().map(Value::clone_with_depth_bound),
            abilities: self.abilities.clone(),
            context_attachments: self.context_attachments.clone(),
        })
    }
}

impl Default for RequestContext<'_> {
    fn default() -> Self {
        Self {
            budget: None,
            environment: "production".into(),
            locale: None,
            session: Default::default(),
            old_input: Default::default(),
            context: Default::default(),
            errors: Default::default(),
            user: None,
            abilities: Default::default(),
            context_attachments: None,
        }
    }
}

/// An environment with its own view loader, registry and rendering options.
pub struct Environment<L> {
    pub(crate) region_identity: Option<crate::region::RegionIdentity>,
    pub(crate) loader: L,
    programs: programs::Programs,
    pub(crate) options: Options,
    pub(crate) plain_text: bool,
    pub(crate) debug_directives: bool,
    shared_layers: Option<usize>,
    pub(crate) directives: DirectiveTable,
    pub(crate) extensions: Arc<crate::extend::Extensions>,
    pub(crate) aliases: indexmap::IndexMap<String, String>,
    pub(crate) helpers: Arc<indexmap::IndexMap<String, Helper>>,
    pub(crate) injections: indexmap::IndexMap<String, Helper>,
    pub(crate) components: indexmap::IndexMap<String, RegisteredComponent>,
    pub(crate) component_aliases: indexmap::IndexMap<String, String>,
    pub(crate) anonymous_component_namespaces: indexmap::IndexMap<String, String>,
    pub(crate) component_services: ComponentServices,
    pub(crate) methods: Arc<Vec<MethodRegistration>>,
    #[cfg(feature = "format")]
    pub(crate) clock: Option<crate::eval::Clock>,
    translator: Option<Arc<dyn Translator + Send + Sync>>,
}

impl<L: Loader> Environment<L> {
    /// Starts configuring an environment for the supplied loader.
    pub fn builder(loader: L) -> EnvironmentBuilder<L> {
        EnvironmentBuilder(Self {
            loader,
            region_identity: Default::default(),
            programs: Default::default(),
            options: Options::default(),
            plain_text: false,
            debug_directives: false,
            shared_layers: None,
            directives: DirectiveTable::new(),
            extensions: Default::default(),
            aliases: Default::default(),
            helpers: Arc::default(),
            injections: Default::default(),
            components: Default::default(),
            component_aliases: Default::default(),
            anonymous_component_namespaces: Default::default(),
            component_services: Default::default(),
            methods: Arc::default(),
            #[cfg(feature = "format")]
            clock: None,
            translator: None,
        })
    }

    /// Reports whether a component tag resolves to a registered prefix handler.
    ///
    /// Aliases and exact class registrations take precedence.
    pub fn has_prefix_component(&self, name: &str) -> bool {
        !self.component_aliases.contains_key(name)
            && !self.components.contains_key(name)
            && self.prefix_component(name).is_some()
    }

    pub(crate) fn prefix_component(
        &self,
        name: &str,
    ) -> Option<(&RegisteredPrefixComponent, usize)> {
        if self.extensions.component_prefixes.is_empty()
            || !name.bytes().all(crate::lexer::component_name_byte)
        {
            return None;
        }
        self.extensions
            .component_prefixes
            .iter()
            .filter_map(|(prefix, entry)| {
                let suffix = name.strip_prefix(prefix)?.strip_prefix('-')?;
                (!prefix.is_empty() && !suffix.is_empty()).then_some((entry, prefix.len() + 1))
            })
            .max_by_key(|(_, suffix_start)| *suffix_start)
    }

    /// Renders a view with one layer of values and default request context.
    pub fn render<'a>(&self, name: &str, data: ValueMap<'a>) -> Result<String> {
        self.render_layers(name, [data], &RequestContext::default(), None)
    }

    /// Returns the configured limits before applying any inherited request budget.
    ///
    /// Adapters can apply these ceilings to their budget before rendering so
    /// any work they perform after rendering respects the same limits.
    pub fn limits(&self) -> Limits {
        self.options.limits
    }

    /// Starts an adapter render with the supplied limits and any inherited work allowance.
    ///
    /// A shared response budget also keeps the environment ceiling after the renderer returns.
    #[doc(hidden)]
    pub fn render_budget(
        &self,
        inherited: Option<&RenderBudget>,
        defaults: Limits,
    ) -> RenderBudget {
        let budget = inherited.map_or_else(
            || RenderBudget::new(defaults),
            |budget| budget.with_ceiling(defaults),
        );
        let budget = if budget.counters.shared.is_some() {
            budget.with_ceiling(self.options.limits)
        } else {
            budget
        };
        budget
            .inherit_work(inherited.is_some())
            .with_work_limit(defaults.work.min(self.options.limits.work))
    }

    pub(crate) fn prepare_budget(
        &self,
        inherited: Option<&RenderBudget>,
        defaults: Limits,
    ) -> (RenderBudget, bool) {
        let base = inherited
            .cloned()
            .unwrap_or_else(|| RenderBudget::new(defaults));
        let narrowed = base.constrained(self.options.limits);
        let constrained = narrowed.is_some();
        let budget = narrowed
            .unwrap_or(base)
            .inherit_work(inherited.is_some())
            .with_work_limit(defaults.work.min(self.options.limits.work));
        (budget, constrained)
    }

    /// Returns whether this environment renders values as plain text rather than HTML.
    pub fn is_plain_text(&self) -> bool {
        self.plain_text
    }

    /// Renders a view with the fields of a JSON object as its data.
    ///
    /// The data is borrowed, not converted. Anything other than an object is an error, since a view's data
    /// is a set of named values.
    ///
    /// ```
    /// use oxblade::{engine::Environment, loader::MemoryLoader};
    ///
    /// let env = Environment::builder(MemoryLoader::new().view("hello", "Hello, {{ name }}!")).build();
    /// let html = env.render_json("hello", &serde_json::json!({ "name": "<Ada>" })).unwrap();
    /// assert_eq!(html, "Hello, &lt;Ada&gt;!");
    /// ```
    pub fn render_json(&self, name: &str, data: &serde_json::Value) -> Result<String> {
        let Some(fields) = data.as_object() else {
            return Err(crate::error::Error::new(
                crate::error::ErrorKind::Render,
                "view data must be a JSON object",
                None,
            ));
        };
        let data = fields
            .iter()
            .map(|(key, value)| (key.clone(), Value::Json(value)))
            .collect();
        self.render(name, data)
    }

    /// Renders a view by reading fields directly from a [`crate::TemplateData`]
    /// struct or map without serializing through `serde_json::Value`.
    ///
    /// Nested slices, strings, numbers, `Option`s, and `#[derive(TemplateData)]`
    /// structs are borrowed directly during rendering. Anything other than a struct
    /// or map at the root is an error, since a view's data is a set of named values.
    ///
    /// ```
    /// # #[cfg(feature = "derive")]
    /// # {
    /// use oxblade::{TemplateData, engine::Environment, loader::MemoryLoader};
    ///
    /// #[derive(TemplateData)]
    /// struct Greeting<'a> {
    ///     name: &'a str,
    /// }
    ///
    /// let env = Environment::builder(MemoryLoader::new().view("hello", "Hello, {{ name }}!")).build();
    /// let html = env.render_data("hello", &Greeting { name: "<Ada>" }).unwrap();
    /// assert_eq!(html, "Hello, &lt;Ada&gt;!");
    /// # }
    /// ```
    pub fn render_data<T: crate::TemplateData + ?Sized>(
        &self,
        name: &str,
        data: &T,
    ) -> Result<String> {
        let data = Value::borrowed_map(data)?;
        self.render(name, data)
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
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.render(name, layers, fragment)
        })
    }

    /// Renders HTML with deferred marker sites when requested and registered.
    ///
    /// The returned carrier exposes only clean HTML. Forward it to an explicit
    /// marked writer to preserve sites (including when selecting a `@fragment`).
    /// Plain-text environments cannot produce marked HTML.
    pub fn render_marked_layers<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
        fragment: Option<&str>,
    ) -> Result<crate::extend::MarkedHtml> {
        if self.is_plain_text() {
            return Err(crate::library::fault(
                "cannot render marked HTML in plain text",
            ));
        }
        self.__adapter_prepare_response(name, layers, request, fragment)
            .map(PreparedResponse::into_marked)
    }

    /// Renders a view with additional native values visible only to the top-level view.
    #[doc(hidden)]
    pub fn __adapter_render_layers_with_top_level<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        top_level: ValueMap<'a>,
        request: &RequestContext<'a>,
        fragment: Option<&str>,
    ) -> Result<String> {
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.set_top_level(Some(top_level));
            renderer.render(name, layers, fragment)
        })
    }

    /// Renders a marked view with additional native values visible only to the top-level view.
    #[doc(hidden)]
    pub fn __adapter_render_marked_layers_with_top_level<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        top_level: ValueMap<'a>,
        request: &RequestContext<'a>,
        fragment: Option<&str>,
    ) -> Result<crate::extend::MarkedHtml> {
        let top_level = crate::value::check_owned_layer(top_level)?;
        if self.is_plain_text() {
            return Err(crate::library::fault(
                "cannot render marked HTML in plain text",
            ));
        }
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.enter_response_mode()?;
            renderer.set_top_level(Some(top_level));
            renderer
                .render_prepared(name, layers, fragment)
                .map(PreparedResponse::into_marked)
        })
    }

    /// Prepares a terminal response with the request's structural options.
    ///
    /// Use [`__adapter_finalize_response`] at an explicit HTTP boundary. Use
    /// [`Self::render_layers`] for HTML that will be inspected or forwarded.
    #[doc(hidden)]
    pub fn __adapter_prepare_response<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
        fragment: Option<&str>,
    ) -> Result<PreparedResponse> {
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.enter_response_mode()?;
            renderer.render_prepared(name, layers, fragment)
        })
    }

    /// Renders a nested adapter view without minting bound region selections.
    #[doc(hidden)]
    pub fn render_layers_without_bound_region_selections<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
    ) -> Result<String> {
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.mint_bound_region_selections = false;
            renderer.render(name, layers, None)
        })
    }

    /// Renders a nested adapter view with deferred marker sites (without smart-key
    /// frames or bound region selections).
    #[doc(hidden)]
    pub fn render_marked_layers_without_bound_region_selections<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
    ) -> Result<crate::extend::MarkedHtml> {
        if self.is_plain_text() {
            return Err(crate::library::fault(
                "cannot render marked HTML in plain text",
            ));
        }
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.mint_bound_region_selections = false;
            renderer.enter_markers_only_mode();
            renderer
                .render_prepared(name, layers, None)
                .map(PreparedResponse::into_marked)
        })
    }

    /// Renders once and concatenates the selected fragments in the supplied order.
    ///
    /// Pass `None` to concatenate all fragments in capture order. An unknown fragment
    /// contributes the complete view, as when selecting one fragment.
    pub fn render_fragments<'a>(
        &self,
        name: &str,
        data: ValueMap<'a>,
        fragments: Option<&[&str]>,
    ) -> Result<String> {
        self.render_fragment_layers(name, [data], &RequestContext::default(), fragments)
    }

    /// Selects multiple fragments when the condition is true, or renders the complete view.
    pub fn render_fragments_if<'a>(
        &self,
        condition: bool,
        name: &str,
        data: ValueMap<'a>,
        fragments: Option<&[&str]>,
    ) -> Result<String> {
        if condition {
            self.render_fragments(name, data, fragments)
        } else {
            self.render(name, data)
        }
    }

    /// Renders multiple fragments with caller-supplied layers and request facts.
    pub fn render_fragment_layers<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
        fragments: Option<&[&str]>,
    ) -> Result<String> {
        if fragments.is_some_and(<[&str]>::is_empty) {
            drop(bounded_owned_layers(layers));
            return Ok(String::new());
        }
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.render_fragments(name, layers, fragments)
        })
    }

    #[inline(never)]
    fn annotate_view_layers<'a>(
        &self,
        view: &crate::shape::ViewRegistration,
        layers: &mut dyn Iterator<Item = ValueMap<'a>>,
    ) -> Result<Vec<ValueMap<'a>>> {
        let mut types = crate::shape::TypeRegistry::default();
        let shape = (view.describe)(&mut types);
        let mut layers: Vec<_> = layers.collect();
        for data in &mut layers {
            crate::render::components::annotate_methods(data, &shape, &types, &self.methods)?;
        }
        Ok(layers)
    }

    pub(crate) fn with_view_layers<'a, T>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
        render: impl FnOnce(
            &mut Renderer<'_, 'a, L>,
            &mut dyn Iterator<Item = ValueMap<'a>>,
        ) -> Result<T>,
    ) -> Result<T> {
        let mut layers = bounded_owned_layers(layers);
        let request = Box::new(request.bound_owned_inputs());
        let mut renderer = Renderer::new_boxed(self, &request);
        if !self.methods.is_empty()
            && let Some(view) = crate::shape::view_models().find(|view| view.name == name)
        {
            let layers = self.annotate_view_layers(view, &mut layers)?;
            return render(&mut renderer, &mut layers.into_iter());
        }
        render(&mut renderer, &mut layers)
    }

    pub(crate) fn evaluator<'a>(
        &self,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
        budget: RenderBudget,
    ) -> Eval<'a, '_> {
        let services = Services {
            helpers: Arc::clone(&self.helpers),
            methods: Arc::clone(&self.methods),
            #[cfg(feature = "check")]
            attribute_bag_methods: Arc::clone(&self.extensions.attribute_bag_methods),
            errors: Some(Rc::new(request.errors.clone())),
            user: request.user.clone(),
            session: request.session.clone(),
            old_input: request.old_input.clone(),
            context: request.context.clone(),
            #[cfg(feature = "format")]
            clock: self.clock.clone(),
            translator: self.translator.clone(),
            locale: request.locale.as_deref().map(Arc::from),
            #[cfg(feature = "format")]
            handles: Default::default(),
        };
        Eval::configured(
            layers.into_iter().collect(),
            services,
            budget,
            request.budget.is_some(),
        )
        .retain_shared_layers(self.shared_layers)
    }
}

/// Configures the loader's engine before rendering.
pub struct EnvironmentBuilder<L>(pub(crate) Environment<L>);

impl EnvironmentBuilder<crate::loader::MemoryLoader> {
    /// Starts a restricted builder with no loader access or inherited registrations.
    pub fn restricted(policy: RestrictedPolicy) -> RestrictedEnvironmentBuilder {
        RestrictedEnvironmentBuilder::new(policy)
    }
}

impl<L: Loader> EnvironmentBuilder<L> {
    /// Sets rendering options.
    pub fn options(mut self, options: Options) -> Self {
        self.0.options = options;
        self
    }

    /// Caps evaluation work for this environment without widening any inherited budget.
    ///
    /// Evaluation work defaults to [`DEFAULT_WORK_LIMIT`]. Pass [`UNLIMITED_WORK_LIMIT`]
    /// (`usize::MAX`) to disable the evaluation work ceiling. Work counts engine operations,
    /// not wall-clock time or the cost of application callbacks.
    pub fn work_limit(mut self, work: usize) -> Self {
        self.0.options.limits.work = work;
        self
    }

    /// Enables [`crate::region::Region::bound_selection`] for this environment.
    ///
    /// [`crate::region::Region::selection`] remains unbound. Without opting in, an
    /// equivalent environment can reopen an unbound selection.
    /// Binding makes selections process-local and requires a remount after the
    /// environment is rebuilt. A bound selection is also rejected by an
    /// environment that has not opted in.
    pub fn bind_region_selections(self) -> Self {
        self.region_identity(crate::region::RegionIdentity::new())
    }

    /// Keeps selectors portable across equivalent environments instead of binding them.
    #[doc(hidden)]
    pub fn unbound_region_selections(mut self) -> Self {
        self.0.region_identity = None;
        self
    }

    /// Reuses the identity of an adapter's logical engine when building its request environment.
    #[doc(hidden)]
    pub fn region_identity(mut self, identity: crate::region::RegionIdentity) -> Self {
        self.0.region_identity = Some(identity);
        self
    }

    /// Caps the configured resource limits without changing other rendering options.
    ///
    /// An adapter can apply this after extensions have configured the builder so
    /// the resulting environment respects both sets of limits.
    pub fn limit_ceiling(mut self, ceiling: Limits) -> Self {
        let limits = &mut self.0.options.limits;
        limits.depth = limits.depth.min(ceiling.depth);
        limits.output = limits.output.min(ceiling.output);
        limits.iterations = limits.iterations.min(ceiling.iterations);
        limits.expansion = limits.expansion.min(ceiling.expansion);
        limits.work = limits.work.min(ceiling.work);
        self
    }

    /// Enables template diagnostics with `@dump` and `@dd`. Off by default.
    pub fn debug_directives(mut self, enabled: bool) -> Self {
        self.0.debug_directives = enabled;
        self
    }

    /// Keeps the first data layers, plus request facts, visible in isolated views.
    ///
    /// Declare the number of shared layers supplied before view-local data.
    pub fn shared_layers(mut self, count: usize) -> Self {
        self.0.shared_layers = Some(count);
        self
    }

    /// Displays escaped echoes as plain text, for a hand-written text body.
    pub fn plain_text(mut self, enabled: bool) -> Self {
        self.0.plain_text = enabled;
        self
    }

    /// Resolves authentication from zero arguments or a guard name.
    pub fn authentication(self, resolve: Helper) -> Self {
        self.helper("@auth", resolve)
    }

    /// Resolves an ability name and any subject arguments for the authorization directives.
    pub fn authorization(self, resolve: Helper) -> Self {
        self.helper("@can", resolve)
    }

    /// Registers a custom function.
    pub fn helper(mut self, name: impl Into<String>, helper: Helper) -> Self {
        let name = name.into();
        #[cfg(feature = "check")]
        if self.0.extensions.helper_signatures.contains_key(&name) {
            Arc::make_mut(&mut self.0.extensions)
                .helper_signatures
                .shift_remove(&name);
        }
        Arc::make_mut(&mut self.0.helpers).insert(name, helper);
        self
    }

    /// Registers a factory for the type named in an `@inject` declaration.
    pub fn service(mut self, ty: impl Into<String>, factory: Helper) -> Self {
        self.0.injections.insert(ty.into(), factory);
        self
    }

    /// Registers one class component by its declared name.
    pub fn component(self, component: ComponentRegistration) -> Self {
        self.components([component])
    }

    /// Registers class components by their declared tag names.
    pub fn components(
        mut self,
        components: impl IntoIterator<Item = ComponentRegistration>,
    ) -> Self {
        self.0.components.extend(
            components
                .into_iter()
                .map(|component| (component.name.into(), RegisteredComponent::new(component))),
        );
        self
    }

    /// Registers class components under a shared tag namespace.
    pub fn component_namespace(
        mut self,
        namespace: &str,
        components: impl IntoIterator<Item = ComponentRegistration>,
    ) -> Self {
        self.0
            .components
            .extend(components.into_iter().map(|component| {
                (
                    format!("{namespace}::{}", component.name),
                    RegisteredComponent::new(component),
                )
            }));
        self
    }

    /// Handles tags of the form `<x-prefix-name>` with one callback.
    ///
    /// The callback receives the tag name without `x-`, the nonempty suffix after the prefix
    /// and hyphen, the component context, and a bounded output buffer. Names supplied at
    /// runtime follow the static tag grammar: ASCII letters, digits, underscores, hyphens,
    /// dots and colons. The context exposes supplied values as snake-case props, the full attribute bag, and the rendered slots.
    /// Aliases and exact class registrations win first, then the longest matching prefix, then
    /// anonymous views. Registering the same prefix again replaces its callback.
    pub fn component_prefix(
        self,
        prefix: impl Into<String>,
        render: impl Fn(
            &str,
            &str,
            &ComponentContext<'_, '_>,
            &mut Output,
        ) -> Result<PrefixComponentRender>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.component_prefix_with_options(prefix, PrefixComponentOptions::default(), render)
    }

    /// Handles tags of the form `<x-prefix-name>` with custom compilation and slot-capture options.
    ///
    /// Behaves like [`Self::component_prefix`], applying `options` to components
    /// resolved under `prefix` (including tags mapped through [`Self::tag_namespace`]).
    /// Registering the same prefix again replaces both its callback and its options.
    pub fn component_prefix_with_options(
        mut self,
        prefix: impl Into<String>,
        options: PrefixComponentOptions,
        render: impl Fn(
            &str,
            &str,
            &ComponentContext<'_, '_>,
            &mut Output,
        ) -> Result<PrefixComponentRender>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Arc::make_mut(&mut self.0.extensions)
            .component_prefixes
            .insert(
                prefix.into(),
                RegisteredPrefixComponent {
                    render: Arc::new(render),
                    options,
                },
            );
        self
    }

    /// Maps `<namespace:name>` to the same component as `<x-prefix-name>`.
    ///
    /// For example, `tag_namespace("wire", "package")?` lets `<wire:counter />`
    /// invoke the `package` prefix handler with suffix `counter`. It also accepts
    /// paired tags and Blade's usual `<x-slot:name>` tags. The last registration
    /// of a namespace wins. Both the namespace and component name are case-sensitive.
    ///
    /// # Errors
    ///
    /// Rejects names reserved by Blade (`x` and names starting with `x-`), namespaces
    /// outside the ASCII tag grammar, and invalid or reserved-slot component prefixes.
    pub fn tag_namespace(
        self,
        namespace: impl Into<String>,
        prefix: impl Into<String>,
    ) -> Result<Self> {
        Ok(self.with_tag_namespace(TagNamespace::new(namespace, prefix)?))
    }

    /// Installs a tag namespace that has already been validated by an adapter.
    #[doc(hidden)]
    pub fn with_tag_namespace(mut self, registration: TagNamespace) -> Self {
        self.0.directives.register_tag_namespace(registration);
        self
    }

    /// Resolves a component alias to a registered class name or an exact view name.
    pub fn alias_component(
        mut self,
        view_or_class: impl Into<String>,
        alias: impl Into<String>,
    ) -> Self {
        self.0
            .component_aliases
            .insert(alias.into(), view_or_class.into());
        self
    }

    /// Searches an application view directory for tags with a given namespace.
    pub fn anonymous_component_namespace(
        mut self,
        directory: impl Into<String>,
        namespace: impl Into<String>,
    ) -> Self {
        self.0
            .anonymous_component_namespaces
            .insert(namespace.into(), directory.into());
        self
    }

    /// Leaves component tags as text while still compiling their Blade directives and echoes.
    pub fn without_component_tags(mut self) -> Self {
        self.0.directives.disable_component_tags();
        self
    }

    /// Makes an already-built, cloneable service available to class components.
    pub fn component_service<T: Clone + Send + Sync + 'static>(mut self, service: T) -> Self {
        self.0.component_services.insert(service);
        self
    }

    /// Registers method adapters for typed template values.
    pub fn methods(mut self, methods: impl IntoIterator<Item = MethodRegistration>) -> Self {
        let registered = Arc::make_mut(&mut self.0.methods);
        for method in methods {
            registered.retain(|entry| (entry.type_name)() != (method.type_name)());
            registered.push(method);
        }
        self
    }

    /// Registers an include directive with the specified alias.
    ///
    /// Returns an error if the alias is reserved as a block directive's closer.
    pub fn alias_include(mut self, view: impl Into<String>, alias: &str) -> Result<Self> {
        self.clear_inline(alias)?;
        self.0.directives.register_exact_directive(alias, true);
        self.0.aliases.insert(alias.to_owned(), view.into());
        Ok(self)
    }

    /// Registers a custom directive backed by a helper of the same name.
    ///
    /// Returns an error if the name is reserved as a block directive's closer.
    pub fn directive_helper(mut self, name: &str, consumes_newline: bool) -> Result<Self> {
        self.clear_inline(name)?;
        self.0.directives.register_directive(name, consumes_newline);
        Ok(self)
    }

    /// Registers a custom block condition backed by a boolean helper.
    ///
    /// Returns an error if its name or a derived name already closes a block directive.
    pub fn condition_helper(mut self, name: &str) -> Result<Self> {
        self.register_condition_name(name)?;
        let extensions = Arc::make_mut(&mut self.0.extensions);
        extensions.conditions.shift_remove(name);
        extensions.legacy_conditions.insert(name.to_owned());
        Ok(self)
    }

    /// Shares a translator across renders. A request can select its own locale.
    ///
    /// An explicitly registered helper with a translation name keeps precedence.
    pub fn translator(mut self, translator: impl Translator + Send + Sync + 'static) -> Self {
        self.0.translator = Some(Arc::new(translator));
        self
    }

    /// Uses an application-supplied clock for date helpers.
    #[cfg(feature = "format")]
    pub fn clock(mut self, clock: crate::eval::Clock) -> Self {
        self.0.clock = Some(clock);
        self
    }

    /// Installs registrations from a reusable builder with another loader.
    ///
    /// The source supplies the compiler and component registries. Its helpers and services
    /// override entries of the same name. The destination keeps its loader and render options.
    #[doc(hidden)]
    pub fn with_registrations_from<S: Loader>(
        mut self,
        registered: &EnvironmentBuilder<S>,
    ) -> Self {
        let Self(env) = &mut self;
        let EnvironmentBuilder(source) = registered;
        env.directives.clone_from(&source.directives);
        env.extensions.clone_from(&source.extensions);
        env.aliases.clone_from(&source.aliases);
        Arc::make_mut(&mut env.helpers).extend(
            source
                .helpers
                .iter()
                .map(|(name, helper)| (name.clone(), Arc::clone(helper))),
        );
        env.injections.extend(source.injections.clone());
        env.components.clone_from(&source.components);
        env.component_aliases.clone_from(&source.component_aliases);
        env.anonymous_component_namespaces
            .clone_from(&source.anonymous_component_namespaces);
        env.component_services
            .clone_from(&source.component_services);
        env.methods.clone_from(&source.methods);
        #[cfg(feature = "format")]
        if source.clock.is_some() {
            env.clock.clone_from(&source.clock);
        }
        if source.translator.is_some() {
            env.translator.clone_from(&source.translator);
        }
        self
    }

    fn install_marker_components(&mut self) {
        use crate::loader::{MarkerComponent, MarkerComponents};

        if !self.0.directives.compile_config.has_structural() {
            return;
        }
        let mut components: MarkerComponents = self
            .0
            .components
            .iter()
            .map(|(tag, component)| {
                (
                    tag.clone(),
                    MarkerComponent::Class {
                        name: crate::lexer::class_identity(tag),
                        parameters: component.marker_parameters(),
                    },
                )
            })
            .collect();
        // A runtime alias looks up its target in the class registry
        // directly, even if another alias also uses that target as a tag.
        let aliases: Vec<_> = self
            .0
            .component_aliases
            .iter()
            .map(|(alias, target)| {
                let target = components
                    .get(target)
                    .cloned()
                    .unwrap_or_else(|| MarkerComponent::View(target.clone()));
                (alias.clone(), target)
            })
            .collect();
        components.extend(aliases);
        self.0.directives.compile_config.set_marker_components(
            components,
            self.0
                .anonymous_component_namespaces
                .clone()
                .into_iter()
                .collect(),
        );
    }

    /// Builds the environment.
    pub fn build(mut self) -> Environment<L> {
        if let Some(mut keys) = self.0.directives.compile_config.keys().cloned() {
            keys.prefixes = self
                .0
                .extensions
                .component_prefixes
                .keys()
                .cloned()
                .collect();
            keys.exact = self
                .0
                .components
                .keys()
                .chain(self.0.component_aliases.keys())
                .cloned()
                .collect();
            keys.functions = self
                .0
                .extensions
                .function_directives
                .keys()
                .cloned()
                .collect();
            self.0.directives.compile_config.set_keys(keys);
        }
        self.0.directives.compile_config.set_prefix_options(
            self.0
                .extensions
                .component_prefixes
                .iter()
                .map(|(prefix, entry)| (prefix.clone(), entry.options))
                .collect(),
            self.0
                .components
                .keys()
                .chain(self.0.component_aliases.keys())
                .cloned()
                .collect(),
        );
        self.install_condition_check();
        self.install_marker_components();
        self.0
    }
}

impl EnvironmentBuilder<crate::loader::FilesystemLoader> {
    /// Registers a filesystem directory of anonymous components.
    ///
    /// An empty namespace adds an unprefixed search path.
    pub fn anonymous_component_path(
        mut self,
        path: impl Into<std::path::PathBuf>,
        namespace: &str,
    ) -> Self {
        self.0.loader = if namespace.is_empty() {
            self.0.loader.anonymous_path(path)
        } else {
            self.0
                .loader
                .prefixed_anonymous_path(namespace, path.into())
        };
        self
    }
}

#[cfg(test)]
mod work_meter_tests {
    use super::*;

    #[test]
    fn unrestricted_work_is_recorded_but_does_not_exhaust() {
        let limits = Limits::default().unlimited_work();
        let shared = SharedBudget::new(limits);
        let root = RenderBudget::from_shared(&shared);
        let local = RenderBudget::new(limits);
        let capped_root = RenderBudget::from_shared(&shared.with_work_limit(10));
        let capped_local = local.with_work_limit(10);

        root.charge_work(2).unwrap();
        local.charge_work(2).unwrap();
        assert_eq!(capped_root.remaining_work(), 8);
        assert_eq!(capped_local.remaining_work(), 8);
        for unrestricted in [root, local] {
            unrestricted.charge_work(usize::MAX).unwrap();
            unrestricted.charge_work(1).unwrap();
            assert_eq!(unrestricted.remaining_work(), usize::MAX);
        }
        assert!(capped_root.charge_work(1).is_err());
        assert!(capped_local.charge_work(1).is_err());
    }

    #[test]
    fn default_limits_have_finite_work_ceiling_without_widening() {
        let limits = Limits::default();
        assert_eq!(limits.work, DEFAULT_WORK_LIMIT);
        let local = RenderBudget::new(limits);
        assert_eq!(local.remaining_work(), DEFAULT_WORK_LIMIT);
        assert_eq!(
            local.with_work_limit(UNLIMITED_WORK_LIMIT).remaining_work(),
            DEFAULT_WORK_LIMIT
        );
        let narrowed = local.with_work_limit(10);
        assert_eq!(narrowed.remaining_work(), 10);
        assert_eq!(
            narrowed.with_ceiling(Limits::default()).remaining_work(),
            10
        );

        let shared = SharedBudget::new(Limits::default().with_work(12));
        let root = RenderBudget::from_shared(&shared);
        assert_eq!(root.remaining_work(), 12);
        root.charge_work(5).unwrap();
        assert_eq!(root.remaining_work(), 7);
        assert!(root.charge_work(8).is_err());
        assert_eq!(root.remaining_work(), 7);
        assert_eq!(
            shared
                .with_work_limit(UNLIMITED_WORK_LIMIT)
                .with_work_limit(100)
                .0
                .work
                .load(Relaxed),
            7
        );
    }

    #[test]
    fn local_narrowing_cannot_rely_on_a_tentative_shared_balance() {
        let shared = SharedBudget::new(Limits::default()).with_work_limit(10);
        let root = RenderBudget::from_shared(&shared);
        shared.0.work.fetch_sub(9, Relaxed);
        let narrowed = root.with_work_limit(2);
        shared.0.work.fetch_add(9, Relaxed);
        assert_eq!(narrowed.remaining_work(), 2);
        assert_eq!(root.remaining_work(), 10);
    }

    #[test]
    fn rejected_second_pool_preserves_earlier_debits_and_locals() {
        let first = SharedBudget::new(Limits::default()).with_work_limit(10);
        let second = SharedBudget::new(Limits::default()).with_work_limit(2);
        let first_root = RenderBudget::from_shared(&first);
        let second_root = RenderBudget::from_shared(&second);
        let combined = second_root.work.combine(&first_root.work);
        assert!(combined.charge(2).is_ok());
        let first_atomic = first.0.work.load(Relaxed);
        let second_atomic = second.0.work.load(Relaxed);
        let locals = combined.local_remaining_values();
        assert_eq!(second_root.remaining_work(), 0);
        assert!(combined.charge(1).is_err());
        assert_eq!(first.0.work.load(Relaxed), first_atomic);
        assert_eq!(second.0.work.load(Relaxed), second_atomic);
        assert_eq!(combined.local_remaining_values(), locals);
        assert_eq!(first_root.remaining_work(), 8);
    }

    #[test]
    fn render_and_prepare_budget_retain_tight_defaults_under_wider_ambient_scope() {
        let tight_defaults = Limits::default().with_work(50);
        for (ambient_work, env_work) in [
            (1_000, 1_000),
            (UNLIMITED_WORK_LIMIT, 1_000),
            (UNLIMITED_WORK_LIMIT, UNLIMITED_WORK_LIMIT),
            (20, 1_000),
        ] {
            let expected = ambient_work.min(tight_defaults.work).min(env_work);
            let outer = RenderBudget::new(Limits::default().with_work(ambient_work));
            let _scope = outer.enter_work_scope();
            let env = Environment::builder(crate::loader::MemoryLoader::new())
                .work_limit(env_work)
                .build();

            let rendered = env.render_budget(None, tight_defaults);
            assert_eq!(
                rendered.remaining_work(),
                expected,
                "render_budget ambient={ambient_work} env={env_work}"
            );
            let (prepared, _) = env.prepare_budget(None, tight_defaults);
            assert_eq!(
                prepared.remaining_work(),
                expected,
                "prepare_budget ambient={ambient_work} env={env_work}"
            );
        }
    }
}
